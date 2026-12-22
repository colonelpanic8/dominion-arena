//! Advanced Dominion statistics: global meta, card analytics, board-conditional buy and
//! win rates, and player/agent playstyle comparisons.

use crate::lobby::{PastPlayer, SeatAgent, UserRef, Venue};
use serde::{Deserialize, Serialize};

fn is_false(b: &bool) -> bool {
    !b
}

/// Filters for `/api/stats`, `/api/users/{name}/stats`, and `/api/dominion.games/{name}/stats`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<Venue>,
    /// Rated games only (never voided).
    #[serde(default, skip_serializing_if = "is_false")]
    pub rated: bool,
    /// Coached series' games too, whose kingdoms and openings were chosen.
    #[serde(default, skip_serializing_if = "is_false")]
    pub series: bool,
    /// Restrict to games with this exact number of players (e.g. 2, 3, 4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub players: Option<u8>,
    /// Board tags (`trashing`, `plus-buy`, `village`, `curser`, `alt-vp`,
    /// `alt-vp-bounded`, `alt-vp-unbounded`, `colonies`, `shelters`, `landscapes`) every
    /// game's board must have, or lack: `tags=trashing,!curser`.
    #[serde(
        default,
        alias = "boardTag",
        with = "terms",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub tags: Vec<BoardTerm>,
    /// Cards or landscapes every game's board must have, or lack (case-insensitive exact
    /// names): `cards=Chapel,!Witch`.
    #[serde(
        default,
        alias = "withCard",
        with = "terms",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub cards: Vec<BoardTerm>,
    /// For a player's stats: only games against this opponent, a `Matchup::key`. The
    /// stats then carry `PlayerStats::versus`, and the field is that opponent alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vs: Option<String>,
    /// With `vs`: only games where that opponent was played by this model, a
    /// `Matchup::model`, or empty for those where it was played by none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vs_model: Option<String>,
}

/// A board must contain `name` or, for `!name`, omit it. All terms must match.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BoardTerm {
    pub name: String,
    pub exclude: bool,
}

impl BoardTerm {
    pub fn has(name: impl Into<String>) -> Self {
        BoardTerm {
            name: name.into(),
            exclude: false,
        }
    }

    pub fn lacks(name: impl Into<String>) -> Self {
        BoardTerm {
            name: name.into(),
            exclude: true,
        }
    }

    /// Does the presence or absence of this card or tag satisfy the term?
    pub fn admits(&self, has: bool) -> bool {
        has != self.exclude
    }

    pub fn same(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
    }
}

impl std::fmt::Display for BoardTerm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.exclude {
            f.write_str("!")?;
        }
        f.write_str(&self.name)
    }
}

/// Terms as one query parameter: `a,!b`.
pub mod terms {
    use super::BoardTerm;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn to_param(terms: &[BoardTerm]) -> String {
        terms
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn from_param(param: &str) -> Vec<BoardTerm> {
        param
            .split(',')
            .filter_map(|t| {
                let t = t.trim();
                let (exclude, name) = match t.strip_prefix('!') {
                    Some(rest) => (true, rest.trim()),
                    None => (false, t),
                };
                (!name.is_empty()).then(|| BoardTerm {
                    name: name.to_string(),
                    exclude,
                })
            })
            .collect()
    }

    pub fn serialize<S: Serializer>(terms: &[BoardTerm], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&to_param(terms))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<BoardTerm>, D::Error> {
        Ok(from_param(&String::deserialize(d)?))
    }
}

/// Outcome, pacing, and turn-order stats derivable from finished game records (both Arena
/// and dominion.games).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameShapeStats {
    /// Total non-voided games matching the filter.
    pub games: u32,
    /// Games that finished normally (not resigned/abandoned/timeout): used for turn length
    /// and VP differential averages so early resignations do not skew them.
    pub decided_games: u32,
    /// For player stats: wins, losses, ties. Zero in global overview.
    #[serde(default)]
    pub wins: u32,
    #[serde(default)]
    pub losses: u32,
    #[serde(default)]
    pub ties: u32,
    /// End-condition counts.
    pub three_pile_games: u32,
    #[serde(default)]
    pub three_pile_wins: u32,
    #[serde(default)]
    pub three_pile_losses: u32,
    pub province_endings: u32,
    pub colony_endings: u32,
    pub resign_endings: u32,
    pub timeout_endings: u32,
    pub other_endings: u32,
    /// Turn-count averages across `decided_games` (for global: mean of seat turns; for a
    /// player: that player's turns).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_turns: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_win_turns: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_loss_turns: Option<f64>,
    /// VP averages across `decided_games`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_vp: Option<f64>,
    /// For a player: average `my_vp - best_opponent_vp`. For global: average winning margin
    /// `winner_vp - runner_up_vp`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_vp_diff: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_win_margin: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_loss_margin: Option<f64>,
    /// Decided games where `|vp_diff| <= 6` (within one Province).
    pub close_games: u32,
    #[serde(default)]
    pub close_wins: u32,
    /// First-player advantage in 2-player games (decided or resigned, non-tied wins).
    /// Global: seat 0 wins vs seat 1 wins across all 2p games.
    /// Player: games & wins when seated 1st vs seated 2nd.
    pub first_seat_games: u32,
    pub first_seat_wins: u32,
    pub second_seat_games: u32,
    pub second_seat_wins: u32,
    /// Resignation split (player stats only).
    #[serde(default)]
    pub resigned_by_self: u32,
    #[serde(default)]
    pub resigned_by_opponent: u32,
}

/// Share of purchases belonging to a card type or category.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeShare {
    /// E.g. `"Action"`, `"Treasure"`, `"Victory"`, `"Attack"`, `"Duration"`, `"Reaction"`,
    /// `"Night"`, `"Landscape"`.
    pub label: String,
    /// Total purchases matching this type across detailed games/seats.
    pub count: u64,
    /// Average purchases of this type per seat-game.
    pub per_game: f64,
    /// Fraction of all purchased cards/landscapes that carry this type (0.0..=1.0). Note
    /// that multi-type cards (e.g. Action-Attack) contribute to each of their types.
    pub share: f64,
}

/// One own turn or one sixth of game progress. Empty intervals are omitted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnActionPoint {
    /// One-based turn or interval.
    pub index: u32,
    pub n: u32,
    pub q1: f64,
    pub median: f64,
    pub q3: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActionPattern {
    Low,
    Modest,
    Taper,
    LateSurge,
    RepeatedHighs,
    BriefBurst,
    LowActionMirror,
    Asymmetric,
    ParallelBuildup,
    StaggeredBuildup,
    OnlyHigh,
    OnlyLow,
    Earlier,
    Later,
}

impl ActionPattern {
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Modest => "Modest",
            Self::Taper => "Taper",
            Self::LateSurge => "Late surge",
            Self::RepeatedHighs => "Repeated highs",
            Self::BriefBurst => "Brief burst",
            Self::LowActionMirror => "Low-action mirror",
            Self::Asymmetric => "Asymmetric",
            Self::ParallelBuildup => "Parallel buildup",
            Self::StaggeredBuildup => "Staggered buildup",
            Self::OnlyHigh => "High-Action seat",
            Self::OnlyLow => "Low-Action seat",
            Self::Earlier => "Earlier to 6",
            Self::Later => "Later to 6",
        }
    }
}

/// An observed seat, with one step per own turn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionExample {
    pub player: String,
    pub actions: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_province_turn: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionStat {
    pub pattern: ActionPattern,
    pub games: u32,
    /// Fractional credit for tied wins. Omitted for whole-table outcomes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub win_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<ActionExample>,
    /// Seat perspectives within an asymmetric or staggered matchup.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<ActionStat>,
}

/// Timing of the first Province or Colony gain relative to the first six-Action turn.
/// Seats without either Victory card are outside this sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GreeningTiming {
    pub before: u32,
    pub same_turn: u32,
    pub after: u32,
    pub never_reached_six: u32,
}

impl GreeningTiming {
    pub fn total(self) -> u32 {
        self.before + self.same_turn + self.after + self.never_reached_six
    }
}

/// Per-turn counts share the raw curve's sample cutoff and start at turn one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStats {
    /// Mutually exclusive Action counts: 0–2, 3–5, 6–9, 10–14 and 15+.
    pub turns: Vec<[u32; 5]>,
    /// 90th percentile of each seat's best turn.
    pub peak_p90: f64,
    /// Seats with at least three 6+ turns, including surges and tapers.
    pub sustained: u32,
}

/// Playstyle & deck-construction metrics computed from recorded game logs (`game_stats`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaystyleStats {
    #[serde(default)]
    pub engine: EngineStats,
    #[serde(default)]
    pub economy: Economy,
    /// Number of games (or player-seats, globally) with detailed activity data.
    pub detailed_games: u32,
    /// Total seat-games aggregated (equals `detailed_games` for a player; sum of seats
    /// across detailed games globally).
    pub seat_games: u32,
    /// Average Kingdom cards purchased per seat-game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kingdom_bought_per_game: Option<f64>,
    /// Average distinct Kingdom piles purchased per seat-game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distinct_kingdom_piles_per_game: Option<f64>,
    /// Average total cards + landscapes purchased per seat-game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bought_per_game: Option<f64>,
    /// Average total cards gained (bought + non-buy gains) per seat-game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_gained_per_game: Option<f64>,
    /// Share of purchases that are Kingdom cards (vs. Basic Supply / Landscapes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kingdom_buy_share: Option<f64>,
    /// Average Silver + Gold purchased per seat-game (Big Money indicator).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silver_gold_per_game: Option<f64>,
    /// Average Basic Treasures (Copper, Silver, Gold, Platinum) purchased per seat-game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_treasures_per_game: Option<f64>,
    /// Average Action cards purchased per seat-game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions_bought_per_game: Option<f64>,
    /// Ratio of Action cards purchased to Silver+Gold purchased (`actions / silver_gold`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_to_money_ratio: Option<f64>,
    /// Average own cards trashed per seat-game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_per_game: Option<f64>,
    /// Average starting junk (Copper, Estate, Curse, Ruins, Shelters) trashed per seat-game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub junk_trashed_per_game: Option<f64>,
    /// Average final deck size at game end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_deck_size: Option<f64>,
    /// Average shuffles per seat-game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shuffles_per_game: Option<f64>,
    /// Mean Action plays across observed own turns, including replays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions_played_per_turn: Option<f64>,
    /// Median Action cards played on an individual turn across all recorded turns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_actions_played_per_turn: Option<f64>,
    /// Average peak Actions played in a single turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_peak_actions_turn: Option<f64>,
    /// Median peak Actions played in a single turn across detailed seat-games.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_peak_actions_turn: Option<f64>,
    /// Maximum peak Actions played in a single turn across detailed seat-games.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_peak_actions_turn: Option<u32>,
    /// Average turns with >= 2 buys per seat-game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_buy_turns_per_game: Option<f64>,
    /// Fraction of detailed seat-games with at least one megaturn (>= 18 VP gained in one turn).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub megaturn_rate: Option<f64>,
    /// Average turn of first Province or Colony gained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_first_province_turn: Option<f64>,
    /// Average turn of first Duchy gained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_first_duchy_turn: Option<f64>,
    /// Fraction of detailed seat-games (on boards with buyable landscapes) where at least
    /// one landscape was bought, or a Way was used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landscape_use_rate: Option<f64>,
    /// Purchase breakdown by card type.
    #[serde(default)]
    pub type_shares: Vec<TypeShare>,
    /// Scoring from alternative VP, by the kind of alt VP the board offers.
    #[serde(default)]
    pub alt_vp: AltVpStats,
    #[serde(default)]
    pub greening_timing: GreeningTiming,
    /// Per-seat interval means summarized across seats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_progress: Vec<TurnActionPoint>,
    /// Unpadded own turns with at least 10 seats and 20% of the starting sample.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_turns: Vec<TurnActionPoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_trajectories: Vec<ActionStat>,
    /// Two-player games with observations for both seats, counted once per game.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_matchups: Vec<ActionStat>,
}

impl PlaystyleStats {
    pub fn high_action_rate(&self) -> Option<f64> {
        let mut total = 0;
        let mut high = 0;
        for row in &self.action_trajectories {
            total += row.games;
            if !matches!(row.pattern, ActionPattern::Low | ActionPattern::Modest) {
                high += row.games;
            }
        }
        (total > 0).then(|| f64::from(high) / f64::from(total))
    }
}

/// Alternative VP is any VP besides Estates, Duchies, Provinces, Colonies and Curses:
/// VP tokens, other scoring cards and scoring landscapes. Penalties (Wall, Wolf Den,
/// Bandit Fort, Miserable) are not counted.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AltVpStats {
    /// Boards whose alt VP sources all have a fixed ceiling: Victory piles and Landmark
    /// pools (Gardens, Island, Basilica, ...).
    #[serde(default)]
    pub bounded: AltVpGroup,
    /// Boards with a repeatable VP token source (Monument, Goons, Wedding, ...).
    #[serde(default)]
    pub unbounded: AltVpGroup,
}

/// Alt VP scored by seats in decided games with detailed data on one kind of board.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AltVpGroup {
    pub seat_games: u32,
    /// Average alt VP per seat-game, VP tokens included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_vp_per_game: Option<f64>,
    /// Average VP tokens per seat-game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vp_tokens_per_game: Option<f64>,
    /// Alt VP as a fraction of all VP scored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_vp_share: Option<f64>,
    /// Fraction of seat-games scoring any alt VP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoring_rate: Option<f64>,
    /// Score rate (ties shared) of a seat that scored strictly more alt VP than every
    /// opponent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leader_win_rate: Option<f64>,
    #[serde(default)]
    pub leader_games: u32,
}

/// Global meta statistics for a single card or landscape across matching boards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardStat {
    pub card: String,
    /// `"Card"`, `"Event"`, `"Project"`, `"Way"`, `"Landmark"`, ...
    pub kind: String,
    pub set: String,
    pub cost: String,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub basic: bool,
    /// Whether players can actively buy or invoke this entry (Cards, Events, Projects, Ways).
    /// False for passive landscapes (Landmarks, Allies, Traits, Prophecies, Studies).
    #[serde(default)]
    pub buyable: bool,
    /// Matching games where this card/landscape was on the board.
    pub board_games: u32,
    /// Of `board_games`, how many have detailed activity data.
    pub detailed_board_games: u32,
    /// How many of `board_games` ended with this pile empty.
    pub emptied_games: u32,
    /// Average turns (decided games) when this card is on the board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_game_turns: Option<f64>,
    /// Fraction of `board_games` that ended by 3-pile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub three_pile_rate: Option<f64>,
    /// Fraction of player-seats (in detailed games) that bought >= 1 copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bought_seat_rate: Option<f64>,
    /// Fraction of player-seats (in detailed games) that gained >= 1 copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gained_seat_rate: Option<f64>,
    /// Average copies bought per seat when on the board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_bought: Option<f64>,
    /// Average copies gained per seat when on the board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_gained: Option<f64>,
    /// Fraction of seats that bought this card in their opening (turns 1-2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening_rate: Option<f64>,
    /// Win rate among seats that bought >= 1 copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub win_rate_when_bought: Option<f64>,
    /// Win rate among seats that bought 0 copies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub win_rate_when_skipped: Option<f64>,
    /// Number of seats that bought >= 1 copy (sample size for `win_rate_when_bought`).
    #[serde(default)]
    pub bought_seats: u32,
    /// Rating-adjusted performance when buying/using >= 1 copy in 2p rated games:
    /// average `(actual_score - expected_score)` from pre-game ratings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating_lift_when_bought: Option<f64>,
    #[serde(default)]
    pub rating_lift_games: u32,
    /// In 2-player detailed games where one seat gained strictly more copies than the other,
    /// how often the seat with more copies won.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more_copies_win_rate: Option<f64>,
    #[serde(default)]
    pub more_copies_games: u32,
}

/// A single player's tendency and performance with a card compared to the global field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerCardStat {
    pub card: String,
    pub kind: String,
    pub set: String,
    pub cost: String,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub basic: bool,
    #[serde(default)]
    pub buyable: bool,
    /// Detailed games of this player where this card was on the board.
    pub board_games: u32,
    /// How many of those games this player bought >= 1 copy.
    pub bought_games: u32,
    /// `bought_games / board_games`.
    pub bought_rate: f64,
    /// Global `bought_seat_rate` for this card under the same filters, for delta comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_bought_rate: Option<f64>,
    /// Average copies this player bought when on the board.
    pub avg_bought: f64,
    /// Average copies this player gained when on the board.
    pub avg_gained: f64,
    /// Fraction of `board_games` where this player opened with it (turns 1-2).
    pub opening_rate: f64,
    /// Player's win rate in games where they bought >= 1 copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub win_rate_when_bought: Option<f64>,
    /// Player's win rate in games where this card was on the board (bought or not).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_win_rate: Option<f64>,
}

/// One row of the cross-player / cross-model playstyle comparison table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerComparisonRow {
    #[serde(default)]
    pub engine: EngineStats,
    #[serde(default)]
    pub economy: Economy,
    #[serde(default)]
    pub action_trajectories: Vec<ActionStat>,
    pub user: UserRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<SeatAgent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<f64>,
    pub games: u32,
    pub wins: u32,
    pub losses: u32,
    pub ties: u32,
    pub win_rate: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub three_pile_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_turns: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_vp_diff: Option<f64>,
    pub detailed_games: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kingdom_bought_per_game: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silver_gold_per_game: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions_bought_per_game: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_per_game: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions_played_per_turn: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_actions_played_per_turn: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_progress: Vec<TurnActionPoint>,
    /// Fraction of observed seats reaching six Action plays on a turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high_action_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_peak_actions_turn: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_peak_actions_turn: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_peak_actions_turn: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_first_province_turn: Option<f64>,
}

/// Available board tag filter with its label and how many games match it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardTagInfo {
    pub id: String,
    pub label: String,
    /// Games whose board has the tag, under the query's other filters and tag terms.
    pub games: u32,
    /// For player stats: the player's score rate (ties shared) in those games.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub win_rate: Option<f64>,
}

/// A player's games and score rate (ties shared) under one choice of a filter, the
/// query's other filters applied.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterRecord {
    pub games: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub win_rate: Option<f64>,
}

/// A player's record under each choice of the venue, player-count and rated filters, so
/// a filter can show what picking it would give.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterRecords {
    /// Keyed by venue; `None` is every venue. Empty for a dominion.games player.
    #[serde(default)]
    pub venues: Vec<(Option<Venue>, FilterRecord)>,
    /// Keyed by player count; `None` is any count.
    #[serde(default)]
    pub players: Vec<(Option<u8>, FilterRecord)>,
    /// Rated games only.
    #[serde(default)]
    pub rated: FilterRecord,
    /// Every board, the tag terms cleared.
    #[serde(default)]
    pub all_boards: FilterRecord,
}

impl FilterRecords {
    pub fn venue(&self, venue: Option<Venue>) -> Option<&FilterRecord> {
        self.venues
            .iter()
            .find(|(v, _)| *v == venue)
            .map(|(_, r)| r)
    }

    pub fn players(&self, players: Option<u8>) -> Option<&FilterRecord> {
        self.players
            .iter()
            .find(|(n, _)| *n == players)
            .map(|(_, r)| r)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageGroup {
    pub games: u32,
    pub totals: crate::transcript::UsageTotals,
    #[serde(default)]
    pub batching: crate::transcript::BatchTotals,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageStats {
    pub all: UsageGroup,
    pub models: std::collections::BTreeMap<String, UsageGroup>,
}

/// `GET /api/stats`. `/api/stats/summary` is the same with `cards` empty, and
/// `/api/stats/cards` only the cards.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalStats {
    #[serde(default)]
    pub usage: UsageStats,
    pub overview: GameShapeStats,
    pub playstyle: PlaystyleStats,
    pub players: Vec<PlayerComparisonRow>,
    pub cards: Vec<CardStat>,
    pub board_tags: Vec<BoardTagInfo>,
}

/// `GET /api/users/{name}/stats` and `GET /api/dominion.games/{name}/stats`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerStats {
    #[serde(default)]
    pub usage: UsageStats,
    pub name: String,
    pub overview: GameShapeStats,
    pub playstyle: PlaystyleStats,
    /// Other players' seats under the same game and board filters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_playstyle: Option<PlaystyleStats>,
    pub cards: Vec<PlayerCardStat>,
    pub board_tags: Vec<BoardTagInfo>,
    #[serde(default)]
    pub filters: FilterRecords,
    /// With `StatsQuery::vs`: the matchup against that opponent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versus: Option<Versus>,
}

/// A player's games against one opponent (`StatsQuery::vs`), beyond what `PlayerStats`
/// says of them: the overview is the player's record against them, the field playstyle
/// theirs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Versus {
    /// The opponent's seat in the latest game.
    pub opponent: PastPlayer,
    /// The player's seat in the latest game.
    pub player: PastPlayer,
    /// The opponent's model usage over these games.
    #[serde(default)]
    pub opponent_usage: UsageStats,
    /// Two-sided exact binomial p-value of the wins and losses (ties left out) against an
    /// even matchup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p_value: Option<f64>,
    /// 95% Wilson interval of the player's score rate (ties counted as half).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval: Option<(f64, f64)>,
    /// Rated two-player games with both pre-game ratings: how many, the player's score
    /// in them and what those ratings expected of it.
    #[serde(default)]
    pub rated_games: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rated_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_score: Option<f64>,
    /// The record by how long a decided game lasted (the most turns any seat took).
    #[serde(default)]
    pub by_length: Vec<VersusBucket>,
    /// The record by how a game ended.
    #[serde(default)]
    pub by_ending: Vec<VersusBucket>,
    /// Every game, oldest first.
    #[serde(default)]
    pub games: Vec<VersusGame>,
    /// Each buyable card or landscape on these boards, most boards first.
    #[serde(default)]
    pub cards: Vec<VersusCard>,
}

/// The player's record in some of a matchup's games.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersusBucket {
    pub label: String,
    pub games: u32,
    pub wins: u32,
    pub losses: u32,
    pub ties: u32,
}

/// How a game came out for the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VersusOutcome {
    Win,
    Loss,
    Tie,
}

/// One game of a matchup, from the player's side.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersusGame {
    pub id: String,
    pub ended: u64,
    pub outcome: VersusOutcome,
    pub vp: i32,
    pub opponent_vp: i32,
    /// The most turns any seat took.
    pub turns: u32,
    pub reason: String,
    /// The player sat before the opponent.
    pub first: bool,
    /// It replays at `/game/{id}/replay`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub replayable: bool,
    /// The player resigned; the opponent resigned.
    #[serde(default, skip_serializing_if = "is_false")]
    pub resigned: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub opponent_resigned: bool,
    /// Ratings after the game, where rated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opponent_rating: Option<f64>,
}

/// A card or landscape on a matchup's boards: how the player did with it there, and how
/// each side bought it, over the games with recorded activity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersusCard {
    pub card: String,
    pub kind: String,
    pub set: String,
    pub cost: String,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub basic: bool,
    /// Games with this on the board, and the player's score rate in them.
    pub board_games: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    /// Of those, the games with recorded activity.
    pub detailed_games: u32,
    pub bought_rate: f64,
    pub avg_bought: f64,
    pub opponent_bought_rate: f64,
    pub opponent_avg_bought: f64,
    /// Games where one side gained more copies than the other, and how many of those the
    /// player gained more in, and won.
    pub more_copies_games: u32,
    pub more_copies_mine: u32,
    pub more_copies_wins: u32,
}

/// Public activity on one observed own turn. Unavailable recording data stays absent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TurnOutput {
    /// Highest balance at a Buy move prompt, including Treasures actually played.
    pub coins: Option<u32>,
    pub gained: Vec<String>,
    /// Gains directly caused by buying that card, excluding on-buy bonuses.
    pub purchased: Option<u32>,
    pub trashed: u32,
    /// Positive printed VP on gains plus positive VP token awards.
    pub vp: u32,
    /// Change in cards in the active player's zones, including returns and exchanges.
    pub net: Option<i32>,
    pub supply_gains: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeatFlow {
    pub seat: u8,
    pub pattern: ActionPattern,
    pub actions: Vec<u32>,
    pub output: Vec<TurnOutput>,
    pub off_turn_gains: u32,
    pub first_green: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameFlow {
    pub seats: Vec<SeatFlow>,
    pub matchup: Option<ActionPattern>,
    pub highlights: Vec<String>,
}

pub const HISTORY_STYLES: &[(&str, &str)] = &[
    ("low-action-mirror", "Low-action mirror"),
    ("asymmetric", "Asymmetric"),
    ("parallel-buildup", "Parallel buildup"),
    ("staggered-buildup", "Staggered buildup"),
    ("low", "Low"),
    ("modest", "Modest"),
    ("repeated-highs", "Repeated highs"),
    ("taper", "Taper"),
    ("late-surge", "Late surge"),
    ("brief-burst", "Brief burst"),
    ("engine-punished", "Lower peak won"),
    ("duel", "Engine duel"),
    ("mega", "15+ Actions"),
    ("early", "Province or Colony by T8"),
    ("close", "Within 3 VP"),
    ("alt-vp", "Alt VP swung result"),
    ("six-gains", "6+ gains"),
    ("double", "$16+"),
    ("piles", "Pile-out"),
    ("province", "Provinces or Colonies depleted"),
    ("resigned", "Resignation"),
];

impl ActionPattern {
    pub fn key(self) -> &'static str {
        use ActionPattern::*;
        match self {
            Low => "low",
            Modest => "modest",
            RepeatedHighs => "repeated-highs",
            Taper => "taper",
            LateSurge => "late-surge",
            BriefBurst => "brief-burst",
            LowActionMirror => "low-action-mirror",
            Asymmetric => "asymmetric",
            ParallelBuildup => "parallel-buildup",
            StaggeredBuildup => "staggered-buildup",
            OnlyHigh => "only-high",
            OnlyLow => "only-low",
            Earlier => "earlier",
            Later => "later",
        }
    }
}

/// Per-seat progress curves and metrics for the current board filters.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Economy {
    pub coins: Vec<TurnActionPoint>,
    pub gains: Vec<TurnActionPoint>,
    pub coins_by_turn: Vec<TurnActionPoint>,
    pub gains_by_turn: Vec<TurnActionPoint>,
    pub coin_cutoff: u32,
    pub gain_cutoff: u32,
    pub coin_turns: u32,
    pub observed_turns: u32,
    pub first_money: [Option<f64>; 3],
    pub eight_rate: Option<f64>,
    pub green_delay: Option<f64>,
    pub gains_per_turn: Option<f64>,
    pub gain_rates: [Option<f64>; 3],
    pub non_buy_share: Option<f64>,
    pub supply_per_turn: Option<f64>,
    pub net_per_turn: Option<f64>,
}
