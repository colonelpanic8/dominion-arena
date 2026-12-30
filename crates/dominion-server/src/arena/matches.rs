//! Table matches: a set number of games between the two players of a lobby table.
//!
//! Tables live in memory and a match may take hours, so the match is what is kept, and its
//! table is rebuilt from it after a restart. [`Arena::drive_matches`], called every second,
//! moves each match on: it takes in the result of the game that ended and starts the next
//! one when it is due. A game is saved before it is hosted and its id after, and one made
//! just before the server stopped is found again by the match it is tagged with.

use super::db::Db;
use super::tables::{Seat, Start};
use super::{Arena, Error, Ident, Result, bad, conflict};
use crate::hub::{lock, now_ms};
use dominion_engine::GameConfig;
use dominion_protocol::lobby::{TableSpec, UserKind, UserRef};
use dominion_protocol::matches::{
    MatchGame, MatchGameInfo, MatchGameResult, MatchList, MatchQuery, MatchSettings, MatchStage,
    MatchSummary, MatchView,
};
use rand::Rng;
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS matches (
    number INTEGER PRIMARY KEY,
    -- It is under way, or its last game still runs.
    live INTEGER NOT NULL,
    -- Both players' account ids.
    a TEXT NOT NULL,
    b TEXT NOT NULL,
    -- The Match as JSON.
    document TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS matches_live ON matches (live);
CREATE INDEX IF NOT EXISTS matches_a ON matches (a);
CREATE INDEX IF NOT EXISTS matches_b ON matches (b);
";

/// Between one game's end and the next one's start.
const BETWEEN: u64 = 10_000;
/// How long after a restart the next game waits for the players to come back.
const RETURN: u64 = 30_000;
/// How long to wait before trying again to start a game that couldn't be.
const RETRY: u64 = 5_000;
/// A match paused this long is cancelled.
const PAUSED: u64 = 24 * 3600 * 1000;
/// So is one whose next game couldn't be started for this long. An agent allowance
/// comes back the next day.
const STUCK: u64 = 2 * PAUSED;
/// How many matches a list has.
const LISTED: usize = 50;

/// One of the two players: 0 or 1, as the table seats them.
type Player = usize;

fn other(player: Player) -> Player {
    1 - player
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Match {
    id: String,
    table: String,
    /// The account that hosted the table when it started.
    host: String,
    /// The table's rules, for rebuilding it.
    spec: TableSpec,
    admin_rules: bool,
    settings: MatchSettings,
    seats: [Seat; 2],
    /// The players' names, should their accounts be deleted.
    names: [String; 2],
    started: u64,
    /// Who goes first in game 1.
    first: Player,
    /// The latest game's setup, with everything random about it but the shuffles decided.
    #[serde(default)]
    config: Option<GameConfig>,
    #[serde(default)]
    games: Vec<Game>,
    /// When the next game is due.
    next_at: u64,
    #[serde(default)]
    pause: Option<Pause>,
    #[serde(default)]
    conceded: Option<Player>,
    #[serde(default)]
    cancelled: bool,
    #[serde(default)]
    ended: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Pause {
    since: u64,
    why: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Game {
    seed: u64,
    first: Player,
    kingdom: Vec<String>,
    landscapes: Vec<String>,
    /// None until it is hosted.
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    started: u64,
    #[serde(default)]
    result: Option<MatchGameResult>,
}

fn account(seat: &Seat) -> Option<&str> {
    match seat {
        Seat::Player { user, .. } | Seat::Agent { user, .. } => Some(user),
        Seat::Open | Seat::Token(_) => None,
    }
}

impl Match {
    fn account(&self, player: Player) -> &str {
        account(&self.seats[player]).unwrap_or_default()
    }

    /// Which player the person `user` is.
    fn person(&self, user: &str) -> Option<Player> {
        (self.seats.iter()).position(|s| matches!(s, Seat::Player { user: u, .. } if u == user))
    }

    fn stage(&self) -> MatchStage {
        match (self.ended, self.cancelled, &self.pause) {
            (Some(_), true, _) => MatchStage::Cancelled,
            (Some(_), false, _) => MatchStage::Finished,
            (None, _, Some(_)) => MatchStage::Paused,
            (None, _, None) => MatchStage::Playing,
        }
    }

    /// The game under way, or about to be hosted.
    fn current(&self) -> Option<&Game> {
        self.games.last().filter(|g| g.result.is_none())
    }

    fn running_game(&self) -> Option<&str> {
        self.current()?.id.as_deref()
    }

    /// There is still something to do for it.
    fn live(&self) -> bool {
        self.ended.is_none() || self.running_game().is_some()
    }

    fn counting(&self) -> impl Iterator<Item = &MatchGameResult> {
        (self.games.iter())
            .filter_map(|g| g.result.as_ref())
            .filter(|r| !r.voided)
    }

    fn score(&self) -> [f64; 2] {
        self.counting()
            .fold([0.0; 2], |[a, b], r| [a + r.points[0], b + r.points[1]])
    }

    fn winner(&self) -> Option<Player> {
        if let Some(player) = self.conceded {
            return Some(other(player));
        }
        if self.stage() != MatchStage::Finished {
            return None;
        }
        let [a, b] = self.score();
        (a != b).then_some(if a > b { 0 } else { 1 })
    }

    /// Whether its games are over: all of them, or enough when it stops once decided.
    fn decided(&self) -> bool {
        let done = self.games.iter().filter(|g| g.result.is_some()).count() as u32;
        let left = self.settings.games.saturating_sub(done);
        if left == 0 {
            return true;
        }
        let whole = !self.settings.mirrored || done.is_multiple_of(2);
        let [a, b] = self.score();
        self.settings.stop_when_decided && whole && (a - b).abs() > f64::from(left)
    }

    fn end(&mut self, now: u64) {
        self.ended = Some(now);
        self.pause = None;
        self.games.pop_if(|g| g.id.is_none());
    }

    /// What everyone at the table is told once it is over.
    fn verdict(&self) -> String {
        let [a, b] = self.score();
        let (a, b, names) = match self.winner() {
            Some(1) => (b, a, [&self.names[1], &self.names[0]]),
            _ => (a, b, [&self.names[0], &self.names[1]]),
        };
        let score = format!("{}–{}", half(a), half(b));
        match (self.winner(), self.conceded, self.cancelled) {
            (_, _, true) => format!("The match was cancelled at {score}."),
            (_, Some(_), _) => format!("{} conceded the match to {}.", names[1], names[0]),
            (Some(_), ..) => format!("{} won the match against {}, {score}.", names[0], names[1]),
            (None, ..) => format!("The match ended in a draw, {score}."),
        }
    }
}

/// `points` as people write them: 3 or 3½.
fn half(points: f64) -> String {
    let whole = points.trunc();
    match (points > whole, whole > 0.0) {
        (true, true) => format!("{whole}½"),
        (true, false) => "½".into(),
        (false, _) => format!("{whole}"),
    }
}

#[derive(Default)]
pub(super) struct Live(BTreeMap<String, Entry>);

struct Entry {
    game: Match,
    /// What keeps the next game from starting.
    waiting: Option<String>,
    retry_at: u64,
    /// It changed since it was last saved.
    unsaved: bool,
}

impl Entry {
    fn new(game: Match) -> Entry {
        Entry {
            game,
            waiting: None,
            retry_at: 0,
            unsaved: false,
        }
    }
}

fn unknown(id: &str) -> Error {
    Error::NotFound(format!("no match is called {id}"))
}

fn number(id: &str) -> Option<i64> {
    let number = id.strip_prefix('m')?.parse().ok()?;
    (format!("m{number}") == id).then_some(number)
}

fn read(row: &Row<'_>) -> rusqlite::Result<String> {
    row.get(0)
}

fn parsed(document: String) -> Result<Match> {
    serde_json::from_str(&document).map_err(|e| Error::Storage(format!("reading a match: {e}")))
}

impl Db {
    fn next_match(&self) -> Result<String> {
        self.transaction(|tx| {
            let n: i64 = tx.query_row(
                "INSERT INTO sequences (name, value) VALUES ('match', 1) \
                 ON CONFLICT(name) DO UPDATE SET value = value + 1 RETURNING value",
                [],
                |r| r.get(0),
            )?;
            Ok(format!("m{n}"))
        })
    }

    fn save_match(&self, game: &Match) -> Result<()> {
        let document = serde_json::to_string(game).map_err(|e| Error::Storage(e.to_string()))?;
        self.transaction(|tx| {
            tx.execute(
                "INSERT INTO matches (number, live, a, b, document) VALUES (?1,?2,?3,?4,?5) \
                 ON CONFLICT (number) DO UPDATE SET live = excluded.live, \
                 document = excluded.document",
                params![
                    number(&game.id),
                    game.live(),
                    game.account(0),
                    game.account(1),
                    document
                ],
            )?;
            Ok(())
        })
    }

    fn delete_match(&self, id: &str) -> Result<()> {
        self.transaction(|tx| {
            tx.execute("DELETE FROM matches WHERE number = ?1", [number(id)])?;
            Ok(())
        })
    }

    fn kept_match(&self, id: &str) -> Result<Option<Match>> {
        self.read(|conn| {
            conn.query_row(
                "SELECT document FROM matches WHERE number = ?1",
                [number(id)],
                read,
            )
            .optional()
        })?
        .map(parsed)
        .transpose()
    }

    /// Up to `limit` matches, newest first, that every account given plays in.
    fn kept_matches(
        &self,
        [user, vs]: [Option<&str>; 2],
        live: bool,
        limit: usize,
    ) -> Result<Vec<Match>> {
        let documents = self.read(|conn| {
            conn.prepare_cached(
                "SELECT document FROM matches WHERE (?1 IS NULL OR ?1 IN (a, b)) \
                 AND (?2 IS NULL OR ?2 IN (a, b)) AND (live OR NOT ?3) \
                 ORDER BY number DESC LIMIT ?4",
            )?
            .query_map(params![user, vs, live, limit as i64], read)?
            .collect::<rusqlite::Result<Vec<_>>>()
        })?;
        documents.into_iter().map(parsed).collect()
    }

    /// Which game of which match recorded game `id` is, and whether it is voided.
    fn match_of_game(&self, id: &str) -> Result<Option<(MatchGame, bool)>> {
        let record: Option<String> = self.read(|conn| {
            conn.query_row("SELECT record FROM games WHERE id = ?1", [id], read)
                .optional()
        })?;
        let Some(record) = record else {
            return Ok(None);
        };
        let record: dominion_protocol::lobby::GameRecord = serde_json::from_str(&record)
            .map_err(|e| Error::Storage(format!("game {id}'s record: {e}")))?;
        Ok(record.match_game.map(|m| (m, record.voided.is_some())))
    }
}

impl Arena {
    /// The matches that were under way when the server stopped go on from there, at their
    /// tables.
    pub(super) fn restore_matches(&self) -> Result<()> {
        let now = now_ms();
        let mut live = lock(&self.matches);
        for mut game in self.db.kept_matches([None; 2], true, usize::MAX >> 1)? {
            game.next_at = game.next_at.max(now + RETURN);
            for seat in &mut game.seats {
                if let Seat::Player { ready, .. } = seat {
                    *ready = false;
                }
            }
            if game.ended.is_none() {
                let start = Start {
                    table: game.table.clone(),
                    host: game.host.clone(),
                    spec: game.spec.clone(),
                    admin_rules: game.admin_rules,
                    seats: game.seats.to_vec(),
                    banned: BTreeSet::new(),
                    pool: None,
                    rated: false,
                };
                let running = game.running_game().filter(|id| self.hub.holds_table(id));
                let shown = self.match_summary(&game, None);
                self.restore_table(start, running.map(str::to_string), shown);
            }
            live.0.insert(game.id.clone(), Entry::new(game));
        }
        Ok(())
    }

    /// Starts the match a table's rules ask for, with its first game.
    pub(super) fn begin_match(&self, start: &Start) -> Result<()> {
        let settings = start.spec.match_settings.unwrap_or_default();
        let seats: [Seat; 2] = match start.seats.clone().try_into() {
            Ok(seats) => seats,
            Err(_) => return bad("a match is between two players"),
        };
        let mut names = [String::new(), String::new()];
        for (name, seat) in names.iter_mut().zip(&seats) {
            let Some(user) = account(seat).and_then(|id| self.db.user_ref(id)) else {
                return conflict("a match is played by accounts, not by seat tokens");
            };
            *name = user.name;
        }
        let mut live = lock(&self.matches);
        let now = now_ms();
        let mut entry = Entry::new(Match {
            id: self.db.next_match()?,
            table: start.table.clone(),
            host: start.host.clone(),
            spec: start.spec.clone(),
            admin_rules: start.admin_rules,
            settings,
            seats,
            names,
            started: now,
            first: rand::rng().random_range(0..2),
            config: None,
            games: vec![],
            next_at: now,
            pause: None,
            conceded: None,
            cancelled: false,
            ended: None,
        });
        if let Err(e) = self.host_match_game(&mut entry, start, now) {
            self.db.delete_match(&entry.game.id)?;
            return Err(e);
        }
        self.show_match(self.match_summary(&entry.game, None), None);
        live.0.insert(entry.game.id.clone(), entry);
        drop(live);
        self.dispatch();
        Ok(())
    }

    /// Moves every match on as far as it goes at `now`.
    pub fn drive_matches(&self, now: u64) {
        let mut live = lock(&self.matches);
        let mut hosted = false;
        for entry in live.0.values_mut() {
            hosted |= self.drive_match(entry, now);
        }
        live.0.retain(|_, e| e.unsaved || e.game.live());
        drop(live);
        if hosted {
            self.dispatch();
        }
    }

    /// Moves one match on and tells its table what changed. Whether it started a game.
    fn drive_match(&self, entry: &mut Entry, now: u64) -> bool {
        let before = (entry.game.stage(), entry.waiting.clone());
        let (mut moved, mut hosted) = (false, false);
        let saved = match entry.unsaved {
            true => self.save_match(entry),
            false => Ok(()),
        };
        match saved.and_then(|()| self.advance_match(entry, now)) {
            Ok(None) => {}
            Ok(Some(started)) => {
                entry.waiting = None;
                (moved, hosted) = (true, started);
            }
            Err(e) => {
                entry.waiting = Some(e.to_string());
                entry.retry_at = now + RETRY;
            }
        }
        let stage = entry.game.stage();
        if moved || before.1 != entry.waiting {
            let line = match (&entry.game.pause, stage) {
                _ if stage == before.0 => None,
                (Some(pause), _) => Some(format!("The match is paused: {}.", pause.why)),
                (None, MatchStage::Finished | MatchStage::Cancelled) => Some(entry.game.verdict()),
                _ => None,
            };
            let shown = self.match_summary(&entry.game, entry.waiting.clone());
            self.show_match(shown, line.as_deref());
        }
        hosted
    }

    fn save_match(&self, entry: &mut Entry) -> Result<()> {
        entry.unsaved = true;
        self.db.save_match(&entry.game)?;
        entry.unsaved = false;
        Ok(())
    }

    /// Takes one step, saved: whether it started a game, or nothing if there was none to
    /// take.
    fn advance_match(&self, entry: &mut Entry, now: u64) -> Result<Option<bool>> {
        let game = &mut entry.game;
        if let Some(id) = game.running_game().map(str::to_string) {
            if self.hub.holds_table(&id) {
                return Ok(None);
            }
            let first = game.current().map_or(0, |g| g.first);
            match self.match_result(&id, first)? {
                Some(result) => {
                    if let Some(current) = game.games.last_mut() {
                        current.result = Some(result);
                    }
                    game.next_at = now + BETWEEN;
                    if game.ended.is_none() && game.decided() {
                        game.end(now);
                    }
                }
                None => {
                    game.games.pop();
                    if game.ended.is_none() {
                        game.pause = Some(Pause {
                            since: now,
                            why: format!("{id} was stopped without a result, and is played again"),
                        });
                    }
                }
            }
            self.save_match(entry)?;
            return Ok(Some(false));
        }
        if game.ended.is_some() {
            return Ok(None);
        }
        if game.current().is_some()
            && let Some(id) = self.hosted_match_game(&game.id, game.games.len() as u32)
        {
            // Made just before the server stopped.
            if let Some(current) = game.games.last_mut() {
                current.id = Some(id.clone());
                current.started = now;
            }
            self.publish_table_game(&game.table, &game.host, &id, vec![]);
            self.save_match(entry)?;
            return Ok(Some(true));
        }
        let given_up = match &game.pause {
            Some(pause) => now.saturating_sub(pause.since) >= PAUSED,
            None => now.saturating_sub(game.next_at) >= STUCK,
        };
        if given_up {
            game.cancelled = true;
            game.end(now);
            self.save_match(entry)?;
            return Ok(Some(false));
        }
        if game.pause.is_some() || now < game.next_at.max(entry.retry_at) {
            return Ok(None);
        }
        if let Some(name) = self.absent_player(&game.table) {
            game.pause = Some(Pause {
                since: now,
                why: format!("{name} is away"),
            });
            self.save_match(entry)?;
            return Ok(Some(false));
        }
        let start = self.start_next(&game.table)?;
        let hosted = self.host_match_game(entry, &start, now);
        self.started(&start);
        hosted.map(|()| Some(true))
    }

    fn hosted_match_game(&self, id: &str, number: u32) -> Option<String> {
        (self.hub.match_games().into_iter())
            .find(|(_, tag)| tag.id == id && tag.number == number)
            .map(|(game, _)| game)
    }

    /// Hosts the match's next game at its table, which `start` commits to it.
    fn host_match_game(&self, entry: &mut Entry, start: &Start, now: u64) -> Result<()> {
        if entry.game.current().is_none() {
            self.deal_match_game(&mut entry.game, start)?;
            if let Err(e) = self.save_match(entry) {
                entry.game.games.pop();
                return Err(e);
            }
        }
        match self.host_dealt(&entry.game, start) {
            Ok(id) => {
                if let Some(game) = entry.game.games.last_mut() {
                    game.id = Some(id);
                    game.started = now;
                }
                if let Err(e) = self.save_match(entry) {
                    eprintln!("dominion: match {}: {e}", entry.game.id);
                }
                Ok(())
            }
            // The next try deals again, in case it was the cards.
            Err(e) => {
                entry.game.games.pop();
                Err(e)
            }
        }
    }

    /// Adds the next game: the last one's kingdom again if it completes a pair, else one
    /// dealt by the table's rules.
    fn deal_match_game(&self, game: &mut Match, start: &Start) -> Result<()> {
        let played = game.games.len();
        let again = match game.settings.mirrored && played % 2 == 1 {
            true => game.config.take(),
            false => None,
        };
        let config = match again {
            Some(config) => GameConfig {
                seed: rand::rng().random(),
                ..config
            },
            None => {
                let seed = (self.settings.table_seed).map(|s| s.wrapping_add(played as u64));
                (self.deal_start(start, seed)?)
                    .settled()
                    .map_err(|e| Error::Conflict(e.to_string()))?
            }
        };
        let names = |cards: &[dominion_engine::Card]| -> Vec<String> {
            cards.iter().map(|c| c.name().to_string()).collect()
        };
        game.games.push(Game {
            seed: config.seed,
            first: (game.first + played) % 2,
            kingdom: names(&config.kingdom),
            landscapes: names(&config.landscapes),
            id: None,
            started: 0,
            result: None,
        });
        game.config = Some(config);
        Ok(())
    }

    fn host_dealt(&self, game: &Match, start: &Start) -> Result<String> {
        self.check_free(start)?;
        let (Some(dealt), Some(config)) = (game.current(), &game.config) else {
            return conflict("the match has no game to start");
        };
        let tag = MatchGame {
            id: game.id.clone(),
            number: game.games.len() as u32,
            games: game.settings.games,
        };
        let order = [dealt.first, other(dealt.first)];
        self.host_start(start, config.clone(), &order, Some(tag))
    }

    /// How finished game `id`, in which `first` went first, went; nothing if it is gone.
    fn match_result(&self, id: &str, first: Player) -> Result<Option<MatchGameResult>> {
        let Ok((result, meta)) = self.hub.outcome(id) else {
            return Ok(None);
        };
        let Some(result) = result.filter(|r| r.players.len() == 2) else {
            return Err(Error::Conflict(format!("{id} is over without a result")));
        };
        let reason = (meta.ended.clone()).or(result.reason).unwrap_or_default();
        // An agent that never came to play says nothing of who is better.
        let missing = (result.players.iter())
            .any(|p| p.resigned && meta.agents.get(usize::from(p.index)) == Some(&true));
        let mut out = MatchGameResult {
            ended: meta.ended_at.unwrap_or_else(now_ms),
            points: [0.0; 2],
            vp: [0; 2],
            turns: [0; 2],
            voided: meta.voided.is_some() || (missing && reason == "abandoned"),
            reason,
        };
        let tied = result.players[0].rank == result.players[1].rank;
        for p in &result.players {
            let player = if p.index == 0 { first } else { other(first) };
            out.vp[player] = p.vp;
            out.turns[player] = p.turns;
            out.points[player] = match (tied, p.rank) {
                (true, _) => 0.5,
                (false, 1) => 1.0,
                (false, _) => 0.0,
            };
        }
        Ok(Some(out))
    }

    /// Everyone playing is ready: a paused match goes on, and one between games doesn't
    /// wait any longer.
    pub(super) fn resume_match(&self, id: &str) -> Result<()> {
        let now = now_ms();
        let mut live = lock(&self.matches);
        let Some(entry) = live.0.get_mut(id).filter(|e| e.game.ended.is_none()) else {
            return Ok(());
        };
        entry.game.pause = None;
        entry.game.next_at = now;
        entry.retry_at = 0;
        entry.unsaved = true;
        let hosted = self.drive_match(entry, now);
        let waiting = entry.waiting.clone();
        self.show_match(self.match_summary(&entry.game, waiting.clone()), None);
        drop(live);
        if hosted {
            self.dispatch();
        }
        match waiting {
            Some(why) => Err(Error::Conflict(why)),
            None => Ok(()),
        }
    }

    /// Changes match `id`, which is under way, for `who`; the table is told `line`'s words.
    fn change_match(
        &self,
        id: &str,
        change: impl FnOnce(&mut Match) -> Result<()>,
        line: impl FnOnce(&Match) -> String,
    ) -> Result<()> {
        let mut live = lock(&self.matches);
        let Some(entry) = live.0.get_mut(id).filter(|e| e.game.ended.is_none()) else {
            return match self.db.kept_match(id)? {
                Some(_) => conflict(format!("match {id} is over")),
                None => Err(unknown(id)),
            };
        };
        let mut next = entry.game.clone();
        change(&mut next)?;
        self.db.save_match(&next)?;
        entry.game = next;
        entry.unsaved = false;
        entry.waiting = None;
        let line = line(&entry.game);
        self.show_match(self.match_summary(&entry.game, None), Some(&line));
        live.0.retain(|_, e| e.unsaved || e.game.live());
        Ok(())
    }

    /// Whether `who` may end match `game` early: whoever hosts its table, and admins.
    fn runs_match(&self, who: &Ident, game: &Match) -> bool {
        who.user == game.host
            || self
                .table(&game.table)
                .is_ok_and(|t| (self.db.user_ref(&who.user)).is_some_and(|u| u.name == t.host))
            || (!who.agent && self.user(&who.user).is_ok_and(|u| self.is_admin(&u)))
    }

    /// Stops the next game of a match from starting until its players are ready again.
    pub fn pause_match(&self, who: &Ident, id: &str) -> Result<MatchView> {
        let name = self.user(&who.user)?.name;
        self.change_match(
            id,
            |game| {
                if game.person(&who.user).is_none() && game.host != who.user {
                    return Err(Error::Forbidden("only its players pause a match".into()));
                }
                if game.current().is_some() {
                    return conflict("a match is paused between its games");
                }
                if game.pause.is_none() {
                    game.pause = Some(Pause {
                        since: now_ms(),
                        why: format!("{name} paused it"),
                    });
                }
                Ok(())
            },
            |_| format!("{name} paused the match."),
        )?;
        self.match_view(id)
    }

    /// `who` gives a match up, and with it the game of it they are playing.
    pub fn concede_match(&self, who: &Ident, id: &str) -> Result<MatchView> {
        let mut playing = None;
        self.change_match(
            id,
            |game| {
                let Some(player) = game.person(&who.user) else {
                    return Err(Error::Forbidden("only its players concede a match".into()));
                };
                playing = game.running_game().map(str::to_string);
                game.conceded = Some(player);
                game.end(now_ms());
                Ok(())
            },
            Match::verdict,
        )?;
        if let Some(game) = playing {
            self.hub.resign_account(&game, &who.user)?;
        }
        self.match_view(id)
    }

    /// Ends a match with no winner. A game under way is played on by itself.
    pub fn cancel_match(&self, who: &Ident, id: &str) -> Result<MatchView> {
        self.change_match(
            id,
            |game| {
                if !self.runs_match(who, game) {
                    return Err(Error::Forbidden(
                        "only the table's host cancels its match".into(),
                    ));
                }
                game.cancelled = true;
                game.end(now_ms());
                Ok(())
            },
            Match::verdict,
        )?;
        self.match_view(id)
    }

    /// Games voided or rated again count, or don't, in the matches they are of.
    pub(super) fn revise_matches(&self, games: &[String]) {
        for id in games {
            if let Err(e) = self.revise_match(id) {
                eprintln!("dominion: the match of {id}: {e}");
            }
        }
    }

    fn revise_match(&self, id: &str) -> Result<()> {
        let Some((tag, voided)) = self.db.match_of_game(id)? else {
            return Ok(());
        };
        let revise = |game: &mut Match| {
            let played = (game.games.iter_mut()).find(|g| g.id.as_deref() == Some(id));
            if let Some(result) = played.and_then(|g| g.result.as_mut()) {
                result.voided = voided;
            }
        };
        let mut live = lock(&self.matches);
        let game = match live.0.get_mut(&tag.id) {
            Some(entry) => {
                revise(&mut entry.game);
                self.save_match(entry)?;
                entry.game.clone()
            }
            None => {
                let Some(mut game) = self.db.kept_match(&tag.id)? else {
                    return Ok(());
                };
                revise(&mut game);
                self.db.save_match(&game)?;
                game
            }
        };
        let waiting = live.0.get(&tag.id).and_then(|e| e.waiting.clone());
        self.show_match(self.match_summary(&game, waiting), None);
        Ok(())
    }

    fn match_summary(&self, game: &Match, waiting: Option<String>) -> MatchSummary {
        let name = |id: &str| self.db.user_ref(id).map(|u| u.name);
        let stage = game.stage();
        let running = game.running_game();
        let between = stage.running() && running.is_none();
        let waiting = waiting.or(game.pause.as_ref().map(|p| p.why.clone()));
        MatchSummary {
            id: game.id.clone(),
            table: game.table.clone(),
            host: name(&game.host).unwrap_or_default(),
            players: [0, 1]
                .map(|p| {
                    let gone = || UserRef {
                        name: game.names[p].clone(),
                        kind: UserKind::Guest,
                        rating: None,
                        pools: vec![],
                        owner: None,
                        avatar: None,
                    };
                    self.db.user_ref(game.account(p)).unwrap_or_else(gone)
                })
                .to_vec(),
            settings: game.settings,
            stage,
            score: game.score(),
            counted: game.counting().count() as u32,
            number: match between && game.current().is_none() {
                true => game.games.len() as u32 + 1,
                false => game.games.len() as u32,
            },
            game: running.map(str::to_string),
            winner: game.winner().map(|p| p as u8),
            conceded: game.conceded.map(|p| p as u8),
            next_at: (between && waiting.is_none()).then_some(game.next_at),
            waiting,
            started: game.started,
            ended: game.ended,
            now: now_ms(),
        }
    }

    /// A match with every game of it.
    pub fn match_view(&self, id: &str) -> Result<MatchView> {
        let live = lock(&self.matches);
        let (game, waiting) = match live.0.get(id) {
            Some(entry) => (entry.game.clone(), entry.waiting.clone()),
            None => (self.db.kept_match(id)?.ok_or_else(|| unknown(id))?, None),
        };
        drop(live);
        let games = (game.games.iter().enumerate())
            .filter_map(|(i, g)| {
                Some(MatchGameInfo {
                    number: i as u32 + 1,
                    game: g.id.clone()?,
                    first: g.first as u8,
                    kingdom: g.kingdom.clone(),
                    landscapes: g.landscapes.clone(),
                    started: g.started,
                    result: g.result.clone(),
                })
            })
            .collect();
        Ok(MatchView {
            summary: self.match_summary(&game, waiting),
            games,
        })
    }

    /// Matches, newest first.
    pub fn matches(&self, q: &MatchQuery) -> Result<MatchList> {
        let account = |name: &Option<String>| -> Result<Option<String>> {
            Ok(match name {
                Some(name) => Some(self.account_id(name)?.0),
                None => None,
            })
        };
        let (user, vs) = (account(&q.user)?, account(&q.vs)?);
        let live = lock(&self.matches);
        let waiting: BTreeMap<String, Option<String>> = (live.0.iter())
            .map(|(id, e)| (id.clone(), e.waiting.clone()))
            .collect();
        let of = [user.as_deref(), vs.as_deref()];
        let games = self.db.kept_matches(of, q.running, LISTED)?;
        drop(live);
        Ok(MatchList {
            matches: (games.iter())
                .filter(|g| !q.running || g.ended.is_none())
                .map(|g| self.match_summary(g, waiting.get(&g.id).cloned().flatten()))
                .collect(),
        })
    }
}
