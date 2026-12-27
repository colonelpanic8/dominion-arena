//! Immutable experiment inputs, replayable answers and bounded continuations.
use crate::policy::{Action, Programs};
use crate::spec::{MAX_CASES, MAX_STEPS, MAX_TURNS, Play};
use anyhow::{Context, Result, ensure};
use dominion_agent::{Answer, Table};
use dominion_engine::{EndReason, GameConfig, PlayerId};
use rand::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const FORMAT: &str = "dominion/lab@1";
pub const REVISION: &str = env!("DOMINION_COMMIT");

#[derive(Serialize, Deserialize)]
pub struct Plan {
    pub format: String,
    pub revision: String,
    pub config: GameConfig,
    pub policies: [String; 2],
    #[serde(default)]
    pub rules: [Vec<String>; 2],
    pub first: Option<String>,
    pub breakpoint: Option<String>,
    pub turns: u32,
    pub steps: usize,
    pub parent: Option<String>,
    pub cases: Vec<Case>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Case {
    pub seed: u64,
    pub swapped: bool,
    pub start: Start,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "snake_case")]
pub enum Start {
    Initial,
    Copy(usize),
    Resume(usize),
    Fork {
        case: usize,
        at: usize,
        sample: Option<u64>,
    },
}

impl Plan {
    pub fn new(
        config: GameConfig,
        parent: Option<(String, &Self)>,
        play: Play,
        first: Option<String>,
        cases: Vec<Case>,
    ) -> Result<Self> {
        let prev = parent.as_ref().map(|(_, p)| *p);
        let turns = play.turns.unwrap_or_else(|| prev.map_or(20, |p| p.turns));
        let steps = play.steps.unwrap_or_else(|| prev.map_or(1500, |p| p.steps));
        ensure!(
            (1..=MAX_TURNS).contains(&turns) && (1..=MAX_STEPS).contains(&steps),
            "give 1–{MAX_TURNS} turns and 1–{MAX_STEPS} answers"
        );
        ensure!(
            (1..=MAX_CASES).contains(&cases.len()),
            "expected 1–{MAX_CASES} cases, got {}",
            cases.len()
        );
        let mut rules: [Vec<String>; 2] = match (play.policies.is_none(), prev) {
            (true, Some(p)) => p.rules.clone(),
            _ => Default::default(),
        };
        if let Some(extra) = play.rules {
            for (stack, rule) in rules.iter_mut().zip(extra) {
                if !rule.trim().is_empty() {
                    stack.insert(0, rule);
                }
            }
        }
        let policies = play
            .policies
            .unwrap_or_else(|| prev.map(|p| p.policies.clone()).unwrap_or_default());
        let this = Self {
            format: FORMAT.into(),
            revision: REVISION.into(),
            config,
            policies,
            rules,
            first,
            breakpoint: play.breakpoint,
            turns,
            steps,
            parent: parent.map(|p| p.0),
            cases,
        };
        this.compile()?;
        Ok(this)
    }

    pub fn compile(&self) -> Result<Programs> {
        Programs::compile(
            &self.policies,
            &self.rules,
            self.first.as_deref(),
            self.breakpoint.as_deref(),
        )
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    pub at: usize,
    pub seed: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Finished,
    Ask,
    Breakpoint,
    Stop,
    Limit,
    Invalid,
    Unscored,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Summary {
    pub seed: u64,
    pub swapped: bool,
    pub samples: Vec<Sample>,
    /// Hash of the dealt setup or exact fork prefix, shared by siblings.
    pub pairing: String,
    pub answers: usize,
    pub status: Status,
    pub group: String,
    pub error: Option<String>,
    pub deciding: Option<PlayerId>,
    pub turns: [u32; 2],
    pub vp: [i32; 2],
    pub owned: [BTreeMap<String, u32>; 2],
    pub reason: Option<EndReason>,
    pub winners: Vec<PlayerId>,
}

impl Summary {
    pub fn seat(&self, role: usize) -> usize {
        role ^ usize::from(self.swapped)
    }
    pub fn score(&self, role: usize) -> Option<f64> {
        (self.status == Status::Finished).then(|| {
            if self.winners.len() > 1 {
                0.5
            } else if self.winners[0].index() == self.seat(role) {
                1.0
            } else {
                0.0
            }
        })
    }
}

#[derive(Serialize, Deserialize)]
pub struct Row {
    pub summary: Summary,
    pub history: Vec<Answer>,
}

fn sample(table: &Table, seed: u64) -> Result<Table> {
    let seat = table
        .deciding()
        .context("cannot resample a finished game")?;
    let copy = table.determinize(seat, &mut ChaCha8Rng::seed_from_u64(seed));
    ensure!(
        table.view(seat) == copy.view(seat),
        "sampling changed the deciding player's view"
    );
    Ok(copy)
}

impl Row {
    pub fn replay(&self, config: &GameConfig, at: usize) -> Result<Table> {
        self.observe(config, at, |_, _, _| Ok(()))
    }

    pub fn observe(
        &self,
        config: &GameConfig,
        at: usize,
        mut visit: impl FnMut(usize, &Table, &Answer) -> Result<()>,
    ) -> Result<Table> {
        ensure!(
            at <= self.history.len(),
            "at exceeds the {} recorded answers",
            self.history.len()
        );
        let mut table = deal(config, self.summary.seed)?;
        let mut markers = self.summary.samples.iter().peekable();
        let prefix = &self.history[..at];
        // A fork can resample at the boundary after the last replayed answer.
        for i in 0..=prefix.len() {
            while let Some(m) = markers.next_if(|m| m.at == i) {
                table = sample(&table, m.seed)?;
            }
            if let Some(answer) = prefix.get(i) {
                let p = table
                    .deciding()
                    .context("record continues beyond game end")?;
                visit(i, &table, answer)?;
                table
                    .answer(p, answer)
                    .with_context(|| format!("replay diverged at answer {i}"))?;
            }
        }
        Ok(table)
    }
}

fn deal(config: &GameConfig, seed: u64) -> Result<Table> {
    let mut config = config.clone();
    config.seed = seed;
    Ok(Table::new("lab", config, vec![])?)
}

impl Case {
    pub fn run(
        &self,
        plan: &Plan,
        programs: &Programs,
        read: impl FnOnce(usize) -> Result<Row>,
    ) -> Result<Row> {
        let mut history = vec![];
        let mut samples = vec![];
        let mut table;
        let mut inherited = None;
        match self.start {
            Start::Initial => table = deal(&plan.config, self.seed)?,
            Start::Copy(n) => return read(n),
            Start::Resume(n) => {
                let row = read(n)?;
                table = row.replay(&plan.config, row.history.len())?;
                inherited = Some(row.summary.pairing);
                samples = row.summary.samples;
                history = row.history;
            }
            Start::Fork {
                case,
                at,
                sample: seed,
            } => {
                let row = read(case)?;
                table = row.replay(&plan.config, at)?;
                history.extend_from_slice(&row.history[..at]);
                samples.extend(row.summary.samples.into_iter().take_while(|s| s.at <= at));
                if let Some(seed) = seed {
                    table = sample(&table, seed)?;
                    samples.push(Sample { at, seed });
                }
            }
        }
        let pairing = if let Some(key) = inherited {
            key
        } else {
            let bytes =
                serde_json::to_vec(&(&plan.config, self.seed, self.swapped, &samples, &history))?;
            format!("{:x}", Sha256::digest(bytes))
        };
        let offset = history.len();
        let mut public_log = Default::default();
        let (status, group, error) = loop {
            let g = table.game();
            if let Some(out) = g.outcome() {
                let scored = matches!(
                    out.reason,
                    EndReason::ProvincesGone | EndReason::ColoniesGone | EndReason::PilesEmpty
                ) && out.resigned.is_empty();
                break (
                    if scored {
                        Status::Finished
                    } else {
                        Status::Unscored
                    },
                    format!("{:?}", out.reason),
                    None,
                );
            }
            let seat = table.deciding().context("no decision in a running game")?;
            if history.len() >= plan.steps
                || [PlayerId(0), PlayerId(1)]
                    .iter()
                    .any(|p| g.player(*p).turns_taken > plan.turns)
            {
                break (
                    Status::Limit,
                    if history.len() >= plan.steps {
                        "steps"
                    } else {
                        "turns"
                    }
                    .into(),
                    None,
                );
            }
            let role = seat.index() ^ usize::from(self.swapped);
            let forcing = offset == history.len() && plan.first.is_some();
            let action = programs.decide(&table, seat, role, forcing, &mut public_log);
            match action {
                Ok(Action::Answer(a)) => {
                    if let Err(e) = table.answer(seat, &a) {
                        break (Status::Invalid, "answer".into(), Some(e.to_string()));
                    }
                    history.push(a);
                }
                Err(e) => break (Status::Invalid, "policy".into(), Some(e.to_string())),
                _ if forcing => {
                    break (
                        Status::Invalid,
                        "first".into(),
                        Some("the forced fork decision did not supply an answer".into()),
                    );
                }
                Ok(Action::Ask(group)) => break (Status::Ask, group, None),
                Ok(Action::Stop(group)) => break (Status::Stop, group, None),
                Ok(Action::Break(group)) => break (Status::Breakpoint, group, None),
            }
        };
        let g = table.game();
        let players = [PlayerId(0), PlayerId(1)];
        let owned = players.map(|p| {
            let mut deck = BTreeMap::new();
            for id in g.player(p).owned() {
                *deck.entry(g.card(id).name().to_owned()).or_default() += 1;
            }
            deck
        });
        let summary = Summary {
            seed: self.seed,
            swapped: self.swapped,
            samples,
            pairing,
            answers: history.len(),
            status,
            group,
            error,
            deciding: table.deciding(),
            vp: players.map(|p| g.score(p)),
            turns: players.map(|p| g.player(p).turns_taken),
            owned,
            reason: g.outcome().map(|o| o.reason),
            winners: g.outcome().map(|o| o.winners.clone()).unwrap_or_default(),
        };
        Ok(Row { summary, history })
    }
}
