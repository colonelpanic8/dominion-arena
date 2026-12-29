//! A series as it is kept: who plays, what each round's coaches turned in and how its
//! games went. Everything here is decided from the series alone and the time given.

use dominion_engine::GameConfig;
use dominion_protocol::lobby::LaunchOptions;
use dominion_protocol::round_robin::MeetingRef;
use dominion_protocol::series::{Pick, Response, SeriesSettings, SeriesStage};
use serde::{Deserialize, Serialize};

pub(super) type Side = usize;

pub(super) fn other(side: Side) -> Side {
    1 - side
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Account {
    /// The account's id.
    pub user: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Contender {
    /// Its row in `series_contestants`.
    pub contestant: i64,
    pub player: Account,
    #[serde(default)]
    pub options: LaunchOptions,
    pub coach: Option<Account>,
    /// Its seat's name in every game.
    pub seat_name: String,
    #[serde(default)]
    pub notebook: String,
    /// The kingdom its coach has ready for its next pick, whose draft it becomes.
    #[serde(default)]
    pub plan: Option<Plan>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Plan {
    /// Becomes the slot's, so that it is set up as the coach was shown.
    pub seed: u64,
    pub pick: Pick,
}

/// A coach's part of the stage under way.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Turn {
    /// What the coach's session shows to use its tools.
    pub token: String,
    /// When its time runs out (milliseconds since the Unix epoch).
    pub ends_at: u64,
    pub warned: bool,
    pub done: bool,
}

/// A kingdom as it will be played.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Board {
    pub config: GameConfig,
    /// Dealt at random.
    #[serde(default)]
    pub dealt: bool,
    /// What its picker's coach tells its own player.
    #[serde(default)]
    pub brief: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Outcome {
    /// Per side, in half points.
    pub points: [u32; 2],
    pub vp: [i32; 2],
    pub turns: [u32; 2],
    pub reason: String,
}

/// One side's kingdom in a round: what was turned in on it, and its game.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Slot {
    /// What the kingdom's setup is decided with, so that a draft and what is turned in
    /// after it are set up alike.
    pub seed: u64,
    #[serde(default)]
    pub draft: Option<Pick>,
    #[serde(default)]
    pub board: Option<Board>,
    #[serde(default)]
    pub response_draft: Option<Response>,
    /// The other side's.
    #[serde(default)]
    pub response: Option<Response>,
    /// Its games: every one but the last came to nothing and was played again.
    #[serde(default)]
    pub games: Vec<String>,
    /// The last of them stands: it is being played, or was played out.
    #[serde(default)]
    pub playing: bool,
    #[serde(default)]
    pub outcome: Option<Outcome>,
    /// The game is over and its debriefs are in, or were waited for long enough.
    #[serde(default)]
    pub settled: bool,
    /// Per side.
    #[serde(default)]
    pub debriefs: [Option<String>; 2],
}

impl Slot {
    /// What `side`'s player is told on the kingdom `picker` chose.
    pub fn brief(&self, picker: Side, side: Side) -> Option<&str> {
        let brief = match picker == side {
            true => self.board.as_ref()?.brief.as_deref(),
            false => self.response.as_ref().map(|r| r.brief.as_str()),
        };
        brief.filter(|b| !b.is_empty())
    }

    pub fn reason(&self, picker: Side, side: Side) -> Option<&str> {
        let reason = match picker == side {
            true => self.board.as_ref()?.reason.as_deref(),
            false => self.response.as_ref().map(|r| r.reason.as_str()),
        };
        reason.filter(|r| !r.is_empty())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Round {
    /// When it began (milliseconds since the Unix epoch).
    #[serde(default)]
    pub began: u64,
    /// By the side that chose the kingdom.
    pub slots: [Slot; 2],
    /// Each side's notebook when its coaches were done.
    #[serde(default)]
    pub notebooks: Option<[String; 2]>,
    /// When its games began (milliseconds since the Unix epoch); 0 before that.
    #[serde(default)]
    pub played: u64,
}

impl Round {
    pub fn over(&self) -> bool {
        self.slots.iter().all(|s| s.settled)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Series {
    /// `s<number>`.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_robin: Option<MeetingRef>,
    /// The account that created it.
    pub host: String,
    pub created: u64,
    /// When it was last saved.
    pub saved: u64,
    pub settings: SeriesSettings,
    pub sides: [Contender; 2],
    pub stage: SeriesStage,
    pub turns: [Turn; 2],
    pub rounds: Vec<Round>,
    #[serde(default)]
    pub ended: Option<u64>,
    #[serde(default)]
    pub winner: Option<u8>,
    /// Which version of the coaches' instructions it was played with.
    pub coach_rules: u32,
}

impl Series {
    /// The round under way, or the last one.
    pub fn round(&self) -> &Round {
        self.rounds.last().expect("a series has a round")
    }

    pub fn round_mut(&mut self) -> &mut Round {
        self.rounds.last_mut().expect("a series has a round")
    }

    /// Starts the next round: its coaches choose their kingdoms.
    pub fn begin_round(&mut self, seeds: [u64; 2], tokens: [String; 2], now: u64) {
        let mut slots = seeds.map(|seed| Slot {
            seed,
            ..Slot::default()
        });
        for (slot, side) in slots.iter_mut().zip(&mut self.sides) {
            if let Some(plan) = side.plan.take() {
                slot.seed = plan.seed;
                slot.draft = Some(plan.pick);
            }
        }
        self.rounds.push(Round {
            began: now,
            slots,
            notebooks: None,
            played: 0,
        });
        self.stage = SeriesStage::Pick;
        self.begin_turns(self.pick_seconds(), tokens, now);
    }

    pub fn pick_seconds(&self) -> u32 {
        let extra = self
            .round_robin
            .as_ref()
            .filter(|_| self.rounds.len() == 1)
            .map_or(0, |meeting| meeting.scout_seconds);
        self.settings.pick_seconds + extra
    }

    /// Both kingdoms are in: each coach sees the other's.
    pub fn begin_responses(&mut self, tokens: [String; 2], now: u64) {
        self.stage = SeriesStage::Respond;
        self.begin_turns(self.settings.respond_seconds, tokens, now);
    }

    fn begin_turns(&mut self, seconds: u32, tokens: [String; 2], now: u64) {
        self.turns = tokens.map(|token| Turn {
            token,
            ends_at: now + u64::from(seconds) * 1000,
            warned: false,
            done: false,
        });
        for (turn, side) in self.turns.iter_mut().zip(&self.sides) {
            turn.done = side.coach.is_none();
        }
    }

    pub fn coaching(&self) -> bool {
        matches!(self.stage, SeriesStage::Pick | SeriesStage::Respond)
    }

    /// Another round may follow the one under way.
    pub fn may_go_on(&self) -> bool {
        (self.rounds.len() as u32) * 2 < self.settings.max_games
    }

    /// How many of the round's games are over, their debriefs in.
    pub fn settled(&self) -> usize {
        self.round().slots.iter().filter(|s| s.settled).count()
    }

    /// Gives a coach out of time its one warning. Whether it had it already, so that what
    /// it has must do.
    pub fn out_of_time(&mut self, side: Side, now: u64) -> bool {
        let warning = u64::from(self.settings.warning_seconds) * 1000;
        let turn = &mut self.turns[side];
        if turn.done || now < turn.ends_at {
            return false;
        }
        if turn.warned {
            return true;
        }
        turn.warned = true;
        turn.ends_at = now + warning;
        false
    }

    pub fn cancel(&mut self, now: u64) {
        self.stage = SeriesStage::Cancelled;
        self.ended = Some(now);
        self.saved = now;
    }

    pub fn active_games(&self) -> impl Iterator<Item = String> {
        self.round()
            .slots
            .iter()
            .filter(|s| s.playing && !s.settled)
            .filter_map(|s| s.games.last().cloned())
    }

    /// Until the round under way is over, nothing its coaches said is shown from here on: they
    /// began to plan it while the round before was played.
    pub fn hidden_from(&self) -> u64 {
        let before = self.rounds.iter().rev().nth(1).map_or(0, |r| r.played);
        match before {
            0 => self.round().began,
            played => played,
        }
    }

    /// The rounds that count.
    fn counted(&self) -> impl Iterator<Item = &Outcome> {
        (self.rounds.iter())
            .filter(|r| r.over())
            .flat_map(|r| r.slots.iter().filter_map(|s| s.outcome.as_ref()))
    }

    pub fn played(&self) -> u32 {
        self.counted().count() as u32
    }

    /// Each side's half points.
    pub fn half_points(&self) -> [u32; 2] {
        self.counted()
            .fold([0, 0], |[a, b], o| [a + o.points[0], b + o.points[1]])
    }

    /// Whether the series is over, once a round is: the side that won, or a draw.
    pub fn verdict(&self) -> Option<Option<u8>> {
        verdict(&self.settings, self.half_points(), self.played())
    }
}

fn verdict(settings: &SeriesSettings, points: [u32; 2], played: u32) -> Option<Option<u8>> {
    if played < settings.min_games {
        return None;
    }
    let [a, b] = points;
    if a.abs_diff(b) >= 2 * settings.win_by {
        return Some(Some(u8::from(b > a)));
    }
    (played >= settings.max_games).then_some(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lead_wins_only_after_the_minimum_and_the_cap_is_a_draw() {
        let s = SeriesSettings::default();
        // Half points: a 4-0 lead isn't over, and 4-2 is.
        assert_eq!(verdict(&s, [8, 0], 4), None);
        assert_eq!(verdict(&s, [8, 4], 6), Some(Some(0)));
        assert_eq!(verdict(&s, [4, 8], 6), Some(Some(1)));
        // 3.5-2.5 is a lead of one.
        assert_eq!(verdict(&s, [7, 5], 6), None);
        assert_eq!(verdict(&s, [10, 6], 8), Some(Some(0)));
        assert_eq!(verdict(&s, [6, 6], 6), None);
        assert_eq!(verdict(&s, [13, 11], 12), Some(None));
        assert_eq!(verdict(&s, [14, 10], 12), Some(Some(0)));
    }
}
