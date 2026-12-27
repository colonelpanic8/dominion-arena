//! Coached series: two contestants, each a player and usually a coach, who choose the
//! kingdoms they meet on. Every round is two games at once, one on each side's kingdom,
//! where whoever chose it goes second.

use crate::lobby::{AgentSelection, Clock, RatingInfo};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn is_false(b: &bool) -> bool {
    !b
}

/// Before a series' id: what its coaches' transcript is kept under, among the games'.
pub const COACHES_PREFIX: &str = "series:";

/// How long a series is and how much time its coaches have.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SeriesSettings {
    /// Games played before anyone can win: even, at least 2.
    pub min_games: u32,
    /// The lead that wins once `minGames` are played.
    pub win_by: u32,
    /// Games after which a series nobody leads by `winBy` is a draw: even.
    pub max_games: u32,
    /// Seconds a coach has to review the series, choose a kingdom and brief on it.
    pub pick_seconds: u32,
    /// Seconds a coach has to brief on the other side's kingdom.
    pub respond_seconds: u32,
    /// Seconds a coach has after its one warning.
    pub warning_seconds: u32,
    pub clock: Clock,
    /// The sets kingdoms are chosen from; empty: every one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sets: Vec<String>,
    /// Whoever chooses a kingdom may choose the opening both players draw.
    pub choose_opening: bool,
    /// Coaches are woken while games are played, to watch them and plan their next kingdom.
    pub downtime: bool,
}

impl Default for SeriesSettings {
    fn default() -> Self {
        SeriesSettings {
            min_games: 6,
            win_by: 2,
            max_games: 12,
            pick_seconds: 600,
            respond_seconds: 300,
            warning_seconds: 60,
            clock: Clock::new(15 * 60, 15),
            sets: vec![],
            choose_opening: true,
            downtime: true,
        }
    }
}

impl SeriesSettings {
    pub const MAX_GAMES: u32 = 40;
    pub const MAX_SECONDS: u32 = 60 * 60;

    pub fn check(&self) -> Result<(), String> {
        if self.min_games < 2 || !self.min_games.is_multiple_of(2) {
            return Err("minGames is an even number, at least 2".into());
        }
        if self.max_games < self.min_games || !self.max_games.is_multiple_of(2) {
            return Err("maxGames is an even number, at least minGames".into());
        }
        if self.max_games > Self::MAX_GAMES {
            return Err(format!("a series is at most {} games", Self::MAX_GAMES));
        }
        if self.win_by < 1 || self.win_by > self.max_games {
            return Err("winBy is at least 1 and at most maxGames".into());
        }
        let times = [
            ("pickSeconds", self.pick_seconds),
            ("respondSeconds", self.respond_seconds),
            ("warningSeconds", self.warning_seconds),
        ];
        for (name, seconds) in times {
            if !(10..=Self::MAX_SECONDS).contains(&seconds) {
                return Err(format!("{name} is from 10 to {}", Self::MAX_SECONDS));
            }
        }
        self.clock.check()
    }

    /// "win by 2, 6 to 12 games".
    pub fn label(&self) -> String {
        let games = match self.min_games == self.max_games {
            true => format!("{} games", self.min_games),
            false => format!("{} to {} games", self.min_games, self.max_games),
        };
        format!("win by {}, {games}", self.win_by)
    }
}

/// `POST /api/series`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewSeries {
    /// The two sides.
    pub contestants: Vec<NewContestant>,
    #[serde(default)]
    pub settings: SeriesSettings,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewContestant {
    /// The server's agent that plays.
    pub player: AgentSelection,
    /// The server's agent that coaches it; without one, the player's agent does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coach: Option<String>,
    /// Nobody coaches it: its kingdoms are dealt at random and it plays without a brief.
    #[serde(default, skip_serializing_if = "is_false")]
    pub uncoached: bool,
}

/// What is rated: a player with its coach, or with none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Contestant {
    pub player: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coach: Option<String>,
    /// From series alone; absent before its first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<RatingInfo>,
}

impl Contestant {
    /// "Opus, coached by Sol", "Opus, self-coached" or "Opus, no coach".
    pub fn label(&self) -> String {
        format!("{}, {}", self.player, self.coaching())
    }

    /// How it is coached: "coached by Sol", "self-coached" or "no coach".
    pub fn coaching(&self) -> String {
        match &self.coach {
            None => "no coach".into(),
            Some(coach) if *coach == self.player => "self-coached".into(),
            Some(coach) => format!("coached by {coach}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeriesStage {
    /// The coaches choose their kingdoms.
    Pick,
    /// Each coach briefs its player on the other's kingdom.
    Respond,
    Play,
    Finished,
    Cancelled,
}

impl SeriesStage {
    pub fn running(self) -> bool {
        !matches!(self, SeriesStage::Finished | SeriesStage::Cancelled)
    }
}

/// The series game a game is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesGame {
    /// The series' id.
    pub id: String,
    /// From 1.
    pub round: u32,
    /// The side that chose the kingdom, 0 or 1.
    pub picker: u8,
}

/// A series in a list of them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesSummary {
    pub id: String,
    /// Present when this meeting belongs to a round robin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_robin: Option<crate::round_robin::MeetingRef>,
    /// The two sides.
    pub contestants: Vec<Contestant>,
    pub settings: SeriesSettings,
    pub stage: SeriesStage,
    /// From 1.
    pub round: u32,
    /// Games counted so far.
    pub played: u32,
    /// Each side's points: 1 for a win and half for a tie.
    pub score: Vec<f64>,
    /// Once finished, the side that won; absent for a draw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winner: Option<u8>,
    /// The account that created it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Milliseconds since the Unix epoch.
    pub created: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
    /// When it was taken out of the ratings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voided: Option<u64>,
    /// Each side's rating before and after it, once it is rated.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rated: Vec<(f64, f64)>,
}

/// `GET /api/series`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesList {
    /// Newest first.
    pub series: Vec<SeriesSummary>,
}

/// `GET /api/series/{id}`: everything said so far, which neither side is shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesView {
    #[serde(flatten)]
    pub summary: SeriesSummary,
    /// What the coaches still have to do in this stage, per side.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coaching: Vec<Coaching>,
    /// The sides whose coaches are at work while the games are played.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub studying: Vec<u8>,
    /// Why it isn't moving on, if something holds it up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
    pub rounds: Vec<SeriesRound>,
    /// What the coaches used, a coach's seat being its side.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<crate::transcript::SeatUsage>,
    /// The server's time, in milliseconds since the Unix epoch.
    pub now: u64,
    /// Whoever asked may cancel or void it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub manage: bool,
}

/// A coach's part of a stage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coaching {
    /// It has turned in its work, or there is no coach to.
    pub done: bool,
    /// It had its warning.
    #[serde(default, skip_serializing_if = "is_false")]
    pub warned: bool,
    /// When its time runs out, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesRound {
    /// The two sides' kingdoms, once both are in.
    pub boards: Vec<SeriesBoard>,
    /// Each side's notebook as the round's coaching left it, once the round is over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notebooks: Vec<String>,
}

/// One side's kingdom in a round, and the game on it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesBoard {
    /// The side that chose it, which goes second.
    pub picker: u8,
    /// It was dealt at random: the side has no coach, or its coach ran out of time.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dealt: bool,
    pub kingdom: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub landscapes: Vec<String>,
    /// What it is set up with besides those (`PastGame::others`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<String>,
    /// What cards such as Young Witch were set up with, by their names.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub setup: BTreeMap<String, Vec<String>>,
    /// The starting deck both players draw, in order, if it was chosen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opening: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<SeriesResult>,
    /// Per side: why its coach chose or answered as it did, once the round is over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<Option<String>>,
    /// Per side: what its coach told its player, once the game is over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub briefs: Vec<Option<String>>,
    /// Per side: what its player said afterwards, once the game is over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub debriefs: Vec<Option<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesResult {
    pub id: String,
    /// Still being played.
    pub running: bool,
    /// Per side, once over: 1, 0.5 or 0.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<f64>,
    /// Per side, once over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vp: Vec<i32>,
    /// Per side, once over: turns taken.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<u32>,
    /// How it ended: `provinces-gone`, `resigned`, `timeout`, ...
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// `GET /api/series/leaderboard`: best first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesLeaderboard {
    pub contestants: Vec<Contestant>,
}

/// What a coach turns in as its kingdom, or keeps as a draft of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Pick {
    /// Exactly 10 Kingdom piles.
    pub kingdom: Vec<String>,
    /// Up to 2 Events, Landmarks, Projects, Ways and Traits, and an Ally or a Prophecy if
    /// the kingdom needs one.
    pub landscapes: Vec<String>,
    /// Play with Platinum and Colony; left out, the kingdom decides at random.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colonies: Option<bool>,
    /// Play with Shelters; left out, the kingdom decides at random.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shelters: Option<bool>,
    /// The cards a card is set up with, by its name, such as Young Witch's Bane.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub setup: BTreeMap<String, Vec<String>>,
    /// The whole starting deck in the order both players draw it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opening: Option<Vec<String>>,
    /// What your player is told before the game on this kingdom.
    pub brief: String,
    /// Why you chose it, in a sentence or two, for people following the series.
    pub reason: String,
}

/// What a coach turns in on the other side's kingdom, or keeps as a draft of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Response {
    /// What your player is told before the game on this kingdom.
    pub brief: String,
    /// Your thinking, in a sentence or two, for people following the series.
    pub reason: String,
}
