//! Table matches: a set number of games between the two players of a lobby table, with a
//! score the server keeps. The table starts each game itself. A coached
//! [`series`](crate::series) is something else.

use crate::lobby::UserRef;
use serde::{Deserialize, Serialize};

pub const MIN_GAMES: u32 = 2;
pub const MAX_GAMES: u32 = 100;

/// `TableSpec::match_settings`: the table plays a match rather than one game at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct MatchSettings {
    pub games: u32,
    /// Each kingdom is played twice, with the other player first the second time. `games`
    /// is even.
    pub mirrored: bool,
    /// The match ends once whoever is behind can't catch up.
    pub stop_when_decided: bool,
}

impl Default for MatchSettings {
    fn default() -> MatchSettings {
        MatchSettings {
            games: 6,
            mirrored: true,
            stop_when_decided: false,
        }
    }
}

impl MatchSettings {
    pub fn check(&self) -> Result<(), String> {
        if !(MIN_GAMES..=MAX_GAMES).contains(&self.games) {
            return Err(format!("a match is {MIN_GAMES} to {MAX_GAMES} games"));
        }
        if self.mirrored && !self.games.is_multiple_of(2) {
            return Err("a match that plays each kingdom twice has an even number of games".into());
        }
        Ok(())
    }

    /// These settings with the number of games they allow nearest `games`, rounding up.
    pub fn with_games(self, games: u32) -> MatchSettings {
        let games = games.clamp(MIN_GAMES, MAX_GAMES);
        MatchSettings {
            games: match self.mirrored {
                true => games.next_multiple_of(2),
                false => games,
            },
            ..self
        }
    }
}

/// Which game of which match a game is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct MatchGame {
    /// The match's id.
    pub id: String,
    /// From 1.
    pub number: u32,
    /// How many games the match is.
    pub games: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MatchStage {
    /// A game is running, or the next one starts by itself.
    Playing,
    /// The next game starts once the players are ready.
    Paused,
    Finished,
    /// Ended with no winner.
    Cancelled,
}

impl MatchStage {
    pub fn running(self) -> bool {
        matches!(self, MatchStage::Playing | MatchStage::Paused)
    }
}

/// A match as lists and its table show it. Its two players are numbered 0 and 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchSummary {
    pub id: String,
    pub table: String,
    /// The name of whoever started it.
    pub host: String,
    pub players: Vec<UserRef>,
    pub settings: MatchSettings,
    pub stage: MatchStage,
    /// Per player: a point for a win and half of one for a tie.
    pub score: [f64; 2],
    /// Games the score counts.
    pub counted: u32,
    /// The number of the game that is running, or that comes next; once the match is over,
    /// of its last game.
    pub number: u32,
    /// The game running now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    /// The player that won it; none for a draw or a cancelled match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winner: Option<u8>,
    /// The player that gave it up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conceded: Option<u8>,
    /// When the next game starts, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_at: Option<u64>,
    /// Why it is paused, or what keeps the next game from starting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
    /// Milliseconds since the Unix epoch.
    pub started: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
    /// The server's clock when this was read, which `next_at` is to be compared with.
    #[serde(default)]
    pub now: u64,
}

impl MatchSummary {
    /// Which player `name` is.
    pub fn player(&self, name: &str) -> Option<usize> {
        self.players.iter().position(|p| p.name == name)
    }
}

/// `GET /api/matches/{id}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchView {
    #[serde(flatten)]
    pub summary: MatchSummary,
    /// By number.
    pub games: Vec<MatchGameInfo>,
}

/// One game of a match.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchGameInfo {
    pub number: u32,
    pub game: String,
    /// The player that went first.
    pub first: u8,
    pub kingdom: Vec<String>,
    pub landscapes: Vec<String>,
    /// Milliseconds since the Unix epoch.
    pub started: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<MatchGameResult>,
}

/// How a game of a match went, per player.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchGameResult {
    pub ended: u64,
    pub points: [f64; 2],
    pub vp: [i32; 2],
    pub turns: [u32; 2],
    /// As `PastGame::reason`.
    pub reason: String,
    /// It doesn't count.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub voided: bool,
}

/// `GET /api/matches`, newest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchList {
    pub matches: Vec<MatchSummary>,
}

/// The query of `GET /api/matches`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct MatchQuery {
    /// Only this account's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Only those against this account, with `user`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vs: Option<String>,
    /// Only those under way.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub running: bool,
}
