use super::deliberation::Rule;
use crate::{
    bench::{backend::Backend, kingdom},
    hub::{self, NewGame},
    t3::OptionValue,
};
use dominion_engine::{Game, Site, Step};
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub kingdom: Kingdom,
    pub researchers: BTreeMap<String, Researcher>,
    pub participants: Participants,
    pub decision: Rule,
    pub budget: Budget,
    pub seed: Option<u64>,
    #[serde(default)]
    pub pause_before_play: bool,
    pub token_env: Option<String>,
    pub critique_focus: Option<String>,
    pub reuse_proposals: Option<String>,
    pub verification_seeds: Option<Vec<u64>>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Researcher {
    #[serde(default)]
    pub provider_instance: String,
    pub native: Option<Backend>,
    pub effort: Option<String>,
    pub planning_effort: Option<String>,
    pub model: String,
    #[serde(default)]
    pub options: BTreeMap<String, OptionValue>,
    pub notes: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kingdom {
    cards: Vec<String>,
    #[serde(default)]
    landscapes: Vec<String>,
    colonies: Option<bool>,
    shelters: Option<bool>,
    #[serde(default)]
    setup: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Participants {
    pub propose: Vec<String>,
    #[serde(default)]
    pub critique: Vec<String>,
    pub play: Vec<String>,
    pub validate: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub rounds: usize,
    pub pairs_per_player_per_round: usize,
    pub validation_pairs_per_player: usize,
    pub max_games: usize,
    pub max_research_calls: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Plan {
    pub spec: Spec,
    pub setup_seed: u64,
    pub deliberation_seed: u64,
    pub exploration: Vec<u64>,
    pub validation: Vec<u64>,
    pub replacements: Vec<u64>,
    pub game: NewGame,
    pub brief: String,
}

impl Spec {
    pub fn prepare(self) -> Result<Plan, String> {
        if let Some(source) = &self.reuse_proposals {
            super::check_name(source)?;
        }
        let p = &self.participants;
        let b = &self.budget;
        for (role, names) in [
            ("propose", p.propose.as_slice()),
            ("critique", &p.critique),
            ("play", &p.play),
            ("validate", &p.validate),
            ("decision", self.decision.panel()),
        ] {
            if (names.is_empty() && role != "critique")
                || names.iter().any(|s| s.trim().is_empty())
                || names.iter().collect::<BTreeSet<_>>().len() != names.len()
            {
                return Err(format!("{role} requires distinct nonblank names"));
            }
            if !matches!(role, "play" | "validate") {
                for name in names {
                    if !self.researchers.contains_key(name) {
                        return Err(format!("unknown {role} researcher {name}"));
                    }
                }
            }
        }
        for (id, r) in &self.researchers {
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
                || r.model.trim().is_empty()
                || match r.native {
                    Some(backend) => {
                        !backend.native()
                            || !r.provider_instance.is_empty()
                            || !r.options.is_empty()
                    }
                    None => {
                        r.provider_instance.trim().is_empty()
                            || r.effort.is_some()
                            || r.planning_effort.is_some()
                    }
                }
            {
                return Err(format!(
                    "invalid researcher {id:?}, use a simple ID, a model and either provider_instance with options or native (codex, claude, agy) with effort"
                ));
            }
        }
        if !(1..=self.decision.panel().len()).contains(&self.decision.quorum()) {
            return Err("quorum must be between one and the number of voters".into());
        }
        if b.max_research_calls == Some(0) {
            return Err("max_research_calls must be positive".into());
        }
        if self.kingdom.cards.is_empty() {
            return Err("give the kingdom cards".into());
        }
        let pairs = |counts: [usize; 3]| {
            counts
                .into_iter()
                .try_fold(1usize, usize::checked_mul)
                .filter(|&n| n > 0 && n <= b.max_games / 2)
                .ok_or("positive pair counts and rounds must fit max_games")
        };
        let explore = pairs([p.play.len(), b.rounds, b.pairs_per_player_per_round])?;
        let validate = pairs([p.validate.len(), b.validation_pairs_per_player, 1])?;
        if explore + validate > b.max_games / 2 || b.max_games > 1_000_000 {
            return Err(
                "max_games must cover exploration plus reserved validation and be at most 1000000"
                    .into(),
            );
        }
        let mut rng = ChaCha8Rng::seed_from_u64(self.seed.unwrap_or_else(rand::random));
        let mut used = BTreeSet::new();
        if let Some(seeds) = &self.verification_seeds {
            super::verify::validate_seeds(seeds)?;
            used.extend(seeds.iter().copied());
        }
        let mut draw = || loop {
            let n = rng.random::<u64>() >> 11;
            if used.insert(n) {
                break n;
            }
        };
        let setup_seed = draw();
        let k = &self.kingdom;
        let mut game = NewGame {
            players: 2,
            kingdom: k.cards.clone(),
            landscapes: k.landscapes.clone(),
            colonies: k.colonies,
            shelters: k.shelters,
            setup: k.setup.clone(),
            seed: Some(setup_seed),
            rated: Some(false),
            watchable: Some(false),
            ..Default::default()
        };
        let mut initial = Game::new_journaled(hub::config(&game).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        let (colonies, shelters) = initial.colonies_and_shelters().unwrap();
        game.colonies = Some(colonies);
        game.shelters = Some(shelters);
        let names =
            |cards: &[dominion_engine::Card]| cards.iter().map(|c| c.name().to_owned()).collect();
        game.kingdom = names(&initial.config().kingdom);
        game.landscapes = names(&initial.config().landscapes);
        game.setup = initial
            .config()
            .setup_choices
            .iter()
            .map(|(c, v)| (c.name().to_owned(), names(v)))
            .collect();
        for step in initial
            .take_journal()
            .into_iter()
            .take_while(|s| matches!(s, Step::Chance { .. }))
        {
            if let Step::Chance {
                site: Site::Choice(by),
                cards,
            } = step
            {
                game.setup.insert(by.name().into(), names(&cards));
            }
        }
        Game::new(hub::config(&game).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let brief = kingdom::render(&kingdom::Kingdom {
            cards: game.kingdom.clone(),
            landscapes: game.landscapes.clone(),
            colonies: game.colonies,
            shelters: game.shelters,
            setup_notes: game
                .setup
                .iter()
                .map(|(c, v)| format!("{c} selects {}", v.join(", ")))
                .collect::<Vec<_>>()
                .join("\n"),
            extra_cards: game.setup.values().flatten().cloned().collect(),
            ..Default::default()
        });
        Ok(Plan {
            setup_seed,
            deliberation_seed: draw(),
            exploration: (0..explore).map(|_| draw()).collect(),
            validation: (0..validate).map(|_| draw()).collect(),
            replacements: (0..b.max_games - 2 * (explore + validate))
                .map(|_| draw())
                .collect(),
            spec: self,
            game,
            brief,
        })
    }
}

impl Plan {
    pub fn schedule(&self) -> String {
        let p = &self.spec.participants;
        let rounds = self.spec.budget.rounds;
        let mut s = format!(
            "{rounds} round{}, {} exploration games, {} validation games, replacement_headroom = {}\n",
            if rounds == 1 { "" } else { "s" },
            2 * self.exploration.len(),
            2 * self.validation.len(),
            self.replacements.len()
        );
        if let Some(seeds) = &self.spec.verification_seeds {
            s.push_str(&format!("Solo replay seeds {seeds:?} before selection\n"));
        }
        if let Some(source) = &self.spec.reuse_proposals {
            s.push_str(&format!("Reusing initial proposals from {source}\n"));
        }
        if let Some(cap) = self.spec.budget.max_research_calls {
            s.push_str(&format!(
                "Hard cap of {cap} research calls including repairs\n"
            ));
        }
        for id in self.spec.researchers.keys() {
            let votes = usize::from(self.spec.decision.panel().contains(id));
            let calls = rounds
                * (usize::from(p.propose.contains(id))
                    + usize::from(p.critique.contains(id))
                    + votes)
                + (rounds + 1) * usize::from(p.critique.contains(id))
                + votes
                - usize::from(self.spec.reuse_proposals.is_some() && p.propose.contains(id));
            s.push_str(&format!("{id} up to {calls} regular research turns\n"));
        }
        s.push_str(&format!(
            "Players {:?}, validation {:?}\n",
            p.play, p.validate
        ));
        s
    }
}
