//! The same request types back the CLI and the local MCP endpoint.
use anyhow::{Context, Result, ensure};
use dominion_engine::{Card, Game, GameConfig, Site, Step};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_CASES: usize = 4096;
pub const MAX_STEPS: usize = 5000;
pub const MAX_TURNS: u32 = 100;
pub const MAX_SOURCE: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Board {
    /// Named Kingdom piles, in the same order on every deal.
    pub cards: Vec<String>,
    #[serde(default)]
    pub landscapes: Vec<String>,
    pub colonies: Option<bool>,
    pub shelters: Option<bool>,
    /// Card name to setup choices, for instance {"Fated":["Guard Dog"]}.
    #[serde(default)]
    pub setup: BTreeMap<String, Vec<String>>,
    /// Fix unspecified setup choices once, independently of deal seeds.
    #[serde(default)]
    pub setup_seed: u64,
}

fn card(s: &str) -> Result<Card> {
    Card::from_name(s).with_context(|| format!("unknown card or landscape {s:?}"))
}

impl Board {
    pub fn resolve(&self) -> Result<GameConfig> {
        ensure!(
            (1..=40).contains(&self.cards.len()),
            "give 1–40 Kingdom piles"
        );
        ensure!(
            self.landscapes.len() <= 40
                && self.setup.len() <= 80
                && self.setup.values().all(|v| v.len() <= 512),
            "too many landscapes or setup choices"
        );
        let cards = |names: &[String]| names.iter().map(|s| card(s)).collect::<Result<Vec<_>>>();
        let mut config = GameConfig::new(2, cards(&self.cards)?, self.setup_seed);
        config.landscapes = cards(&self.landscapes)?;
        config.colonies = self.colonies;
        config.shelters = self.shelters;
        for (by, values) in &self.setup {
            ensure!(
                config
                    .setup_choices
                    .insert(card(by)?, cards(values)?)
                    .is_none(),
                "duplicate setup for {by}"
            );
        }
        let mut game = Game::new_journaled(config)?;
        let mut config = game.config().clone();
        let (colonies, shelters) = game.colonies_and_shelters().context("no resolved setup")?;
        config.landscapes = game.landscapes().to_vec();
        config.colonies = Some(colonies);
        config.shelters = Some(shelters);
        for step in game
            .take_journal()
            .into_iter()
            .take_while(|s| matches!(s, Step::Chance { .. }))
        {
            if let Step::Chance {
                site: Site::Choice(by),
                cards,
            } = step
            {
                config.setup_choices.insert(by, cards);
            }
        }
        Game::new(config.clone())?;
        Ok(config)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Play {
    /// Two Rhai programs, one per role. The deciding seat sees only its view in s.
    /// Unset on a new run means both policies ask. Unset on a child inherits the parent.
    pub policies: Option<[String; 2]>,
    /// One small override per role, e.g. ["if s.turn == 1 { s.play(\"Copper\") }", ""].
    /// () falls through to older rules. Inherited unless policies are replaced.
    pub rules: Option<[String; 2]>,
    /// A Rhai expression checked before each decision. True or a string pauses there.
    /// Only active for the new run. Use false or () to continue.
    pub breakpoint: Option<String>,
    /// Stop before a player exceeds this many turns. Default 20.
    pub turns: Option<u32>,
    /// Absolute answer cap, including the inherited prefix. Default 1500.
    pub steps: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Simulate {
    /// New, immutable run ID. ASCII letters, digits, underscore and hyphen.
    pub name: String,
    pub board: Board,
    /// First deal seed. Default 1.
    pub seed: Option<u64>,
    /// Number of consecutive seeds. Default 1. At most 4096 rows after swapping.
    pub count: Option<usize>,
    /// Repeat every seed with the two policies exchanging seats.
    #[serde(default)]
    pub swap: bool,
    #[serde(default)]
    pub play: Play,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Resume {
    pub name: String,
    /// Completed batch, including any stops or policy errors.
    pub parent: String,
    /// Continue only this named group. Copy all other rows unchanged.
    pub group: Option<String>,
    #[serde(default)]
    pub play: Play,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rewind {
    pub case: usize,
    pub at: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Fork {
    pub name: String,
    pub parent: String,
    /// Zero-based case number in the parent. Omit to branch every open case.
    pub case: Option<usize>,
    /// Only branch this stop label. Check the reported selection count.
    pub group: Option<String>,
    /// Number of answers to replay before forking, including any previous prefixes.
    /// Requires a single case. Default is the recorded stop.
    pub at: Option<usize>,
    /// Rewind the listed answers in different cases. Use audit's positions or
    /// supply one {case, at} per case. Exclusive with case, at and group.
    pub positions: Option<Vec<Rewind>>,
    /// Omit for an exact copy. Otherwise sample this many possible worlds for the
    /// deciding seat, from the same RNG seeds across sibling comparisons.
    pub samples: Option<usize>,
    pub sample_seed: Option<u64>,
    /// Short Rhai script for the first decision only. Must give a legal move.
    pub first: Option<String>,
    #[serde(default)]
    pub play: Play,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Named {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[derive(clap::Args)]
pub struct Inspect {
    pub name: String,
    /// Zero-based case number. Default zero.
    #[arg(long)]
    pub case: Option<usize>,
    /// Rewind to the position after this many answers. Default is the final state.
    #[arg(long)]
    pub at: Option<usize>,
    /// Return a seat's view, 0 or 1. Defaults to the deciding player.
    #[arg(long)]
    pub seat: Option<u8>,
    /// How many recent public log entries to show. Default 20.
    #[arg(long)]
    pub log: Option<usize>,
    /// Include the full agent-view@2 JSON for the chosen seat.
    #[serde(default)]
    #[arg(long)]
    pub full: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Compare {
    pub left: String,
    pub right: String,
    /// Role to compare across runs, following swaps. Default 0.
    pub role: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, clap::Args)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    pub name: String,
    /// Rhai predicate over s before each saved answer, picks (indices) and named (free name).
    #[arg(long)]
    pub when: String,
    /// Only check answers from this policy role, following swaps.
    #[arg(long)]
    pub role: Option<u8>,
    /// Starting case, zero based.
    #[arg(long)]
    pub from: Option<usize>,
    /// Cases to scan, 1–100. Default 20.
    #[arg(long)]
    pub count: Option<usize>,
}

/// The answer index is also the rewind position immediately before that answer.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, clap::Args)]
#[serde(deny_unknown_fields)]
pub struct Timeline {
    pub name: String,
    #[arg(long)]
    pub case: Option<usize>,
    #[arg(long)]
    pub seat: Option<u8>,
    /// Limit to a turn number (both players' turns and reactions).
    #[arg(long)]
    pub turn: Option<u32>,
    /// Case-insensitive substring in a chosen label, source, or prompt.
    #[arg(long)]
    pub find: Option<String>,
    /// Start at this answer index (inclusive).
    #[arg(long)]
    pub from: Option<usize>,
    /// Return at most 100 matching decisions. Default 25.
    #[arg(long)]
    pub count: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Results {
    pub name: String,
    /// Zero-based starting case, default 0.
    pub from: Option<usize>,
    /// 1–100, default 20.
    pub count: Option<usize>,
}
