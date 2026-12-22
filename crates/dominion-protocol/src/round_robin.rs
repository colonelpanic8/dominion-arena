//! A round robin of coached series. Contestant indices are stable throughout the
//! schedule, even when the standings change. Event rounds are numbered from one.

use crate::lobby::Clock;
use crate::series::{Contestant, NewContestant, SeriesSettings, SeriesStage};
use serde::{Deserialize, Serialize};

pub const MIN_CONTESTANTS: usize = 3;
pub const MAX_CONTESTANTS: usize = 16;

/// Every pairing plays the same even number of games so game points are comparable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RoundRobinSettings {
    pub games_per_meeting: u32,
    /// Extra time for the first pick of each meeting with earlier rounds to scout.
    pub scout_seconds: u32,
    pub pick_seconds: u32,
    pub respond_seconds: u32,
    pub warning_seconds: u32,
    pub clock: Clock,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sets: Vec<String>,
    pub choose_opening: bool,
    /// Coaches are woken while games are played and through byes, to watch and to plan.
    pub downtime: bool,
}

impl Default for RoundRobinSettings {
    fn default() -> Self {
        let s = SeriesSettings::default();
        Self {
            games_per_meeting: 2,
            scout_seconds: 300,
            pick_seconds: s.pick_seconds,
            respond_seconds: s.respond_seconds,
            warning_seconds: s.warning_seconds,
            clock: s.clock,
            sets: s.sets,
            choose_opening: s.choose_opening,
            downtime: s.downtime,
        }
    }
}

impl RoundRobinSettings {
    pub fn series(&self) -> SeriesSettings {
        SeriesSettings {
            min_games: self.games_per_meeting,
            max_games: self.games_per_meeting,
            win_by: 1,
            pick_seconds: self.pick_seconds,
            respond_seconds: self.respond_seconds,
            warning_seconds: self.warning_seconds,
            clock: self.clock,
            sets: self.sets.clone(),
            choose_opening: self.choose_opening,
            downtime: self.downtime,
        }
    }

    pub fn check(&self) -> Result<(), String> {
        if !(2..=SeriesSettings::MAX_GAMES).contains(&self.games_per_meeting)
            || !self.games_per_meeting.is_multiple_of(2)
        {
            return Err(format!(
                "Use an even number of games per meeting, from 2 to {}.",
                SeriesSettings::MAX_GAMES
            ));
        }
        self.series().check()?;
        if self.scout_seconds > SeriesSettings::MAX_SECONDS - self.pick_seconds {
            return Err("Picking and scouting together can take at most one hour.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewRoundRobin {
    pub contestants: Vec<NewContestant>,
    #[serde(default)]
    pub settings: RoundRobinSettings,
}

/// Where a series sits in the event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingRef {
    pub id: String,
    pub round: usize,
    pub rounds: usize,
    pub contestants: [usize; 2],
    /// Extra time on this meeting's first pick. Zero in the opening event round.
    pub scout_seconds: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoundRobinStage {
    Running,
    Finished,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundRobinSummary {
    pub id: String,
    pub contestants: Vec<Contestant>,
    pub settings: RoundRobinSettings,
    pub stage: RoundRobinStage,
    pub round: usize,
    pub total_rounds: usize,
    pub completed: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub created: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundRobinList {
    pub round_robins: Vec<RoundRobinSummary>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundRobinView {
    #[serde(flatten)]
    pub summary: RoundRobinSummary,
    pub standings: Vec<RoundRobinStanding>,
    /// The entire schedule, including future rounds.
    pub rounds: Vec<RoundRobinRound>,
    /// The contestants whose coaches are at work between their own picks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub studying: Vec<usize>,
    pub manage: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundRobinStanding {
    pub contestant: usize,
    pub rank: usize,
    pub meetings: usize,
    pub played: u32,
    pub points: f64,
    /// Game points against all other contestants tied on points.
    pub head_to_head: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundRobinRound {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bye: Option<usize>,
    pub pairings: Vec<Pairing>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    pub contestants: [usize; 2],
    /// Absent until all meetings in the preceding round have finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<Meeting>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Meeting {
    pub id: String,
    pub stage: SeriesStage,
    pub score: [f64; 2],
    /// The games that counted, in series round and picker order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub games: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
}
