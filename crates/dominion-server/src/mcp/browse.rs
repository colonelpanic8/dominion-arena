//! Browsing, analytics, catalog, lobby, and chat MCP tools:
//! `game_history`, `leaderboard`, `player_profile`, `head_to_head`,
//! `global_stats`, `player_stats`, `series`, `series_leaderboard`, `official_leaderboard`, `official_rating`,
//! `list_cards`, `deal_kingdom`,
//! `lobby_state`, `my_games`, `table_info`, `chat_log`, and `send_chat`.

use dominion_engine::Card;
use dominion_protocol::api::{Dealt, OnlineLeaderboard, OnlineRating, OnlineRatingType};
use dominion_protocol::lobby::{
    ChatLog, HeadToHead, HeadToHeadQuery, History, HistoryQuery, Leaderboard, LeaderboardQuery,
    Lobby, Me, MyGame, OfficialPlayer, Pool, PoolRating, Profile, Ranked, TableInfo, Venue,
    house_display_name,
};
use dominion_protocol::matches::MatchSummary;
use dominion_protocol::round_robin::{RoundRobinList, RoundRobinSummary, RoundRobinView};
use dominion_protocol::series::{
    SeriesLeaderboard, SeriesList, SeriesStage, SeriesSummary, SeriesView,
};
use dominion_protocol::stats::{
    AltVpStats, BoardTerm, GlobalStats, PlayerStats, StatsQuery, UsageStats, VersusOutcome,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt::Write as _;

const DEFAULT_CARDS_LIMIT: usize = 50;
const MAX_CARDS_LIMIT: usize = 500;
const DEFAULT_STATS_CARDS: usize = 25;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryParams {
    /// Games this Arena account played.
    pub user: Option<String>,
    /// Games with a seat of this name (useful for `dominion.games` players).
    pub player: Option<String>,
    /// Search substring matching a player, account, or card/landscape name.
    pub q: Option<String>,
    /// Filter to games against this opponent (`Matchup::key`).
    pub vs: Option<String>,
    /// With `vs`: only games where that opponent was played by this model (`Matchup::model`).
    pub vs_model: Option<String>,
    /// Venue filter: `"arena"` or `"official"`. Omit for both.
    pub venue: Option<Venue>,
    /// Rated games only (excludes voided).
    #[serde(default)]
    pub rated: bool,
    /// Include voided games (omitted by default).
    #[serde(default)]
    pub voided: bool,
    /// Pagination cursor: games ended before this Unix timestamp in ms (`next` from prior page).
    pub before: Option<u64>,
    /// Pagination tie-breaker paired with `before` (`nextId` from prior page).
    pub after_id: Option<String>,
    /// Page size (default 25, server-capped).
    pub limit: Option<usize>,
}

impl HistoryParams {
    pub fn into_query(self) -> HistoryQuery {
        HistoryQuery {
            user: self.user,
            before: self.before,
            after_id: self.after_id,
            limit: Some(self.limit.unwrap_or(25).clamp(1, 100)),
            venue: self.venue,
            rated: self.rated,
            voided: self.voided,
            q: self.q,
            vs: self.vs,
            vs_model: self.vs_model,
            player: self.player,
            ..Default::default()
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardParams {
    /// Leaderboard ID from lobby_state (default "wide"). Retired boards keep their ratings.
    #[serde(default)]
    pub pool: Pool,
    /// Include accounts hidden from the default leaderboard.
    #[serde(default)]
    pub include_hidden: bool,
    /// Include agents whose model has been superseded.
    #[serde(default)]
    pub include_superseded: bool,
    /// Skip this many ranked accounts.
    #[serde(default)]
    pub offset: u32,
    /// Filter rankings: `"people"`, `"machines"`, `"agents"`, or `"bots"`. Omit for all.
    pub only: Option<Ranked>,
    /// Maximum players to return (default 50).
    pub limit: Option<usize>,
}

impl LeaderboardParams {
    pub fn into_query(self) -> LeaderboardQuery {
        LeaderboardQuery {
            pool: self.pool,
            include_hidden: self.include_hidden,
            include_superseded: self.include_superseded,
            offset: self.offset,
            limit: self.limit,
            only: self.only,
        }
    }
}

/// One of dominion.games' ratings, as `/api/online/...?type=` names them.
#[derive(Clone, Copy, Debug, Default, Deserialize, schemars::JsonSchema)]
pub enum RatingTypeParam {
    #[default]
    #[serde(rename = "2p")]
    TwoPlayer,
    #[serde(rename = "3p")]
    ThreePlayer,
    #[serde(rename = "2p-blitz")]
    TwoPlayerBlitz,
    #[serde(rename = "3p-blitz")]
    ThreePlayerBlitz,
}

impl From<RatingTypeParam> for OnlineRatingType {
    fn from(t: RatingTypeParam) -> Self {
        match t {
            RatingTypeParam::TwoPlayer => Self::TwoPlayer,
            RatingTypeParam::ThreePlayer => Self::ThreePlayer,
            RatingTypeParam::TwoPlayerBlitz => Self::TwoPlayerBlitz,
            RatingTypeParam::ThreePlayerBlitz => Self::ThreePlayerBlitz,
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OfficialLeaderboardParams {
    /// `"2p"` (default), `"3p"`, `"2p-blitz"` or `"3p-blitz"`.
    #[serde(default)]
    pub rating_type: RatingTypeParam,
    /// Only players whose name contains this (case-insensitive).
    pub name: Option<String>,
    /// Skip this many of the matching players.
    #[serde(default)]
    pub offset: usize,
    /// Maximum players to return (default 50).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OfficialRatingParams {
    /// The hosted official account: its id or its dominion.games name. Omit for the
    /// primary account.
    pub account: Option<String>,
    /// `"2p"` (default), `"3p"`, `"2p-blitz"` or `"3p-blitz"`.
    #[serde(default)]
    pub rating_type: RatingTypeParam,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileParams {
    /// Account name (or `dominion.games` username when `official` is true).
    pub name: String,
    /// Set true to look up a `dominion.games` player instead of an Arena account.
    #[serde(default)]
    pub official: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HeadToHeadParams {
    /// Arena account name.
    pub name: String,
    /// Venue filter: `"arena"` or `"official"`. Omit for both.
    pub venue: Option<Venue>,
    /// Rated games only.
    #[serde(default)]
    pub rated: bool,
}

impl HeadToHeadParams {
    pub fn query(&self) -> HeadToHeadQuery {
        HeadToHeadQuery {
            venue: self.venue,
            rated: self.rated,
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GlobalStatsParams {
    /// Venue filter: `"arena"` or `"official"`. Omit for both.
    pub venue: Option<Venue>,
    /// Rated games only.
    #[serde(default)]
    pub rated: bool,
    /// Count coached series' games too, whose kingdoms and openings were chosen.
    #[serde(default)]
    pub series: bool,
    /// Restrict to games with this exact player count (e.g. 2, 3, 4).
    pub players: Option<u8>,
    /// Board tags every game must have or lack (`!tag` excludes), e.g. `["trashing", "!curser"]`.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Cards/landscapes every board must have or lack (`!Card` excludes), e.g. `["Chapel", "!Witch"]`.
    #[serde(default)]
    pub cards: Vec<String>,
    /// How many top cards to include in the text summary (default 25; full list is in JSON).
    pub top_cards: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlayerStatsParams {
    /// Arena account name (or `dominion.games` username when `official` is true).
    pub name: String,
    /// Set true for a `dominion.games` player instead of an Arena account.
    #[serde(default)]
    pub official: bool,
    /// Venue filter: `"arena"` or `"official"`. Omit for both.
    pub venue: Option<Venue>,
    /// Rated games only.
    #[serde(default)]
    pub rated: bool,
    /// Count coached series' games too, whose kingdoms and openings were chosen.
    #[serde(default)]
    pub series: bool,
    /// Restrict to games with this exact player count (e.g. 2, 3, 4).
    pub players: Option<u8>,
    /// Board tags every game must have or lack (`!tag` excludes).
    #[serde(default)]
    pub tags: Vec<String>,
    /// Cards/landscapes every board must have or lack (`!Card` excludes).
    #[serde(default)]
    pub cards: Vec<String>,
    /// How many top cards to include in the text summary (default 25; full list is in JSON).
    pub top_cards: Option<usize>,
}

fn parse_terms(raw: &[String]) -> Vec<BoardTerm> {
    raw.iter()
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

impl GlobalStatsParams {
    pub fn query(&self) -> StatsQuery {
        StatsQuery {
            venue: self.venue,
            rated: self.rated,
            series: self.series,
            players: self.players,
            tags: parse_terms(&self.tags),
            cards: parse_terms(&self.cards),
            ..StatsQuery::default()
        }
    }
}

impl PlayerStatsParams {
    pub fn query(&self) -> StatsQuery {
        StatsQuery {
            venue: self.venue,
            rated: self.rated,
            series: self.series,
            players: self.players,
            tags: parse_terms(&self.tags),
            cards: parse_terms(&self.cards),
            vs: None,
            vs_model: None,
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MatchupStatsParams {
    /// Arena account name (or `dominion.games` username when `official` is true).
    pub name: String,
    /// The opponent: an Arena account, else their name in the game (a `head_to_head`
    /// matchup's `key`).
    pub vs: String,
    /// Only games where the opponent was played by this model (a `head_to_head` matchup's
    /// `model`, e.g. `gpt-6.3-astra`); omit for every model.
    pub vs_model: Option<String>,
    /// Set true when `name` is a `dominion.games` player instead of an Arena account.
    #[serde(default)]
    pub official: bool,
    /// Venue filter: `"arena"` or `"official"`. Omit for both.
    pub venue: Option<Venue>,
    /// Rated games only.
    #[serde(default)]
    pub rated: bool,
    /// Count coached series' games too, whose kingdoms and openings were chosen.
    #[serde(default)]
    pub series: bool,
    /// Restrict to games with this exact player count (e.g. 2, 3, 4).
    pub players: Option<u8>,
    /// Board tags every game must have or lack (`!tag` excludes).
    #[serde(default)]
    pub tags: Vec<String>,
    /// Cards/landscapes every board must have or lack (`!Card` excludes).
    #[serde(default)]
    pub cards: Vec<String>,
    /// How many cards to include in the text summary (default 25; full list is in JSON).
    pub top_cards: Option<usize>,
}

impl MatchupStatsParams {
    pub fn query(&self) -> StatsQuery {
        StatsQuery {
            venue: self.venue,
            rated: self.rated,
            series: self.series,
            players: self.players,
            tags: parse_terms(&self.tags),
            cards: parse_terms(&self.cards),
            vs: Some(self.vs.clone()),
            vs_model: self.vs_model.clone(),
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListCardsParams {
    /// Case-insensitive substring match against card name or rules text.
    pub query: Option<String>,
    /// Filter by expansion/set name (case-insensitive substring, e.g. `"Menagerie"`, `"Plunder"`).
    pub set: Option<String>,
    /// Filter by printed type or kind (case-insensitive, e.g. `"Action"`, `"Treasure"`, `"Reaction"`, `"Event"`, `"Project"`, `"Way"`, `"Landmark"`).
    pub card_type: Option<String>,
    /// Filter by printed coin cost (exact match).
    pub cost: Option<u8>,
    /// Only return Kingdom supply cards when true.
    #[serde(default)]
    pub kingdom_only: bool,
    /// Only return landscape cards (Events, Landmarks, Projects, Ways, Allies, Traits, Prophecies) when true.
    #[serde(default)]
    pub landscapes_only: bool,
    /// Include removed 1st-edition cards (default false).
    #[serde(default)]
    pub include_removed: bool,
    /// Maximum cards to return (default 50, max 500).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TableInfoParams {
    /// Lobby table id.
    pub table_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatLogParams {
    /// Chat channel: `"lobby"` or `"game-<id>"` (e.g. `"game-g751"`).
    pub channel: String,
    /// Only return messages with id greater than this (default 0).
    #[serde(default)]
    pub after: u64,
    /// Seat token, needed only for a private game's chat channel.
    pub token: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendChatParams {
    /// Chat channel: `"lobby"` or `"game-<id>"`.
    pub channel: String,
    /// Message text to send.
    pub text: String,
    /// Seat token, optional when posting in a game you hold a token for.
    pub token: Option<String>,
}

pub fn render_history(history: &History) -> (Value, String) {
    let mut text = String::new();
    let _ = writeln!(text, "HISTORY ({} games)", history.games.len());
    for g in &history.games {
        let scores: Vec<String> = g
            .players
            .iter()
            .map(|p| {
                let mut s = format!("{} {}VP ({}t", p.display_name(g.venue), p.vp, p.turns);
                if p.resigned {
                    s.push_str(", res");
                }
                s.push(')');
                s
            })
            .collect();
        let rated = if g.rated { "rated" } else { "unrated" };
        let _ = writeln!(
            text,
            "  {} [{}] ({rated}, {}): {} | kingdom: {}",
            g.id,
            match g.venue {
                Venue::Arena => "arena",
                Venue::Official => "official",
            },
            g.reason,
            scores.join(" vs "),
            g.kingdom.join(", "),
        );
    }
    if let Some(next) = history.next {
        let after_id = history
            .next_id
            .as_deref()
            .map(|id| format!(", after_id={id}"))
            .unwrap_or_default();
        let _ = writeln!(text, "  next cursor: before={next}{after_id}");
    }
    let value = serde_json::to_value(history).expect("History serializes");
    (value, text)
}

pub fn render_leaderboard(board: &Leaderboard) -> (Value, String) {
    let mut text = String::new();
    let _ = writeln!(text, "LEADERBOARD ({} players)", board.players.len());
    for l in &board.players {
        let model = l
            .agent
            .as_ref()
            .filter(|a| a.model.is_some())
            .map(|a| a.display_name(&l.user.name))
            .filter(|m| !m.eq_ignore_ascii_case(&l.user.name))
            .map(|m| format!(" [{m}]"))
            .unwrap_or_default();
        let place = if l.provisional {
            "—".to_string()
        } else {
            format!("#{}", l.rank)
        };
        let _ = writeln!(
            text,
            "  {:<4} {:<24} {:>4.0} (±{:<2.0})  {}g ({}W-{}L-{}T){}{model}{}{}",
            place,
            l.user.name,
            l.rating.rating,
            l.rating.deviation,
            l.rating.games,
            l.rating.wins,
            l.rating.games.saturating_sub(l.rating.wins + l.rating.ties),
            l.rating.ties,
            if l.hidden { " [hidden]" } else { "" },
            if l.provisional { " [provisional]" } else { "" },
            l.superseded_by
                .as_ref()
                .map(|id| format!(" [superseded by {id}]"))
                .unwrap_or_default(),
        );
    }
    let value = serde_json::to_value(board).expect("Leaderboard serializes");
    (value, text)
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SeriesParams {
    /// The series to read. Omit to list the series being played and the latest that ended.
    pub id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelSeriesParams {
    /// The series to end, unrated, with the games it is playing.
    pub id: String,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoundRobinParams {
    /// The round robin to read, or omit to list round robins.
    pub id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelRoundRobinParams {
    /// The round robin whose unfinished meetings should end.
    pub id: String,
}

fn round_robin_line(s: &RoundRobinSummary) -> String {
    format!(
        "{} {:?}, round {} of {}, {} contestants, {} games per meeting, {} meetings finished",
        s.id,
        s.stage,
        s.round,
        s.total_rounds,
        s.contestants.len(),
        s.settings.games_per_meeting,
        s.completed
    )
}

pub fn render_round_robins(list: &RoundRobinList) -> (Value, String) {
    let mut text = format!("ROUND ROBINS ({})\n", list.round_robins.len());
    for event in &list.round_robins {
        let _ = writeln!(text, "  {}", round_robin_line(event));
        for c in &event.contestants {
            let _ = writeln!(text, "    {}", c.label());
        }
    }
    (json!(list), text)
}

pub fn render_round_robin(view: &RoundRobinView) -> (Value, String) {
    let mut text = format!("ROUND ROBIN {}\n", round_robin_line(&view.summary));
    for row in &view.standings {
        let _ = writeln!(
            text,
            "  Rank {}: #{} {} — {} points in {} games, {} head-to-head",
            row.rank,
            row.contestant + 1,
            view.summary.contestants[row.contestant].label(),
            row.points,
            row.played,
            row.head_to_head
        );
    }
    for (i, round) in view.rounds.iter().enumerate() {
        let _ = writeln!(text, "ROUND {}", i + 1);
        for pair in &round.pairings {
            let [a, b] = pair.contestants.map(|n| n + 1);
            let _ = write!(text, "  #{a} vs #{b}");
            if let Some(m) = &pair.series {
                let _ = write!(
                    text,
                    "  {} {:?}  {} - {}",
                    m.id, m.stage, m.score[0], m.score[1]
                );
                if let Some(why) = &m.waiting {
                    let _ = write!(text, "  Waiting: {why}");
                }
            }
            text.push('\n');
        }
        if let Some(bye) = round.bye {
            let _ = writeln!(text, "  #{} has a bye", bye + 1);
        }
    }
    (json!(view), text)
}

fn series_line(s: &SeriesSummary) -> String {
    let [a, b] = [0, 1].map(|i| s.contestants.get(i).map(|c| c.label()).unwrap_or_default());
    let score = |i: usize| s.score.get(i).copied().unwrap_or_default();
    let stage = match (s.stage, s.winner) {
        (SeriesStage::Pick, _) => format!("round {}, choosing kingdoms", s.round),
        (SeriesStage::Respond, _) => format!("round {}, briefing", s.round),
        (SeriesStage::Play, _) => format!("round {}, playing", s.round),
        (SeriesStage::Cancelled, _) => "cancelled".into(),
        (SeriesStage::Finished, None) => "drawn".into(),
        (SeriesStage::Finished, Some(0)) => format!("won by {a}"),
        (SeriesStage::Finished, Some(_)) => format!("won by {b}"),
    };
    format!(
        "{}: {a} {} - {} {b} ({}; {stage})",
        s.id,
        score(0),
        score(1),
        s.settings.label()
    )
}

pub fn render_series_list(list: &SeriesList) -> (Value, String) {
    let mut text = format!("SERIES ({})\n", list.series.len());
    for s in &list.series {
        let _ = writeln!(text, "  {}", series_line(s));
    }
    let value = serde_json::to_value(list).expect("SeriesList serializes");
    (value, text)
}

pub fn render_series(view: &SeriesView) -> (Value, String) {
    let mut text = format!("SERIES {}\n", series_line(&view.summary));
    if let Some(meeting) = &view.summary.round_robin {
        let _ = writeln!(
            text,
            "Round robin {}, round {} of {}",
            meeting.id, meeting.round, meeting.rounds
        );
    }
    if let Some(waiting) = &view.waiting {
        let _ = writeln!(text, "WAITING: {waiting}");
    }
    let player = |side: usize| {
        let contestant = view.summary.contestants.get(side);
        contestant.map_or("?", |c| c.player.as_str())
    };
    for (n, round) in view.rounds.iter().enumerate() {
        let _ = writeln!(text, "ROUND {}", n + 1);
        for b in &round.boards {
            let picker = usize::from(b.picker);
            let cards: Vec<&str> = (b.kingdom.iter().chain(&b.landscapes))
                .map(String::as_str)
                .collect();
            let _ = writeln!(
                text,
                "  side {picker} ({}, second){}: {}",
                player(picker),
                if b.dealt { ", dealt at random" } else { "" },
                cards.join(", ")
            );
            if !b.opening.is_empty() {
                let _ = writeln!(text, "    opening: {}", b.opening.join(", "));
            }
            match &b.game {
                Some(g) if g.running => {
                    let _ = writeln!(text, "    game {}: running", g.id);
                }
                Some(g) => {
                    let _ = writeln!(
                        text,
                        "    game {}: points {:?}, VP {:?}, turns {:?}, {}",
                        g.id, g.points, g.vp, g.turns, g.reason
                    );
                }
                None => {}
            }
            for (side, reason) in b.reasons.iter().enumerate() {
                if let Some(reason) = reason {
                    let _ = writeln!(text, "    {}'s coach: {reason}", player(side));
                }
            }
        }
    }
    let value = serde_json::to_value(view).expect("SeriesView serializes");
    (value, text)
}

pub fn render_series_leaderboard(board: &SeriesLeaderboard) -> (Value, String) {
    let mut text = format!(
        "SERIES LEADERBOARD ({} contestants)\n",
        board.contestants.len()
    );
    for (i, c) in board.contestants.iter().enumerate() {
        let Some(r) = &c.rating else { continue };
        let _ = writeln!(
            text,
            "  #{:<3} {} {:.0} (±{:.0})  {} series ({}W-{}L-{}D)",
            i + 1,
            c.label(),
            r.rating,
            r.deviation,
            r.games,
            r.wins,
            r.games.saturating_sub(r.wins + r.ties),
            r.ties,
        );
    }
    let value = serde_json::to_value(board).expect("SeriesLeaderboard serializes");
    (value, text)
}

fn rating_type_name(t: OnlineRatingType) -> String {
    serde_json::to_value(t)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

/// dominion.games' leaderboard: the players matching `p`'s name filter, paged. The value
/// is the leaderboard with only that page of players, plus how many matched (`total`).
pub fn render_official_leaderboard(
    board: &OnlineLeaderboard,
    p: &OfficialLeaderboardParams,
) -> (Value, String) {
    let needle = p.name.as_deref().map(str::to_lowercase);
    let matching: Vec<_> = (board.players.iter())
        .filter(|l| {
            needle
                .as_deref()
                .is_none_or(|n| l.name.to_lowercase().contains(n))
        })
        .collect();
    let total = matching.len();
    let page: Vec<_> = (matching.into_iter())
        .skip(p.offset)
        .take(p.limit.unwrap_or(50))
        .cloned()
        .collect();
    let mut text = String::new();
    let _ = writeln!(
        text,
        "DOMINION.GAMES LEADERBOARD {} ({} of {total} players from {})",
        rating_type_name(board.rating_type),
        page.len(),
        p.offset,
    );
    for l in &page {
        let rank = l.rank.map_or("-".into(), |r| format!("#{r}"));
        let _ = writeln!(
            text,
            "  {rank:<6} {:<24} level {:>5.2} ({:+.2})  skill {:.1} ±{:.1}  {}g ({}W-{}L-{}T){}",
            l.name,
            l.level,
            l.level_change,
            l.skill,
            l.deviation,
            l.games,
            l.wins,
            l.losses,
            l.ties,
            if l.hosted { " [hosted]" } else { "" },
        );
    }
    let mut value = serde_json::to_value(OnlineLeaderboard {
        players: page,
        ..board.clone()
    })
    .expect("OnlineLeaderboard serializes");
    value["total"] = json!(total);
    (value, text)
}

pub fn render_official_rating(r: &OnlineRating) -> (Value, String) {
    let mut text = String::new();
    let _ = writeln!(
        text,
        "{} on dominion.games, {}: level {:.2}{} (skill {:.1} ±{:.1}, n={}){}",
        r.account,
        rating_type_name(r.rating_type),
        r.level,
        if r.provisional { " provisional" } else { "" },
        r.skill,
        r.deviation,
        r.games,
        r.rank.map_or(String::new(), |n| format!(", rank #{n}")),
    );
    let _ = writeln!(
        text,
        "  record {}W-{}L-{}T  best level {:.2}{}  best streaks: {} wins, {} losses",
        r.wins,
        r.losses,
        r.ties,
        r.best_level,
        r.best_rank
            .map_or(String::new(), |n| format!(", best rank #{n}")),
        r.best_win_streak,
        r.best_loss_streak,
    );
    if let Some(period) = &r.period {
        let _ = writeln!(
            text,
            "  open period: {} games vs {} opponents, score {:.1} (expected {:.1}), from level {:.2}",
            period.results,
            period.distinct_opponents,
            period.score,
            period.expected_score,
            period.start_level,
        );
    }
    if !r.results.is_empty() {
        let _ = writeln!(text, "  recent games (newest first):");
        for g in r.results.iter().take(15) {
            let opponents: Vec<_> = g.opponents.iter().map(|o| o.name.as_str()).collect();
            let _ = writeln!(
                text,
                "    {} {:?} vs {} score {} (level {:.2} vs {:.2}, expected {:.2}){}",
                g.game,
                g.outcome,
                opponents.join(", "),
                g.score,
                g.level,
                g.opponent_level,
                g.expected_score,
                if g.rated { "" } else { " unrated" },
            );
        }
    }
    let value = serde_json::to_value(r).expect("OnlineRating serializes");
    (value, text)
}

/// How many points of a rating's history a tool shows a model.
const HISTORY_SHOWN: usize = 30;

fn latest<T: Clone>(points: &[T]) -> Vec<T> {
    points[points.len().saturating_sub(HISTORY_SHOWN)..].to_vec()
}

pub fn render_profile(
    p: &Profile,
    pools: &dominion_protocol::lobby::PoolCatalog,
) -> (Value, String) {
    let mut text = String::new();
    let _ = writeln!(
        text,
        "PROFILE {} ({:?}) — rating {:.0} (±{:.0})",
        p.user.name, p.user.kind, p.rating.rating, p.rating.deviation
    );
    if let Some(about) = &p.about {
        let _ = writeln!(text, "  about: {about}");
    }
    let _ = writeln!(
        text,
        "  arena: {} games ({}W), rated {} games ({}W-{}T)",
        p.stats.games, p.stats.wins, p.rating.games, p.rating.wins, p.rating.ties,
    );
    for PoolRating { pool, rating, .. } in &p.pools {
        let _ = writeln!(
            text,
            "  {} card pool: rating {:.0} (±{:.0}), {} games ({}W-{}T)",
            pools.name(*pool),
            rating.rating,
            rating.deviation,
            rating.games,
            rating.wins,
            rating.ties,
        );
    }
    if p.official_games > 0 {
        let names: Vec<String> = p
            .official_names
            .iter()
            .map(|n| format!("{} ({})", n.name, n.games))
            .collect();
        let _ = writeln!(
            text,
            "  dominion.games: {} games{}",
            p.official_games,
            if names.is_empty() {
                String::new()
            } else {
                format!(" as {}", names.join(", "))
            }
        );
    }
    if !p.recent.is_empty() {
        text.push_str("  recent games:\n");
        for g in p.recent.iter().take(15) {
            let scores: Vec<String> = g
                .players
                .iter()
                .map(|pl| format!("{} {}VP", pl.display_name(g.venue), pl.vp))
                .collect();
            let _ = writeln!(text, "    {} ({}): {}", g.id, g.reason, scores.join(" vs "));
        }
    }
    let shown = Profile {
        rating_history: latest(&p.rating_history),
        pools: (p.pools.iter())
            .map(|r| PoolRating {
                history: latest(&r.history),
                ..r.clone()
            })
            .collect(),
        ..p.clone()
    };
    let value = serde_json::to_value(shown).expect("Profile serializes");
    (value, text)
}

pub fn render_official_player(p: &OfficialPlayer) -> (Value, String) {
    let mut text = String::new();
    let level = p
        .level
        .map(|l| format!(" — level {l:.2}"))
        .unwrap_or_default();
    let _ = writeln!(
        text,
        "OFFICIAL PLAYER {}{level} ({} games)",
        p.name, p.games
    );
    if let Some(kept) = &p.kept {
        let _ = writeln!(
            text,
            "  kept account: /online/{} (owner {})",
            kept.id, kept.owner
        );
    }
    if !p.played_by.is_empty() {
        text.push_str("  played by:\n");
        for s in &p.played_by {
            let account = s.seat.account.as_deref().unwrap_or(&s.seat.name);
            let label = match &s.seat.played_by {
                dominion_protocol::lobby::PlayedBy::Agent(a) if a.model.is_some() => {
                    let display = a.display_name(account);
                    if display.eq_ignore_ascii_case(account) {
                        display
                    } else {
                        format!("{account} [{display}]")
                    }
                }
                _ => account.to_string(),
            };
            let _ = writeln!(text, "    {label} ({}/{} wins)", s.wins, s.games);
        }
    }
    if !p.opponents.is_empty() {
        text.push_str("  top opponents:\n");
        for m in p.opponents.iter().take(15) {
            let model = m
                .model
                .as_deref()
                .map(|s| format!(" [{s}]"))
                .unwrap_or_default();
            let _ = writeln!(
                text,
                "    {}{model} — {}g ({}W-{}L-{}T)",
                m.key, m.games, m.wins, m.losses, m.ties
            );
        }
    }
    let mut shown = p.clone();
    for series in &mut shown.recorded_levels {
        series.points = latest(&series.points);
    }
    let value = serde_json::to_value(shown).expect("OfficialPlayer serializes");
    (value, text)
}

pub fn render_head_to_head(name: &str, h2h: &HeadToHead) -> (Value, String) {
    let mut text = String::new();
    let _ = writeln!(
        text,
        "HEAD-TO-HEAD for {name} ({} matchups)",
        h2h.opponents.len()
    );
    for m in &h2h.opponents {
        let model = m
            .model
            .as_deref()
            .map(|s| format!(" [{s}]"))
            .unwrap_or_default();
        let _ = writeln!(
            text,
            "  {}{model}: {}g ({}W-{}L-{}T)",
            m.key, m.games, m.wins, m.losses, m.ties
        );
    }
    let value = serde_json::to_value(h2h).expect("HeadToHead serializes");
    (value, text)
}

fn fmt_opt(v: Option<f64>, suffix: &str) -> String {
    v.map(|x| format!("{x:.2}{suffix}"))
        .unwrap_or_else(|| "-".into())
}

fn fmt_pct(v: Option<f64>) -> String {
    v.map(|x| format!("{:.1}%", x * 100.0))
        .unwrap_or_else(|| "-".into())
}

fn write_alt_vp(text: &mut String, alt: &AltVpStats) {
    for (label, g) in [("bounded", &alt.bounded), ("unbounded", &alt.unbounded)] {
        if g.seat_games == 0 {
            continue;
        }
        let _ = writeln!(
            text,
            "  alt VP on {label} boards ({} seats): altVP/g={} tokens/g={} share={} scoring={} leaderWin={} (n={})",
            g.seat_games,
            fmt_opt(g.alt_vp_per_game, ""),
            fmt_opt(g.vp_tokens_per_game, ""),
            fmt_pct(g.alt_vp_share),
            fmt_pct(g.scoring_rate),
            fmt_pct(g.leader_win_rate),
            g.leader_games,
        );
    }
}

fn render_actions(text: &mut String, ps: &dominion_protocol::stats::PlaystyleStats) {
    let Some(max) = ps.max_peak_actions_turn else {
        return;
    };
    let _ = writeln!(
        text,
        "  own turns median={} peaks median={} mean={} max={max} reached 6+={}",
        fmt_opt(ps.median_actions_played_per_turn, ""),
        fmt_opt(ps.median_peak_actions_turn, ""),
        fmt_opt(ps.avg_peak_actions_turn, ""),
        fmt_pct(ps.high_action_rate())
    );
    for (label, rows) in [
        ("trajectories", &ps.action_trajectories),
        ("2p matchups", &ps.action_matchups),
    ] {
        let mix = rows
            .iter()
            .flat_map(|r| std::iter::once(r).chain(&r.roles))
            .filter(|r| r.games > 0)
            .map(|r| {
                let rate = r
                    .win_rate
                    .map(|_| format!(" win {}", fmt_pct(r.win_rate)))
                    .unwrap_or_default();
                format!("{} {}{rate}", r.pattern.label(), r.games)
            })
            .collect::<Vec<_>>();
        if !mix.is_empty() {
            let _ = writeln!(text, "  {label}: {}", mix.join(" | "));
        }
    }
}

pub fn render_global_stats(stats: &GlobalStats, top_cards: Option<usize>) -> (Value, String) {
    let top_cards = top_cards.unwrap_or(DEFAULT_STATS_CARDS).min(200);
    let o = &stats.overview;
    let ps = &stats.playstyle;
    let mut text = String::new();
    let _ = writeln!(
        text,
        "GLOBAL STATS — {} games ({} decided, {} 3-pile, {} Province, {} resign)",
        o.games, o.decided_games, o.three_pile_games, o.province_endings, o.resign_endings
    );
    let _ = writeln!(
        text,
        "  avg turns={} avg VP={} avg margin={} close={}",
        fmt_opt(o.avg_turns, ""),
        fmt_opt(o.avg_vp, ""),
        fmt_opt(o.avg_vp_diff, ""),
        o.close_games,
    );
    if ps.detailed_games > 0 {
        let _ = writeln!(
            text,
            "  playstyle ({} detailed): kingdom/g={} silver+gold/g={} trash/g={} actions/turn={} deck={} 1stProv=T{}",
            ps.detailed_games,
            fmt_opt(ps.kingdom_bought_per_game, ""),
            fmt_opt(ps.silver_gold_per_game, ""),
            fmt_opt(ps.trashed_per_game, ""),
            fmt_opt(ps.actions_played_per_turn, ""),
            fmt_opt(ps.final_deck_size, ""),
            fmt_opt(ps.avg_first_province_turn, ""),
        );
        write_alt_vp(&mut text, &ps.alt_vp);
        render_actions(&mut text, ps);
    }
    if !stats.players.is_empty() {
        text.push_str("  top players:\n");
        for p in stats.players.iter().take(15) {
            let rating = p
                .rating
                .map(|r| format!("{r:.0}"))
                .unwrap_or_else(|| "-".into());
            let model = p
                .agent
                .as_ref()
                .filter(|a| a.model.is_some())
                .map(|a| a.display_name(&p.user.name))
                .filter(|m| !m.eq_ignore_ascii_case(&p.user.name))
                .map(|m| format!(" [{m}]"))
                .unwrap_or_default();
            let _ = writeln!(
                text,
                "    {:<24} r={:<4} {}g ({:.1}% W) turns={} vpDiff={}{model}",
                p.user.name,
                rating,
                p.games,
                p.win_rate * 100.0,
                fmt_opt(p.avg_turns, ""),
                fmt_opt(p.avg_vp_diff, ""),
            );
        }
    }
    if !stats.cards.is_empty() && top_cards > 0 {
        let _ = writeln!(
            text,
            "  cards (showing up to {top_cards} of {}):",
            stats.cards.len()
        );
        for c in stats.cards.iter().take(top_cards) {
            let _ = writeln!(
                text,
                "    {:<20} ({}, {}) boards={} buy={} winBought={} lift={}",
                c.card,
                c.cost,
                c.set,
                c.board_games,
                fmt_pct(c.bought_seat_rate),
                fmt_pct(c.win_rate_when_bought),
                fmt_opt(c.rating_lift_when_bought, ""),
            );
        }
    }
    if stats.usage.all.games > 0 {
        let cost = stats
            .usage
            .all
            .totals
            .cost()
            .map(|m| format!(" ${:.2}", m as f64 / 1_000_000.0))
            .unwrap_or_default();
        let _ = writeln!(
            text,
            "  usage: {} games, {} tokens{cost}",
            stats.usage.all.games,
            stats.usage.all.totals.tokens()
        );
    }
    batching(&mut text, &stats.usage);
    let value = serde_json::to_value(stats).expect("GlobalStats serializes");
    (value, text)
}

/// Each model's batched steps, for those that batched.
fn batching(text: &mut String, usage: &UsageStats) {
    for (model, group) in &usage.models {
        if !group.batching.is_empty() {
            let _ = writeln!(text, "  batching {model}: {}", group.batching.summary());
        }
    }
}

pub fn render_player_stats(stats: &PlayerStats, top_cards: Option<usize>) -> (Value, String) {
    let top_cards = top_cards.unwrap_or(DEFAULT_STATS_CARDS).min(200);
    let o = &stats.overview;
    let ps = &stats.playstyle;
    let mut text = String::new();
    let _ = writeln!(
        text,
        "PLAYER STATS {} — {} games ({}W-{}L-{}T, {} decided)",
        stats.name, o.games, o.wins, o.losses, o.ties, o.decided_games
    );
    let _ = writeln!(
        text,
        "  avg turns={} avg VP={} avg vpDiff={} 1stSeat={}/{} 2ndSeat={}/{}",
        fmt_opt(o.avg_turns, ""),
        fmt_opt(o.avg_vp, ""),
        fmt_opt(o.avg_vp_diff, ""),
        o.first_seat_wins,
        o.first_seat_games,
        o.second_seat_wins,
        o.second_seat_games,
    );
    if ps.detailed_games > 0 {
        let _ = writeln!(
            text,
            "  playstyle ({} detailed): kingdom/g={} silver+gold/g={} trash/g={} actions/turn={} deck={} megaturn={}",
            ps.detailed_games,
            fmt_opt(ps.kingdom_bought_per_game, ""),
            fmt_opt(ps.silver_gold_per_game, ""),
            fmt_opt(ps.trashed_per_game, ""),
            fmt_opt(ps.actions_played_per_turn, ""),
            fmt_opt(ps.final_deck_size, ""),
            fmt_pct(ps.megaturn_rate),
        );
        write_alt_vp(&mut text, &ps.alt_vp);
        render_actions(&mut text, ps);
    }
    if !stats.cards.is_empty() && top_cards > 0 {
        let _ = writeln!(
            text,
            "  cards (showing up to {top_cards} of {}):",
            stats.cards.len()
        );
        for c in stats.cards.iter().take(top_cards) {
            let _ = writeln!(
                text,
                "    {:<20} boards={} bought={:.1}% (field {}) winBought={}",
                c.card,
                c.board_games,
                c.bought_rate * 100.0,
                fmt_pct(c.field_bought_rate),
                fmt_pct(c.win_rate_when_bought),
            );
        }
    }
    batching(&mut text, &stats.usage);
    let value = serde_json::to_value(stats).expect("PlayerStats serializes");
    (value, text)
}

pub fn render_matchup_stats(stats: &PlayerStats, top_cards: Option<usize>) -> (Value, String) {
    let top_cards = top_cards.unwrap_or(DEFAULT_STATS_CARDS).min(200);
    let value = serde_json::to_value(stats).expect("PlayerStats serializes");
    let o = &stats.overview;
    let mut text = String::new();
    let Some(v) = &stats.versus else {
        let _ = writeln!(text, "MATCHUP {}: no finished games match", stats.name);
        return (value, text);
    };
    let opponent = match v.opponent.model_key() {
        Some(m) => format!("{} [{m}]", v.opponent.name),
        None => v.opponent.name.clone(),
    };
    let score =
        (o.games > 0).then(|| (f64::from(o.wins) + 0.5 * f64::from(o.ties)) / f64::from(o.games));
    let _ = writeln!(
        text,
        "MATCHUP {} vs {opponent} — {} games: {}W-{}L-{}T, score {} (95% {}), p={} vs even",
        v.player.name,
        o.games,
        o.wins,
        o.losses,
        o.ties,
        fmt_pct(score),
        v.interval
            .map(|(lo, hi)| format!("{:.0}–{:.0}%", lo * 100.0, hi * 100.0))
            .unwrap_or_else(|| "-".into()),
        v.p_value
            .map(|p| format!("{p:.3}"))
            .unwrap_or_else(|| "-".into()),
    );
    if v.rated_games > 0 {
        let _ = writeln!(
            text,
            "  rated 2p: {} games, score {} vs {} expected from pre-game ratings",
            v.rated_games,
            fmt_pct(v.rated_score),
            fmt_pct(v.expected_score),
        );
    }
    let _ = writeln!(
        text,
        "  decided {}: avg turns={} vpDiff={} (wins {}, losses {}) close={}/{} won",
        o.decided_games,
        fmt_opt(o.avg_turns, ""),
        fmt_opt(o.avg_vp_diff, ""),
        fmt_opt(o.avg_win_margin, ""),
        fmt_opt(o.avg_loss_margin, ""),
        o.close_wins,
        o.close_games,
    );
    let _ = writeln!(
        text,
        "  seat order: first {}/{} won, second {}/{} won; resigned {} / opponent resigned {}",
        o.first_seat_wins,
        o.first_seat_games,
        o.second_seat_wins,
        o.second_seat_games,
        o.resigned_by_self,
        o.resigned_by_opponent,
    );
    let bucket = |b: &dominion_protocol::stats::VersusBucket| {
        format!("{} {}-{}-{}", b.label, b.wins, b.losses, b.ties)
    };
    let lengths: Vec<_> = v
        .by_length
        .iter()
        .filter(|b| b.games > 0)
        .map(bucket)
        .collect();
    let _ = writeln!(text, "  by length: {}", lengths.join(" · "));
    let endings: Vec<_> = v.by_ending.iter().map(bucket).collect();
    let _ = writeln!(text, "  by ending: {}", endings.join(" · "));
    let form: String = (v.games.iter())
        .map(|g| match g.outcome {
            VersusOutcome::Win => 'W',
            VersusOutcome::Loss => 'L',
            VersusOutcome::Tie => 'T',
        })
        .collect();
    let _ = writeln!(text, "  games oldest first: {form}");
    let ps = &stats.playstyle;
    if let Some(f) = stats
        .field_playstyle
        .as_ref()
        .filter(|_| ps.detailed_games > 0)
    {
        let p = ps.detailed_games;
        let _ = writeln!(
            text,
            "  playstyle ({p} detailed), player | opponent: kingdom/g {} | {}, silver+gold/g {} | {}, trash/g {} | {}, actions/turn {} | {}, first Province turn {} | {}, deck {} | {}",
            fmt_opt(ps.kingdom_bought_per_game, ""),
            fmt_opt(f.kingdom_bought_per_game, ""),
            fmt_opt(ps.silver_gold_per_game, ""),
            fmt_opt(f.silver_gold_per_game, ""),
            fmt_opt(ps.trashed_per_game, ""),
            fmt_opt(f.trashed_per_game, ""),
            fmt_opt(ps.actions_played_per_turn, ""),
            fmt_opt(f.actions_played_per_turn, ""),
            fmt_opt(ps.avg_first_province_turn, ""),
            fmt_opt(f.avg_first_province_turn, ""),
            fmt_opt(ps.final_deck_size, ""),
            fmt_opt(f.final_deck_size, ""),
        );
    }
    let cards: Vec<_> = (v.cards.iter())
        .filter(|c| !c.basic)
        .take(top_cards)
        .collect();
    if !cards.is_empty() {
        let _ = writeln!(
            text,
            "  kingdom cards (up to {top_cards}; score = player's when on the board; bought = share of games / copies, player | opponent; more = games the player gained more copies, won of those / of games either did):"
        );
        for c in cards {
            let _ = writeln!(
                text,
                "    {:<20} boards={} score={} bought {:.0}%/{:.1} | {:.0}%/{:.1} more={}w/{} of {}",
                c.card,
                c.board_games,
                fmt_pct(c.score),
                c.bought_rate * 100.0,
                c.avg_bought,
                c.opponent_bought_rate * 100.0,
                c.opponent_avg_bought,
                c.more_copies_wins,
                c.more_copies_mine,
                c.more_copies_games,
            );
        }
    }
    (value, text)
}

pub fn render_card_catalog(p: &ListCardsParams) -> (Value, String) {
    let limit = p
        .limit
        .unwrap_or(DEFAULT_CARDS_LIMIT)
        .clamp(1, MAX_CARDS_LIMIT);
    let q = p.query.as_deref().map(str::to_ascii_lowercase);
    let set = p.set.as_deref().map(str::to_ascii_lowercase);
    let ctype = p.card_type.as_deref().map(str::to_ascii_lowercase);

    let mut matched = Vec::new();
    for &card in Card::ALL {
        let d = card.def();
        if d.removed && !p.include_removed {
            continue;
        }
        if p.kingdom_only && !d.kingdom {
            continue;
        }
        if p.landscapes_only && !card.kind().is_landscape() {
            continue;
        }
        if let Some(cost) = p.cost
            && d.cost.map(|c| c.coins) != Some(cost)
        {
            continue;
        }
        if let Some(set_q) = &set
            && !d.set.to_string().to_ascii_lowercase().contains(set_q)
        {
            continue;
        }
        if let Some(type_q) = &ctype {
            let kind_str = format!("{:?}", card.kind()).to_ascii_lowercase();
            let has_type = d
                .printed_types
                .iter()
                .any(|t| t.to_ascii_lowercase().contains(type_q))
                || kind_str.contains(type_q);
            if !has_type {
                continue;
            }
        }
        if let Some(q) = &q {
            let in_name = d.name.to_ascii_lowercase().contains(q);
            let in_text = d.text.to_ascii_lowercase().contains(q);
            if !in_name && !in_text {
                continue;
            }
        }
        matched.push(card);
    }

    let total = matched.len();
    let shown: Vec<Value> = matched
        .iter()
        .take(limit)
        .map(|&card| {
            let d = card.def();
            json!({
                "name": d.name,
                "set": d.set.to_string(),
                "types": d.printed_types,
                "kind": format!("{:?}", card.kind()).to_ascii_lowercase(),
                "cost": d.cost.map(|c| json!({"coins": c.coins, "potions": c.potions, "debt": c.debt})),
                "kingdom": d.kingdom,
                "basic": d.basic,
                "removed": d.removed,
                "text": d.text,
            })
        })
        .collect();

    let mut text = String::new();
    let _ = writeln!(text, "CARDS (showing {} of {total})", shown.len());
    for &card in matched.iter().take(limit) {
        let d = card.def();
        let cost = d
            .cost
            .map(|c| {
                let mut s = format!("${}", c.coins);
                if c.potions > 0 {
                    let _ = write!(s, "+{}P", c.potions);
                }
                if c.debt > 0 {
                    let _ = write!(s, "+{}D", c.debt);
                }
                s
            })
            .unwrap_or_else(|| "-".into());
        let types = if d.printed_types.is_empty() {
            format!("{:?}", card.kind())
        } else {
            d.printed_types.join("-")
        };
        let snippet = d.text.replace('\n', " / ");
        let _ = writeln!(text, "  {} ({cost}, {types}, {}): {snippet}", d.name, d.set);
    }
    let value = json!({
        "cards": shown,
        "total": total,
        "more": shown.len() < total,
    });
    (value, text)
}

pub fn render_dealt(dealt: &Dealt) -> (Value, String) {
    let mut text = format!(
        "DEALT (seed {})\n  kingdom: {}",
        dealt.seed,
        dealt.kingdom.join(", ")
    );
    if !dealt.landscapes.is_empty() {
        let _ = write!(text, "\n  landscapes: {}", dealt.landscapes.join(", "));
    }
    let value = serde_json::to_value(dealt).expect("Dealt serializes");
    (value, text)
}

pub fn render_lobby(lobby: &Lobby, banned: &[String], allowed: &[String]) -> (Value, String) {
    let mut text = String::new();
    let _ = writeln!(
        text,
        "LOBBY (online={}, tables={}, house_agents={}, house_models={}, official_accounts={})",
        lobby.online,
        lobby.tables.len(),
        lobby.house.agents.len(),
        lobby.house.models.len(),
        lobby.official.len(),
    );
    if let Some(you) = &lobby.you {
        let _ = writeln!(text, "  you: {} ({:?})", you.user.name, you.user.kind);
    }
    for pool in lobby.card_pools.active() {
        let _ = writeln!(
            text,
            "  pool {} ({}) — {}",
            pool.id,
            pool.name,
            pool.about()
        );
    }
    if !lobby.tables.is_empty() {
        text.push_str("  tables:\n");
        for t in &lobby.tables {
            let _ = writeln!(
                text,
                "    {} host={} ({} seats)",
                t.id,
                t.host,
                t.seats.len()
            );
        }
    }
    if !lobby.house.agents.is_empty() {
        let names: Vec<String> = lobby
            .house
            .agents
            .iter()
            .map(|a| {
                let shown = house_display_name(&lobby.house.models, &a.user.name);
                let model = match shown.eq_ignore_ascii_case(&a.user.name) {
                    true => String::new(),
                    false => format!(" [{shown}]"),
                };
                let cards = match a.excluded.is_empty() {
                    true => String::new(),
                    false => format!("; doesn't play {}", a.excluded.join(", ")),
                };
                let successor = a
                    .superseded_by
                    .as_ref()
                    .map(|id| format!(" [superseded by {id}]"))
                    .unwrap_or_default();
                format!(
                    "{}{model}{successor} ({} playing{cards})",
                    a.user.name, a.playing
                )
            })
            .collect();
        let _ = writeln!(text, "  house agents: {}", names.join(", "));
    }
    if !lobby.bots.is_empty() {
        let bots: Vec<String> = (lobby.bots.iter())
            .map(|b| {
                format!(
                    "{} ({} of {} playing)",
                    b.user.name, b.playing, b.offer.games
                )
            })
            .collect();
        let _ = writeln!(text, "  players' bots: {}", bots.join(", "));
    }
    if !lobby.official.is_empty() {
        text.push_str("  official accounts:\n");
        for o in &lobby.official {
            let state = match (&o.game, o.connected) {
                (Some(g), _) if g.running => {
                    format!("playing {} ({})", g.id, g.players.join(" vs "))
                }
                (_, true) => "connected".into(),
                (_, false) => "offline".into(),
            };
            let _ = writeln!(text, "    {} ({}) — {state}", o.account, o.id);
        }
    }
    if !banned.is_empty() {
        let _ = writeln!(text, "  banned cards: {}", banned.join(", "));
    }
    if !allowed.is_empty() {
        let _ = writeln!(text, "  allowed cards: {}", allowed.join(", "));
    }
    let value = json!({
        "lobby": lobby,
        "banned_cards": banned,
        "allowed_cards": allowed,
    });
    (value, text)
}

pub fn render_my_games(me: &Me, games: &[MyGame]) -> (Value, String) {
    let mut text = format!("MY GAMES for {} ({} games)", me.user.name, games.len());
    for g in games {
        let state = if g.running { "running" } else { "over" };
        let _ = write!(
            text,
            "\n  {} ({state}): seat {} ({}) vs {} [token={}]",
            g.game_id,
            g.seat,
            g.name,
            g.opponents.join(", "),
            g.token
        );
    }
    let value = json!({ "me": me, "games": games });
    (value, text)
}

/// A table's match in one line.
pub fn match_line(m: &MatchSummary) -> String {
    let names: Vec<&str> = m.players.iter().map(|p| p.name.as_str()).collect();
    let [a, b] = m.score;
    let mut line = format!(
        "match {} ({}): {a}-{b}, game {} of {}, {:?}",
        m.id,
        names.join(" v. "),
        m.number,
        m.settings.games,
        m.stage
    );
    if let Some(why) = &m.waiting {
        let _ = write!(line, " ({why})");
    }
    line
}

pub fn render_table_info(table: &TableInfo) -> (Value, String) {
    let mut text = format!(
        "TABLE {} (host {}, rated={}, running={})",
        table.id,
        table.host,
        table.spec.rated && table.pool.is_some(),
        table.game.is_some()
    );
    for (i, s) in table.seats.iter().enumerate() {
        let _ = write!(text, "\n  seat {i}: {:?} (ready={})", s.kind, s.ready);
    }
    if let Some(m) = &table.match_played {
        let _ = write!(text, "\n  {}", match_line(m));
    }
    let value = serde_json::to_value(table).expect("TableInfo serializes");
    (value, text)
}

pub fn render_chat(channel: &str, log: &ChatLog) -> (Value, String) {
    let mut text = format!("CHAT {channel} ({} messages)", log.messages.len());
    for m in &log.messages {
        let _ = write!(text, "\n  #{} [{}]: {}", m.seq, m.from, m.text);
    }
    let value = serde_json::to_value(log).expect("ChatLog serializes");
    (value, text)
}
