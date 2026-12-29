//! Rules scenarios: a staged position, steps played from it by any seat, and what should
//! then be so. `dominion scenario`, the MCP tool `run_scenario` and the rulings in
//! `data/rulings` all run through here. Nothing is hosted or kept. See docs/scenarios.md.

use crate::hub::{NewGame, config, engine};
use crate::steps::{Runner, counted, key};
use dominion_agent::Table;
use dominion_engine::{
    Card, GameConfig, Kind, Mat, Phase, PlayerId, PlayerZones, Stage, StagedPlayer, Zone,
};
use dominion_protocol::{AgentDecision, AgentView};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MAX_STEPS: usize = 200;
const MAX_STEP_TEXT: usize = 2000;
/// The most cards one list can name.
const MAX_CARDS: usize = 300;
const TIME_LIMIT: Duration = Duration::from_secs(10);

/// A position, the steps played from it, and what should be so along the way. Lists of cards
/// take counts: `["Copper x3", "Smithy"]`. Seats are `p1` to `p6`.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Scenario {
    /// What the scenario shows, e.g. "Moat blocks a second Militia too".
    pub name: Option<String>,
    /// Where the expected behavior comes from: a rulebook, a ruling's link.
    pub source: Option<String>,
    /// Kingdom piles besides those of the cards staged below, which are added for you. Any
    /// number will do.
    pub kingdom: Vec<String>,
    /// Events, Projects, Ways, Landmarks, Traits, an Ally or a Prophecy.
    pub landscapes: Vec<String>,
    /// Setup choices by the card that makes them: {"Young Witch": ["Cellar"]} (its Bane),
    /// {"Reckless": ["Smithy"]} (a Trait's pile), {"Black Market": [...]} (its deck, top first).
    pub setup: BTreeMap<String, Vec<String>>,
    /// Use Platinum and Colony (default false).
    pub colonies: bool,
    /// Start with Shelters (default false).
    pub shelters: bool,
    /// How many players, 2 to 6 (default 2, or as many as the seats given).
    pub players: Option<u8>,
    /// Decides every shuffle and random choice (default 1).
    pub seed: Option<u64>,
    /// Whose turn it is (default p1).
    pub turn: Option<String>,
    /// The phase it starts in: action (default), buy or night. Nothing that happens at the
    /// start of a game or turn does.
    pub phase: Option<String>,
    pub actions: Option<u32>,
    pub buys: Option<u32>,
    pub coins: Option<u32>,
    pub potions: Option<u32>,
    pub p1: Option<Seat>,
    pub p2: Option<Seat>,
    pub p3: Option<Seat>,
    pub p4: Option<Seat>,
    pub p5: Option<Seat>,
    pub p6: Option<Seat>,
    pub trash: Vec<String>,
    /// Cards left in a pile, e.g. {"Province": 1}. Piles otherwise hold what a game would
    /// leave them.
    pub piles: BTreeMap<String, usize>,
    /// The next Boons, first to be received first.
    pub boons: Vec<String>,
    /// The next Hexes, first to be received first.
    pub hexes: Vec<String>,
    /// What happens, in order. A step is the text to do, or {do, refused, expect}. The text
    /// is the seat, then what it does: `p1: play Militia` or `p2: pick Moat`. With no seat it
    /// is whoever must decide. Steps separated by `;` are `play A, B x2`, `play A as Way of
    /// the Ox`, `treasures`, `buy A`, `pay N` (Debt), `coffers N`, `villagers N`, `end` (the
    /// Action phase), `next` (the turn), `pick A, B` (answer any question by card, option
    /// text or option number, in order), `pick none` and `name CARD`. Questions with one
    /// possible answer are answered for you.
    #[serde(deserialize_with = "steps")]
    #[schemars(with = "Vec<StepForm>")]
    pub steps: Vec<Step>,
    /// Also return the whole state after every step, not only the last.
    pub states: bool,
}

/// What a player has. Give any of hand, deck, discard, in_play or mats and they own exactly
/// the cards given; give none and they have the hand and deck the seed deals.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Seat {
    pub hand: Option<Vec<String>>,
    /// Top first.
    pub deck: Option<Vec<String>>,
    /// Top first.
    pub discard: Option<Vec<String>>,
    /// Cards already played this turn. They have no effect underway: to have a Duration's,
    /// play it.
    pub in_play: Option<Vec<String>>,
    /// By mat: tavern, island, native-village or exile.
    pub mats: BTreeMap<String, Vec<String>>,
    pub vp_tokens: Option<i32>,
    pub coffers: Option<u32>,
    pub villagers: Option<u32>,
    pub favors: Option<u32>,
    pub debt: Option<u32>,
    /// Projects this player has a cube on.
    pub projects: Vec<String>,
    pub artifacts: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Step {
    /// What is done, as text. Leave it out to only check.
    #[serde(rename = "do")]
    pub act: Option<String>,
    /// The step must turn out impossible, e.g. a card that can't be bought.
    pub refused: bool,
    /// What must be so afterwards.
    pub expect: Option<Expect>,
}

/// How a step is written, for the schema: its text alone, or in full.
#[derive(JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum StepForm {
    Text(String),
    Full(Box<Step>),
}

/// Either form of each step, keeping serde's message about what is wrong with one.
fn steps<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Step>, D::Error> {
    struct Form(Step);
    impl<'de> Deserialize<'de> for Form {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Form, D::Error> {
            struct Visitor;
            impl<'de> serde::de::Visitor<'de> for Visitor {
                type Value = Form;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a step's text, or a table of do, refused and expect")
                }
                fn visit_str<E>(self, text: &str) -> Result<Form, E> {
                    Ok(Form(Step {
                        act: Some(text.into()),
                        ..Step::default()
                    }))
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(self, m: A) -> Result<Form, A::Error> {
                    Step::deserialize(serde::de::value::MapAccessDeserializer::new(m)).map(Form)
                }
            }
            d.deserialize_any(Visitor)
        }
    }
    Ok(Vec::<Form>::deserialize(d)?
        .into_iter()
        .map(|f| f.0)
        .collect())
}

/// What must be so. Only what is given is checked.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Expect {
    /// Who must decide something now: a seat, or "none" once the game is over.
    pub asked: Option<String>,
    /// Text in the open question.
    pub prompt: Option<String>,
    /// Options the open question must have: an option's card, or text in its label
    /// ("Buy Province").
    pub offers: Vec<String>,
    /// Options the open question must not have.
    pub not_offers: Vec<String>,
    /// Whose turn it is.
    pub turn: Option<String>,
    pub phase: Option<String>,
    pub actions: Option<u32>,
    pub buys: Option<u32>,
    pub coins: Option<u32>,
    pub potions: Option<u32>,
    pub p1: Option<ExpectSeat>,
    pub p2: Option<ExpectSeat>,
    pub p3: Option<ExpectSeat>,
    pub p4: Option<ExpectSeat>,
    pub p5: Option<ExpectSeat>,
    pub p6: Option<ExpectSeat>,
    /// Exactly these cards, in any order.
    pub trash: Option<Vec<String>>,
    /// Cards left in each of these piles.
    pub piles: BTreeMap<String, usize>,
    /// Text in the log lines this step added, one entry per line looked for.
    pub log: Vec<String>,
    /// Text in none of the log lines this step added.
    pub not_log: Vec<String>,
}

/// Card lists must match exactly, in any order but the deck's.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct ExpectSeat {
    pub hand: Option<Vec<String>>,
    pub hand_size: Option<usize>,
    /// The whole deck, top first.
    pub deck: Option<Vec<String>>,
    pub deck_size: Option<usize>,
    /// The cards on top of the deck, top first.
    pub deck_top: Option<Vec<String>>,
    pub discard: Option<Vec<String>>,
    pub in_play: Option<Vec<String>>,
    pub set_aside: Option<Vec<String>>,
    pub mats: BTreeMap<String, Vec<String>>,
    /// How many copies the player owns, wherever they are: {"Curse": 0}.
    pub owns: BTreeMap<String, usize>,
    /// Their score as it stands.
    pub vp: Option<i32>,
    pub vp_tokens: Option<i32>,
    pub coffers: Option<u32>,
    pub villagers: Option<u32>,
    pub favors: Option<u32>,
    pub debt: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Every check held.
    Passed,
    /// A check didn't hold.
    Failed,
    /// A step couldn't be done, so the rest wasn't.
    Stopped,
    /// The engine panicked: a bug, whatever the ruling.
    EngineError,
    /// Everything was done, and nothing was checked.
    Unchecked,
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub result: Verdict,
    /// What didn't hold or couldn't be done.
    pub problems: Vec<String>,
    pub steps: Vec<StepReport>,
    /// The question now open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<Open>,
    pub state: State,
}

#[derive(Clone, Debug, Serialize)]
pub struct StepReport {
    #[serde(rename = "do", skip_serializing_if = "Option::is_none")]
    pub act: Option<String>,
    pub log: Vec<String>,
    /// Why it couldn't be done.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Open {
    pub asked: String,
    pub prompt: String,
    pub min: Option<u32>,
    pub max: Option<u32>,
    pub options: Vec<String>,
}

/// The whole table, hidden cards too.
#[derive(Clone, Debug, Serialize)]
pub struct State {
    pub turn: String,
    pub phase: String,
    pub actions: u32,
    pub buys: u32,
    pub coins: u32,
    pub potions: u32,
    pub players: BTreeMap<String, SeatState>,
    pub trash: Vec<String>,
    pub piles: BTreeMap<String, usize>,
    /// Lasting effects, as `agent-view@2` has them.
    pub effects: Vec<serde_json::Value>,
    pub extra_turns: Vec<serde_json::Value>,
    pub notes: Vec<serde_json::Value>,
    /// How the game ended, if it has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SeatState {
    pub hand: Vec<String>,
    /// Top first.
    pub deck: Vec<String>,
    /// Top first.
    pub discard: Vec<String>,
    pub in_play: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub set_aside: Vec<String>,
    /// Being looked at or revealed, off the deck.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub looking: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub mats: BTreeMap<String, Vec<String>>,
    pub vp: i32,
    /// Tokens, Projects, Artifacts, States and Boons kept: those the player has.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub has: BTreeMap<String, serde_json::Value>,
}

const MATS: [(&str, Mat); 4] = [
    ("tavern", Mat::Tavern),
    ("island", Mat::Island),
    ("native-village", Mat::NativeVillage),
    ("exile", Mat::Exile),
];

fn mat(name: &str) -> Result<Mat, String> {
    (MATS.iter())
        .find(|(n, _)| key(n) == key(name))
        .map(|&(_, mat)| mat)
        .ok_or_else(|| {
            format!("{name:?} is not a mat; those are tavern, island, native-village and exile")
        })
}

fn seat(name: &str) -> Result<PlayerId, String> {
    let n = (name.trim().to_lowercase().strip_prefix('p'))
        .and_then(|n| n.parse::<u8>().ok())
        .filter(|n| (1..=6).contains(n));
    n.map(|n| PlayerId(n - 1))
        .ok_or_else(|| format!("{name:?} is not a seat; those are p1, p2, ..."))
}

fn seat_name(p: PlayerId) -> String {
    format!("p{}", p.0 + 1)
}

fn card(name: &str) -> Result<Card, String> {
    Card::from_name(name).ok_or_else(|| format!("no card is named {name:?}"))
}

fn cards(names: &[String]) -> Result<Vec<Card>, String> {
    let mut out = vec![];
    for item in names {
        let (name, n) = counted(item.trim());
        out.extend(std::iter::repeat_n(card(name)?, n));
        if out.len() > MAX_CARDS {
            return Err(format!("a list names more than {MAX_CARDS} cards"));
        }
    }
    Ok(out)
}

/// `cards` with neighbours of one name counted together.
fn listed(cards: &[Card]) -> Vec<String> {
    (cards.chunk_by(|a, b| a == b))
        .map(|run| match run.len() {
            1 => run[0].name().to_string(),
            n => format!("{} x{n}", run[0].name()),
        })
        .collect()
}

fn sorted(mut cards: Vec<Card>) -> Vec<Card> {
    cards.sort_by_key(|c| c.name());
    cards
}

fn top_first(mut cards: Vec<Card>) -> Vec<Card> {
    cards.reverse();
    cards
}

/// The scenario in the file at `path` (`-`: standard input).
pub fn read(path: &Path) -> Result<Scenario, String> {
    let text = if path == Path::new("-") {
        std::io::read_to_string(std::io::stdin())
    } else {
        std::fs::read_to_string(path)
    };
    Scenario::parse(&text.map_err(|e| e.to_string())?)
}

/// The scenario files anywhere under `dir`, in order.
pub fn files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = vec![];
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            found.extend(files(&path)?);
        } else if path.extension().is_some_and(|e| e == "toml" || e == "json") {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

impl Seat {
    fn staged(&self) -> Result<StagedPlayer, String> {
        let own = |zone: &Option<Vec<String>>| cards(zone.as_deref().unwrap_or_default());
        let any = [&self.hand, &self.deck, &self.discard, &self.in_play]
            .iter()
            .any(|z| z.is_some())
            || !self.mats.is_empty();
        let zones = match any {
            false => None,
            true => Some(PlayerZones {
                deck: top_first(own(&self.deck)?),
                hand: own(&self.hand)?,
                discard: top_first(own(&self.discard)?),
                in_play: own(&self.in_play)?,
                set_aside: vec![],
                mats: (self.mats.iter())
                    .map(|(name, on)| Ok((mat(name)?, cards(on)?)))
                    .collect::<Result<_, String>>()?,
            }),
        };
        Ok(StagedPlayer {
            zones,
            vp_tokens: self.vp_tokens,
            coffers: self.coffers,
            villagers: self.villagers,
            favors: self.favors,
            debt: self.debt,
            projects: cards(&self.projects)?,
            artifacts: cards(&self.artifacts)?,
        })
    }
}

impl Scenario {
    /// A scenario from a file's text: JSON if it is an object, else TOML.
    pub fn parse(text: &str) -> Result<Scenario, String> {
        if text.trim_start().starts_with('{') {
            serde_json::from_str(text).map_err(|e| e.to_string())
        } else {
            toml::from_str(text).map_err(|e| e.to_string())
        }
    }

    fn stage(&self) -> Result<Stage, String> {
        let seats = [&self.p1, &self.p2, &self.p3, &self.p4, &self.p5, &self.p6];
        let given = seats.iter().rposition(|s| s.is_some()).map_or(0, |i| i + 1);
        let n = self.players.unwrap_or(given.max(2) as u8);
        if given > n as usize {
            return Err(format!(
                "p{given} is given a position in a game of {n} players"
            ));
        }
        let players = (seats[..given].iter())
            .enumerate()
            .map(|(i, s)| match s {
                None => Ok(StagedPlayer::default()),
                Some(s) => s.staged().map_err(|e| format!("p{}: {e}", i + 1)),
            })
            .collect::<Result<Vec<_>, String>>()?;
        let trash = cards(&self.trash)?;
        let piles = (self.piles.iter())
            .map(|(name, &n)| Ok((card(name)?, n)))
            .collect::<Result<BTreeMap<_, _>, String>>()?;

        let config = self.config(n, &players, &trash, &piles)?;
        let phase = match self.phase.as_deref().map(key).as_deref() {
            None | Some("action") => Phase::Action,
            Some("buy") => Phase::Buy,
            Some("night") => Phase::Night,
            Some(other) => {
                return Err(format!(
                    "{other:?} is not a phase to start in: action, buy or night"
                ));
            }
        };
        Ok(Stage {
            players,
            trash,
            piles,
            boons: cards(&self.boons)?,
            hexes: cards(&self.hexes)?,
            player: self.turn.as_deref().map_or(Ok(PlayerId(0)), seat)?,
            phase,
            actions: self.actions.unwrap_or(1),
            buys: self.buys.unwrap_or(1),
            coins: self.coins.unwrap_or(0),
            potions: self.potions.unwrap_or(0),
            ..Stage::new(config)
        })
    }

    /// The game's setup, with the Kingdom piles and Projects of what is staged added.
    fn config(
        &self,
        players: u8,
        staged: &[StagedPlayer],
        trash: &[Card],
        piles: &BTreeMap<Card, usize>,
    ) -> Result<GameConfig, String> {
        let mut kingdom = cards(&self.kingdom)?;
        let mut landscapes = cards(&self.landscapes)?;
        let chosen = (self.setup.values())
            .map(|names| cards(names))
            .collect::<Result<Vec<_>, String>>()?
            .concat();
        let mut used: Vec<Card> = trash.iter().chain(piles.keys()).copied().collect();
        for player in staged {
            if let Some(z) = &player.zones {
                used.extend(
                    [&z.hand, &z.deck, &z.discard, &z.in_play]
                        .into_iter()
                        .flatten(),
                );
                used.extend(z.mats.values().flatten());
            }
            for &project in &player.projects {
                if project.kind() == Kind::Project && !landscapes.contains(&project) {
                    landscapes.push(project);
                }
            }
        }
        for card in used {
            let pile = card.def().pile.unwrap_or(card);
            let known = [card, pile];
            if pile.def().kingdom && !(kingdom.iter().chain(&chosen)).any(|c| known.contains(c)) {
                kingdom.push(pile);
            }
        }
        if kingdom.is_empty() {
            // An empty kingdom would be dealt at random.
            kingdom.push(Card::Village);
        }
        let names = |cards: Vec<Card>| cards.iter().map(|c| c.name().to_string()).collect();
        config(&NewGame {
            players,
            kingdom: names(kingdom),
            landscapes: names(landscapes),
            setup: self.setup.clone().into_iter().collect(),
            seed: Some(self.seed.unwrap_or(1)),
            colonies: Some(self.colonies),
            shelters: Some(self.shelters),
            ..NewGame::default()
        })
        .map_err(|e| e.to_string())
    }

    /// Plays the scenario. An error is one in how it is written.
    pub fn run(&self) -> Result<Report, String> {
        if self.steps.len() > MAX_STEPS {
            return Err(format!("a scenario has at most {MAX_STEPS} steps"));
        }
        let started = Instant::now();
        let stage = self.stage()?;
        let mut table = engine(|| Table::staged("scenario", stage))
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let mut problems = vec![];
        let mut steps = vec![];
        let mut checked = false;
        let mut broken = None;
        for (i, step) in self.steps.iter().enumerate() {
            let at = |what: String| match &step.act {
                Some(act) => format!("step {} ({act}): {what}", i + 1),
                None => format!("step {}: {what}", i + 1),
            };
            if started.elapsed() > TIME_LIMIT {
                return Err(at("the scenario takes too long to run".into()));
            }
            let from = table.game().log().len();
            let mut refused = None;
            if let Some(act) = &step.act {
                let (who, text) = match act.split_once(':') {
                    Some((who, text)) if seat(who).is_ok() => (Some(seat(who)?), text),
                    _ => (None, act.as_str()),
                };
                if text.len() > MAX_STEP_TEXT {
                    return Err(at(format!("a step is at most {MAX_STEP_TEXT} characters")));
                }
                if who.is_some_and(|p| p.index() >= table.names().len()) {
                    return Err(at("there is no such seat in this game".into()));
                }
                match who.or(table.deciding()) {
                    None => refused = Some("the game is over".to_string()),
                    Some(p) => {
                        let mut runner = Runner::new(table.clone(), p, false, None);
                        match engine(|| runner.run(text)) {
                            Err(e) => {
                                problems.push(at(e.to_string()));
                                broken = Some(Verdict::EngineError);
                            }
                            Ok(Err(e)) => return Err(at(e)),
                            Ok(Ok(stopped)) => {
                                table = runner.table;
                                refused = stopped.map(|(at, why)| format!("{at:?}: {why}"));
                            }
                        }
                    }
                }
            }
            let log = log_since(&table, from);
            if broken.is_none() {
                match (&refused, step.refused) {
                    (Some(why), false) => {
                        let mut why = why.clone();
                        if let Some(open) = open(&table).filter(|_| !why.contains("Open: ")) {
                            let _ = write!(why, ". Open: {}", open.text());
                        }
                        problems.push(at(format!("can't be done. {why}")));
                        broken = Some(Verdict::Stopped);
                    }
                    (None, true) => {
                        checked = true;
                        problems.push(at("was done, but should have been refused".into()));
                    }
                    (Some(_), true) => checked = true,
                    (None, false) => {}
                }
            }
            if let Some(expect) = step.expect.as_ref().filter(|_| broken.is_none()) {
                checked = true;
                problems.extend(expect.check(&table, &log)?.into_iter().map(at));
            }
            steps.push(StepReport {
                act: step.act.clone(),
                log,
                refused,
                state: self.states.then(|| state(&table)),
            });
            if broken.is_some() {
                break;
            }
        }
        Ok(Report {
            name: self.name.clone(),
            result: match broken {
                Some(verdict) => verdict,
                None if !problems.is_empty() => Verdict::Failed,
                None if checked => Verdict::Passed,
                None => Verdict::Unchecked,
            },
            problems,
            steps,
            open: open(&table),
            state: state(&table),
        })
    }
}

fn spectated(table: &Table, log_from: usize) -> AgentView {
    table
        .watch_view(log_from)
        .expect("a staged table keeps a watcher")
}

fn log_since(table: &Table, from: usize) -> Vec<String> {
    let log = spectated(table, from).since_last_decision;
    log.into_iter().map(|e| e.text).collect()
}

fn decision(table: &Table) -> Option<(PlayerId, AgentDecision)> {
    let p = table.deciding()?;
    Some((p, table.view(p).decision?))
}

fn open(table: &Table) -> Option<Open> {
    let (p, d) = decision(table)?;
    Some(Open {
        asked: seat_name(p),
        prompt: d.prompt,
        min: d.min,
        max: d.max,
        options: d.options.into_iter().map(|o| o.label).collect(),
    })
}

impl Open {
    fn text(&self) -> String {
        let options: Vec<String> = (self.options.iter().enumerate())
            .map(|(i, label)| format!("{i}: {label}"))
            .collect();
        format!(
            "{} is asked: {} [{}]",
            self.asked,
            self.prompt,
            options.join("; ")
        )
    }
}

fn state(table: &Table) -> State {
    let game = table.game();
    let view = spectated(table, game.log().len());
    let bag = |zone| listed(&sorted(game.names_in(zone)));
    let json = |v: serde_json::Result<serde_json::Value>| v.expect("a view serializes");
    let players = (0..game.num_players())
        .map(|i| {
            let p = PlayerId(i as u8);
            let pl = game.player(p);
            let mut has = BTreeMap::new();
            for (name, n) in [
                ("vp_tokens", i64::from(pl.vp_tokens)),
                ("coffers", pl.coffers.into()),
                ("villagers", pl.villagers.into()),
                ("favors", pl.favors.into()),
                ("debt", pl.debt.into()),
                ("minus_card_token", pl.minus_card.into()),
                ("minus_coin_token", pl.minus_coin.into()),
                ("journey_token_face_down", (!pl.journey_face_up).into()),
            ] {
                if n != 0 {
                    has.insert(name.to_string(), n.into());
                }
            }
            let seen = &view.opponents[i];
            if !seen.adventure_tokens.is_empty() {
                let tokens = serde_json::to_value(&seen.adventure_tokens);
                has.insert("adventure_tokens".into(), json(tokens));
            }
            for (name, held) in [
                ("projects", &seen.projects),
                ("states", &seen.states),
                ("boons", &seen.boons),
                ("artifacts", &seen.artifacts),
            ] {
                if !held.is_empty() {
                    has.insert(name.into(), held.clone().into());
                }
            }
            let seat = SeatState {
                hand: bag(Zone::Hand(p)),
                deck: listed(&top_first(game.names_in(Zone::Deck(p)))),
                discard: listed(&top_first(game.names_in(Zone::Discard(p)))),
                in_play: listed(&game.names_in(Zone::InPlay(p))),
                set_aside: bag(Zone::SetAside(p)),
                looking: listed(&game.names_in(Zone::Looking(p))),
                mats: (MATS.iter())
                    .filter(|(_, mat)| !pl.mat(*mat).is_empty())
                    .map(|&(name, mat)| (name.to_string(), bag(Zone::Mat(p, mat))))
                    .collect(),
                vp: game.score(p),
                has,
            };
            (seat_name(p), seat)
        })
        .collect();
    let turn = game.turn();
    State {
        turn: seat_name(turn.player),
        phase: phase_name(turn.phase),
        actions: turn.actions,
        buys: turn.buys,
        coins: turn.coins,
        potions: turn.potions,
        players,
        trash: bag(Zone::Trash),
        piles: (game.piles().iter())
            .filter(|p| !p.holder && !p.removed)
            .map(|p| (p.card.name().to_string(), p.cards.len()))
            .collect(),
        effects: (view.lasting.iter())
            .map(|l| json(serde_json::to_value(l)))
            .collect(),
        extra_turns: (view.extra_turns.iter())
            .map(|t| json(serde_json::to_value(t)))
            .collect(),
        notes: (view.notes.iter())
            .map(|n| json(serde_json::to_value(n)))
            .collect(),
        outcome: view.game.result.map(|r| json(serde_json::to_value(r))),
    }
}

fn phase_name(phase: Phase) -> String {
    format!("{phase:?}").to_lowercase()
}

/// Whether the question has an option on `wanted`: its card, or text in its label.
fn offers(d: &AgentDecision, wanted: &str) -> bool {
    let wanted = key(wanted);
    (d.options.iter()).any(|o| {
        o.card.as_deref().is_some_and(|c| key(c) == wanted) || key(&o.label).contains(&wanted)
    })
}

/// Collects what isn't as expected.
struct Checks(Vec<String>);

impl Checks {
    fn same<T: PartialEq + std::fmt::Display>(&mut self, what: &str, want: Option<T>, is: T) {
        if let Some(want) = want.filter(|w| *w != is) {
            self.0.push(format!("{what} is {is}, expected {want}"));
        }
    }

    fn text(&mut self, what: &str, want: &Option<String>, is: &str) {
        if let Some(want) = want.as_ref().filter(|w| key(w) != key(is)) {
            self.0.push(format!("{what} is {is}, expected {want}"));
        }
    }

    fn list(&mut self, what: &str, want: Vec<Card>, is: Vec<Card>) {
        if want != is {
            let text = |cards: &[Card]| format!("[{}]", listed(cards).join(", "));
            self.0
                .push(format!("{what} is {}, expected {}", text(&is), text(&want)));
        }
    }

    fn bag(&mut self, what: &str, want: &Option<Vec<String>>, is: Vec<Card>) -> Result<(), String> {
        if let Some(want) = want {
            self.list(what, sorted(cards(want)?), sorted(is));
        }
        Ok(())
    }
}

impl Expect {
    /// What of this isn't so, `log` being the lines the step added.
    fn check(&self, table: &Table, log: &[String]) -> Result<Vec<String>, String> {
        let mut c = Checks(vec![]);
        let game = table.game();
        let turn = game.turn();
        let open = decision(table);
        let asked = open
            .as_ref()
            .map_or("none".to_string(), |(p, _)| seat_name(*p));
        c.text("asked", &self.asked, &asked);
        let asks = (open.as_ref()).map_or("nothing", |(_, d)| d.prompt.as_str());
        if let Some(want) = &self.prompt
            && !key(asks).contains(&key(want))
        {
            c.0.push(format!(
                "the open question is {asks:?}, expected {want:?} in it"
            ));
        }
        for (wanted, should) in (self.offers.iter().map(|o| (o, true)))
            .chain(self.not_offers.iter().map(|o| (o, false)))
        {
            if (open.as_ref()).is_some_and(|(_, d)| offers(d, wanted)) != should {
                let not = if should { "doesn't offer" } else { "offers" };
                c.0.push(format!("{asked} is asked {asks:?}, which {not} {wanted:?}"));
            }
        }
        c.text("turn", &self.turn, &seat_name(turn.player));
        c.text("phase", &self.phase, &phase_name(turn.phase));
        c.same("actions", self.actions, turn.actions);
        c.same("buys", self.buys, turn.buys);
        c.same("coins", self.coins, turn.coins);
        c.same("potions", self.potions, turn.potions);
        c.bag("trash", &self.trash, game.names_in(Zone::Trash))?;
        for (name, &want) in &self.piles {
            let pile = game.pile_of(card(name)?);
            let pile = pile.ok_or_else(|| format!("there is no {name} pile in this game"))?;
            c.same(
                &format!("the {name} pile"),
                Some(want),
                game.pile(pile).cards.len(),
            );
        }
        for want in &self.log {
            if !log.iter().any(|l| l.contains(want)) {
                c.0.push(format!("no new log line says {want:?}"));
            }
        }
        for unwanted in &self.not_log {
            if let Some(line) = log.iter().find(|l| l.contains(unwanted)) {
                c.0.push(format!("the log says {line:?}"));
            }
        }
        let seats = [&self.p1, &self.p2, &self.p3, &self.p4, &self.p5, &self.p6];
        for (i, want) in seats.into_iter().enumerate() {
            let Some(want) = want else { continue };
            if i >= game.num_players() {
                return Err(format!("p{} is not in this game", i + 1));
            }
            want.check(&mut c, table, PlayerId(i as u8))?;
        }
        Ok(c.0)
    }
}

impl ExpectSeat {
    fn check(&self, c: &mut Checks, table: &Table, p: PlayerId) -> Result<(), String> {
        let game = table.game();
        let pl = game.player(p);
        let what = |zone: &str| format!("{}.{zone}", seat_name(p));
        let deck = top_first(game.names_in(Zone::Deck(p)));
        c.bag(&what("hand"), &self.hand, game.names_in(Zone::Hand(p)))?;
        c.same(&what("hand_size"), self.hand_size, pl.hand.len());
        if let Some(top) = &self.deck_top {
            let top = cards(top)?;
            let is = deck[..top.len().min(deck.len())].to_vec();
            c.list(&what("deck_top"), top, is);
        }
        c.same(&what("deck_size"), self.deck_size, deck.len());
        if let Some(want) = &self.deck {
            c.list(&what("deck"), cards(want)?, deck);
        }
        c.bag(
            &what("discard"),
            &self.discard,
            game.names_in(Zone::Discard(p)),
        )?;
        c.bag(
            &what("in_play"),
            &self.in_play,
            game.names_in(Zone::InPlay(p)),
        )?;
        c.bag(
            &what("set_aside"),
            &self.set_aside,
            game.names_in(Zone::SetAside(p)),
        )?;
        for (name, want) in &self.mats {
            let on = game.names_in(Zone::Mat(p, mat(name)?));
            c.bag(&what(name), &Some(want.clone()), on)?;
        }
        for (name, &want) in &self.owns {
            let wanted = card(name)?;
            let own = pl.owned().filter(|&id| game.printed(id) == wanted).count();
            c.same(&format!("{} {name} count", seat_name(p)), Some(want), own);
        }
        c.same(&what("vp"), self.vp, game.score(p));
        c.same(&what("vp_tokens"), self.vp_tokens, pl.vp_tokens);
        c.same(&what("coffers"), self.coffers, pl.coffers);
        c.same(&what("villagers"), self.villagers, pl.villagers);
        c.same(&what("favors"), self.favors, pl.favors);
        c.same(&what("debt"), self.debt, pl.debt);
        Ok(())
    }
}

impl Report {
    /// Nothing is wrong with it: every check held, or there was none.
    pub fn ok(&self) -> bool {
        matches!(self.result, Verdict::Passed | Verdict::Unchecked)
    }

    /// Its result in a line.
    pub fn headline(&self) -> String {
        let result = match self.result {
            Verdict::Passed => "PASSED",
            Verdict::Failed => "FAILED",
            Verdict::Stopped => "STOPPED",
            Verdict::EngineError => "ENGINE ERROR",
            Verdict::Unchecked => "DONE (nothing to check)",
        };
        match &self.name {
            Some(name) => format!("{result}: {name}"),
            None => result.to_string(),
        }
    }

    pub fn text(&self) -> String {
        let mut out = self.headline();
        for problem in &self.problems {
            let _ = write!(out, "\n  {problem}");
        }
        for (i, step) in self.steps.iter().enumerate() {
            let act = step.act.as_deref().unwrap_or("(check)");
            let _ = write!(out, "\n\n{}. {act}", i + 1);
            for line in &step.log {
                let _ = write!(out, "\n   {line}");
            }
            if let Some(why) = &step.refused {
                let _ = write!(out, "\n   refused: {why}");
            }
            if let Some(state) = &step.state {
                out.push_str(&state.text());
            }
        }
        out.push_str("\n\nSTATE");
        out.push_str(&self.state.text());
        if let Some(open) = &self.open {
            let _ = write!(out, "\n\nOPEN {}", open.text());
        }
        out
    }
}

impl State {
    fn text(&self) -> String {
        let mut out = format!(
            "\n  {}'s {} phase: {} Actions, {} Buys, ${}",
            self.turn, self.phase, self.actions, self.buys, self.coins
        );
        if self.potions > 0 {
            let _ = write!(out, ", {} Potions", self.potions);
        }
        for (name, seat) in &self.players {
            let _ = write!(out, "\n  {name} ({} VP)", seat.vp);
            let zones = [
                ("hand", &seat.hand),
                ("in play", &seat.in_play),
                ("deck, top first", &seat.deck),
                ("discard, top first", &seat.discard),
                ("set aside", &seat.set_aside),
                ("looking at", &seat.looking),
            ];
            let mats = seat.mats.iter().map(|(name, on)| (name.as_str(), on));
            for (zone, cards) in zones.into_iter().chain(mats) {
                if !cards.is_empty() {
                    let _ = write!(out, "\n    {zone}: {}", cards.join(", "));
                }
            }
            for (what, n) in &seat.has {
                let _ = write!(out, "\n    {what}: {n}");
            }
        }
        if !self.trash.is_empty() {
            let _ = write!(out, "\n  trash: {}", self.trash.join(", "));
        }
        let piles: Vec<String> = self.piles.iter().map(|(p, n)| format!("{p} {n}")).collect();
        let _ = write!(out, "\n  piles: {}", piles.join(", "));
        for (what, list) in [
            ("effect", &self.effects),
            ("extra turn", &self.extra_turns),
            ("note", &self.notes),
        ] {
            for v in list {
                let _ = write!(out, "\n  {what}: {v}");
            }
        }
        if let Some(outcome) = &self.outcome {
            let _ = write!(out, "\n  game over: {outcome}");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> Report {
        Scenario::parse(text).unwrap().run().unwrap()
    }

    #[test]
    fn a_failed_check_says_what_is_so() {
        let report = run(
            r#"{"p1": {"hand": ["Smithy"], "deck": ["Gold", "Copper x4"]},
            "steps": [{"do": "play Smithy", "expect": {"p1": {"hand": ["Copper x3"]}}}]}"#,
        );
        assert_eq!(report.result, Verdict::Failed);
        assert!(
            report.problems[0].contains("p1.hand is [Copper x2, Gold], expected [Copper x3]"),
            "{:?}",
            report.problems
        );
        assert_eq!(report.state.players["p1"].deck, ["Copper x2"]);
        assert_eq!(report.state.piles["Smithy"], 9);
    }

    #[test]
    fn a_step_that_cannot_be_done_stops_the_scenario_unless_it_should_be_refused() {
        let position = r#""p1": {"hand": ["Militia"]}, "p2": {"hand": ["Copper x4", "Estate"]}"#;
        let report = run(&format!(
            r#"{{{position}, "steps": ["p1: play Militia", "p1: next", "p2: pick Copper x2"]}}"#
        ));
        assert_eq!(report.result, Verdict::Stopped);
        assert_eq!(report.steps.len(), 2);
        assert_eq!(report.open.as_ref().unwrap().asked, "p2");
        assert!(
            report.problems[0].contains("Open: p2 is asked"),
            "{:?}",
            report.problems
        );
        let report = run(&format!(
            r#"{{{position}, "steps": [{{"do": "p1: buy Gold", "refused": true}}]}}"#
        ));
        assert_eq!(report.result, Verdict::Passed);
    }

    #[test]
    fn a_position_can_be_staged_in_any_seat_and_phase_with_what_it_has() {
        let report = run(r#"
            turn = "p2"
            phase = "buy"
            coins = 3
            landscapes = ["Way of the Ox"]
            boons = ["The Sea's Gift"]
            states = true
            kingdom = ["Bard"]
            [p2]
            hand = ["Copper"]
            coffers = 2
            projects = ["Cathedral"]
            mats = { exile = ["Gold"] }
            [piles]
            Province = 1
            [[steps]]
            do = "p2: coffers 2; play Copper; buy Duchy"
            [steps.expect]
            piles = { Duchy = 7, Province = 1, Gold = 29 }
            log = ["buys Duchy"]
        "#);
        assert_eq!(report.result, Verdict::Passed, "{}", report.text());
        assert!(report.steps[0].state.is_some());
        assert_eq!(report.state.players["p2"].mats["exile"], ["Gold"]);
        assert_eq!(report.state.players["p2"].has["projects"][0], "Cathedral");
    }

    #[test]
    fn mistakes_in_a_scenario_are_named() {
        let error = |text: &str| match Scenario::parse(text) {
            Err(e) => e,
            Ok(s) => s.run().unwrap_err(),
        };
        for (text, says) in [
            (r#"{"p1": {"hand": ["Smithee"]}}"#, "Smithee"),
            (
                r#"{"p1": {"hand": ["Horse"]}}"#,
                "Horse is not in this game",
            ),
            (r#"{"steps": [{"do": "next", "expects": {}}]}"#, "expects"),
            (r#"{"steps": ["p1: dance"]}"#, "is not a step"),
            (r#"{"steps": ["p4: next"]}"#, "no such seat"),
            (r#"{"piles": {"Province": 99}}"#, "at most 8"),
            (
                r#"{"p1": {"hand": ["Copper x999999999"]}}"#,
                "no card is named",
            ),
        ] {
            let e = error(text);
            assert!(e.contains(says), "{text}: {e}");
        }
    }
}
