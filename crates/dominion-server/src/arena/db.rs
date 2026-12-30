//! Accounts, sessions and finished games' records: a SQLite database beside the games
//! (`dominion.sqlite` in the state directory), or in memory for a server that keeps
//! nothing. Every change is one transaction.

use super::pool::Standings;
use super::{Error, Login, Result, User};
use crate::hub::lock;
use crate::rating::Rating;
use dominion_protocol::lobby::{
    GameRecord, Pool, Ranked, RatingInfo, Source, UserKind, UserRef, Venue,
};
use dominion_protocol::transcript::UsageLedger;
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, Row, Transaction, params};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

pub(super) const FILE: &str = "dominion.sqlite";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS sequences (name TEXT PRIMARY KEY, value INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS users (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    -- Lowercased: a name is one account's whatever its case.
    name_key TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN ('registered', 'guest', 'bot')),
    -- An argon2 hash in PHC form, of a registered account.
    password TEXT,
    -- A bot's owner; none for the server's own agents.
    owner INTEGER REFERENCES users (id) ON DELETE CASCADE,
    -- The SHA-256 of a bot's API key.
    api_key TEXT UNIQUE,
    created INTEGER NOT NULL,
    rating REAL NOT NULL,
    deviation REAL NOT NULL,
    volatility REAL NOT NULL,
    rated_at INTEGER NOT NULL,
    rated_games INTEGER NOT NULL DEFAULT 0,
    games INTEGER NOT NULL DEFAULT 0,
    wins INTEGER NOT NULL DEFAULT 0,
    rated_wins INTEGER NOT NULL DEFAULT 0,
    -- Rated games everyone tied for first in.
    rated_ties INTEGER NOT NULL DEFAULT 0,
    -- Their own Banned cards list as a JSON array, once they have set one.
    banned_cards TEXT,
    -- The only cards dealt to them at random, as a JSON array; none: every card.
    allowed_cards TEXT
);
-- Ratings in every card pool but Wide, whose are in `users`.
CREATE TABLE IF NOT EXISTS pool_ratings (
    user INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    pool TEXT NOT NULL,
    rating REAL NOT NULL,
    deviation REAL NOT NULL,
    volatility REAL NOT NULL,
    rated_at INTEGER NOT NULL,
    games INTEGER NOT NULL,
    wins INTEGER NOT NULL,
    ties INTEGER NOT NULL,
    PRIMARY KEY (user, pool)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS pool_ratings_rating ON pool_ratings (pool, rating DESC);
-- The pools the games were last sorted into (`pool::definition`), in one row.
CREATE TABLE IF NOT EXISTS pools (definition TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS users_owner ON users (owner);
CREATE INDEX IF NOT EXISTS users_rating ON users (rating DESC) WHERE rated_games > 0;
CREATE TABLE IF NOT EXISTS rating_seeds (
    user INTEGER PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    rating REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS sessions (
    -- The SHA-256 of the session's token.
    token TEXT PRIMARY KEY,
    user INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created INTEGER NOT NULL,
    -- When it was last used, kept to the day.
    seen INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS sessions_user ON sessions (user);
CREATE TABLE IF NOT EXISTS games (
    id TEXT PRIMARY KEY,
    -- The number in the id.
    number INTEGER NOT NULL,
    ended INTEGER NOT NULL,
    -- The GameRecord as JSON.
    record TEXT NOT NULL,
    -- Where it was played: `arena` or `official` (dominion.games).
    venue TEXT NOT NULL DEFAULT 'arena'
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS games_ended ON games (ended DESC);
CREATE TABLE IF NOT EXISTS agent_transcript (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    game TEXT NOT NULL,
    seat INTEGER NOT NULL,
    agent TEXT NOT NULL,
    attempt TEXT NOT NULL,
    offset INTEGER NOT NULL,
    activity TEXT NOT NULL,
    UNIQUE (game, seat, attempt, offset)
);
CREATE INDEX IF NOT EXISTS agent_transcript_game ON agent_transcript (game, sequence);
CREATE INDEX IF NOT EXISTS agent_transcript_usage ON agent_transcript (game, sequence)
    WHERE json_type(activity, '$.usage') = 'object';
CREATE INDEX IF NOT EXISTS agent_transcript_batch ON agent_transcript (game, sequence)
    WHERE json_type(activity, '$.batch') = 'object';
-- An account's picture: a small image its owner uploaded, PNG, JPEG or WebP.
CREATE TABLE IF NOT EXISTS avatars (
    user INTEGER PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    type TEXT NOT NULL,
    image BLOB NOT NULL,
    -- When it was set (ms): its URL changes with it.
    updated INTEGER NOT NULL
);
-- Invite codes admins make: each lets `uses` accounts register.
CREATE TABLE IF NOT EXISTS invites (
    code TEXT PRIMARY KEY,
    creator INTEGER REFERENCES users (id) ON DELETE SET NULL,
    created INTEGER NOT NULL,
    expires INTEGER,
    uses INTEGER NOT NULL,
    used INTEGER NOT NULL DEFAULT 0,
    note TEXT
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS invite_uses (
    code TEXT NOT NULL REFERENCES invites (code) ON DELETE CASCADE,
    user INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    PRIMARY KEY (code, user)
) WITHOUT ROWID;
-- The accounts that played each game. They outlive a guest's account.
CREATE TABLE IF NOT EXISTS game_players (
    user INTEGER NOT NULL,
    ended INTEGER NOT NULL,
    game TEXT NOT NULL REFERENCES games (id) ON DELETE CASCADE,
    PRIMARY KEY (user, ended, game)
) WITHOUT ROWID;
-- Per-game activity extracted from engine logs for advanced stats.
CREATE TABLE IF NOT EXISTS game_stats (
    game TEXT PRIMARY KEY REFERENCES games (id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    stats TEXT NOT NULL
) WITHOUT ROWID;
-- The model each of the server's agents plays, fixed when it is first offered.
CREATE TABLE IF NOT EXISTS house_models (
    user INTEGER PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    program TEXT NOT NULL,
    model TEXT NOT NULL,
    effort TEXT
);
";

fn venue_name(venue: Venue) -> &'static str {
    match venue {
        Venue::Arena => "arena",
        Venue::Official => "official",
    }
}

/// Gives a database from before `games.venue` the column, read from each record.
fn add_venues(conn: &Connection) -> rusqlite::Result<()> {
    let has = conn
        .prepare("SELECT 1 FROM pragma_table_info('games') WHERE name = 'venue'")?
        .exists([])?;
    if has {
        return Ok(());
    }
    conn.execute_batch("ALTER TABLE games ADD COLUMN venue TEXT NOT NULL DEFAULT 'arena'")?;
    let official: Vec<String> = {
        let mut query = conn.prepare("SELECT id, record FROM games")?;
        let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut ids = vec![];
        for row in rows {
            let (id, record) = row?;
            let record = serde_json::from_str::<GameRecord>(&record);
            if record.is_ok_and(|r| r.source == Source::Official) {
                ids.push(id);
            }
        }
        ids
    };
    for id in official {
        conn.execute("UPDATE games SET venue = 'official' WHERE id = ?1", [id])?;
    }
    Ok(())
}

/// Gives a database from before `users.rated_wins` the column, counted from the records
/// of its rated games.
fn add_rated_wins(conn: &Connection) -> rusqlite::Result<()> {
    let has = conn
        .prepare("SELECT 1 FROM pragma_table_info('users') WHERE name = 'rated_wins'")?
        .exists([])?;
    if has {
        return Ok(());
    }
    conn.execute_batch("ALTER TABLE users ADD COLUMN rated_wins INTEGER NOT NULL DEFAULT 0")?;
    let mut wins: HashMap<i64, u32> = HashMap::new();
    {
        let mut query = conn.prepare(
            "SELECT u.id, lower(u.name), g.record FROM game_players p \
             JOIN users u ON u.id = p.user JOIN games g ON g.id = p.game \
             WHERE g.venue = 'arena'",
        )?;
        let rows = query.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (user, name, record) = row?;
            let Ok(record) = serde_json::from_str::<GameRecord>(&record) else {
                continue;
            };
            if record.rated && rated_win(&record, &name) {
                *wins.entry(user).or_default() += 1;
            }
        }
    }
    for (user, n) in wins {
        conn.execute(
            "UPDATE users SET rated_wins = ?2 WHERE id = ?1",
            params![user, n],
        )?;
    }
    Ok(())
}

/// Gives a database from before `users.rated_ties` the column, counted from the records
/// of its rated games.
fn add_rated_ties(conn: &Connection) -> rusqlite::Result<()> {
    let has = conn
        .prepare("SELECT 1 FROM pragma_table_info('users') WHERE name = 'rated_ties'")?
        .exists([])?;
    if has {
        return Ok(());
    }
    conn.execute_batch("ALTER TABLE users ADD COLUMN rated_ties INTEGER NOT NULL DEFAULT 0")?;
    let mut ties: HashMap<i64, u32> = HashMap::new();
    {
        let mut query = conn.prepare(
            "SELECT p.user, g.record FROM game_players p JOIN games g ON g.id = p.game \
             WHERE g.venue = 'arena'",
        )?;
        let rows = query.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (user, record) = row?;
            let Ok(record) = serde_json::from_str::<GameRecord>(&record) else {
                continue;
            };
            if record.rated && record.players.iter().all(|p| p.rank == 1) {
                *ties.entry(user).or_default() += 1;
            }
        }
    }
    for (user, n) in ties {
        conn.execute(
            "UPDATE users SET rated_ties = ?2 WHERE id = ?1",
            params![user, n],
        )?;
    }
    Ok(())
}

/// Gives a database from before `users.allowed_cards` the column.
fn add_allowed_cards(conn: &Connection) -> rusqlite::Result<()> {
    let has = conn
        .prepare("SELECT 1 FROM pragma_table_info('users') WHERE name = 'allowed_cards'")?
        .exists([])?;
    if !has {
        conn.execute_batch("ALTER TABLE users ADD COLUMN allowed_cards TEXT")?;
    }
    Ok(())
}

/// Moves the ratings of the Limited leaderboard there was before card pools out of `users`.
fn move_limited_ratings(conn: &Connection) -> rusqlite::Result<()> {
    let has = conn
        .prepare("SELECT 1 FROM pragma_table_info('users') WHERE name = 'limited_rating'")?
        .exists([])?;
    if !has {
        return Ok(());
    }
    conn.execute_batch(
        "BEGIN;
         INSERT INTO pool_ratings
             SELECT id, 'limited', limited_rating, limited_deviation, limited_volatility,
                    limited_at, limited_games, limited_wins, limited_ties
             FROM users WHERE limited_games > 0;
         DROP INDEX IF EXISTS users_limited;
         ALTER TABLE users DROP COLUMN limited_rating;
         ALTER TABLE users DROP COLUMN limited_deviation;
         ALTER TABLE users DROP COLUMN limited_volatility;
         ALTER TABLE users DROP COLUMN limited_at;
         ALTER TABLE users DROP COLUMN limited_games;
         ALTER TABLE users DROP COLUMN limited_wins;
         ALTER TABLE users DROP COLUMN limited_ties;
         COMMIT;",
    )
}

/// An account's standing in a card pool.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Standing {
    pub rating: Rating,
    /// Rated games, and those won and tied by everyone.
    pub games: u32,
    pub wins: u32,
    pub ties: u32,
}

/// Reads a rating, deviation, volatility, when it changed, games, wins and ties from `at`
/// on.
fn read_standing(row: &Row<'_>, at: usize) -> rusqlite::Result<Standing> {
    Ok(Standing {
        rating: Rating {
            rating: row.get(at)?,
            deviation: row.get(at + 1)?,
            volatility: row.get(at + 2)?,
            at: row.get::<_, i64>(at + 3)? as u64,
        },
        games: row.get(at + 4)?,
        wins: row.get(at + 5)?,
        ties: row.get(at + 6)?,
    })
}

/// Account row `user`'s standings: `wide`, and those kept apart.
fn standings(conn: &Connection, user: i64, wide: Standing) -> rusqlite::Result<Standings> {
    let mut query = conn.prepare_cached(
        "SELECT pool, rating, deviation, volatility, rated_at, games, wins, ties \
         FROM pool_ratings WHERE user = ?1",
    )?;
    let rows = query.query_map([user], |r| Ok((r.get(0)?, read_standing(r, 1)?)))?;
    let mut all: Standings = rows.collect::<rusqlite::Result<_>>()?;
    all.insert(Pool::Wide.slug(), wide);
    Ok(all)
}

/// Whether the account called `name` (lowercased) won `record`: placed first, with
/// someone placed lower.
fn rated_win(record: &GameRecord, name: &str) -> bool {
    let seat = (record.players.iter())
        .find(|p| p.user.as_deref().unwrap_or(&p.name).to_lowercase() == name);
    let won = record.players.iter().any(|p| p.rank != 1);
    won && seat.is_some_and(|p| p.rank == 1)
}

/// Kept in the file (`PRAGMA user_version`), for the day the schema changes.
const SCHEMA_VERSION: i32 = 15;

const USER: &str = "id, name, kind, password, owner, api_key, games, wins, banned_cards, \
                    allowed_cards, rating, deviation, volatility, rated_at, rated_games, \
                    rated_wins, rated_ties";

/// When account `id`'s picture was set, if it has one.
fn avatar_set(conn: &Connection, id: &str) -> rusqlite::Result<Option<u64>> {
    let mut query = conn.prepare_cached("SELECT updated FROM avatars WHERE user = ?1")?;
    query
        .query_row([row_of(id)], |r| r.get::<_, i64>(0))
        .optional()
        .map(|t| t.map(|t| t as u64))
}

pub(super) fn id_of(row: i64) -> String {
    format!("u{row}")
}

/// The row of account `id` (`u<row>`); no row has -1.
pub(super) fn row_of(id: &str) -> i64 {
    let row = id.strip_prefix('u').and_then(|n| n.parse().ok());
    row.unwrap_or(-1)
}

fn kind_name(kind: UserKind) -> &'static str {
    match kind {
        UserKind::Registered => "registered",
        UserKind::Guest => "guest",
        UserKind::Bot => "bot",
    }
}

fn read_user(conn: &Connection, row: &Row<'_>) -> rusqlite::Result<User> {
    let kind: String = row.get(2)?;
    let login = match kind.as_str() {
        "registered" => Login::Password(row.get::<_, Option<String>>(3)?.unwrap_or_default()),
        "bot" => match row.get::<_, Option<i64>>(4)? {
            Some(owner) => Login::Bot {
                owner: id_of(owner),
                key: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
            },
            None => Login::House,
        },
        _ => Login::Guest,
    };
    let banned: Option<String> = row.get(8)?;
    Ok(User {
        id: id_of(row.get(0)?),
        name: row.get(1)?,
        login,
        standings: standings(conn, row.get(0)?, read_standing(row, 10)?)?,
        games: row.get(6)?,
        wins: row.get(7)?,
        banned_cards: banned.and_then(|b| serde_json::from_str(&b).ok()),
        allowed_cards: (row.get::<_, Option<String>>(9)?)
            .and_then(|a| serde_json::from_str(&a).ok())
            .unwrap_or_default(),
    })
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        Error::Storage(e.to_string())
    }
}

fn taken(e: rusqlite::Error, name: &str) -> Error {
    match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::ConstraintViolation => {
            Error::Conflict(format!("the name {name} is taken"))
        }
        e => e.into(),
    }
}

/// How one player of a finished game is counted.
pub(super) struct Tally<'a> {
    pub user: &'a str,
    pub win: bool,
    /// Everyone tied for first.
    pub tie: bool,
    /// The pool of a rated game, and their rating in it after.
    pub rating: Option<(Pool, Rating)>,
}

/// How long to wait for another program that holds the file.
const BUSY: std::time::Duration = std::time::Duration::from_secs(5);
/// The most read connections kept open between reads.
const IDLE_READERS: usize = 8;

/// Read-only connections to the file. In WAL mode they never wait for a writer, which
/// holds `Db::conn` until its commit is on the disk.
struct Readers {
    path: PathBuf,
    idle: Mutex<Vec<Connection>>,
}

/// A connection to read with: one of `Readers`, or in memory the only one there is.
enum Reader<'a> {
    Own(Option<Connection>, &'a Readers),
    Shared(MutexGuard<'a, Connection>),
}

impl std::ops::Deref for Reader<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        match self {
            Reader::Own(conn, _) => conn.as_ref().expect("held until dropped"),
            Reader::Shared(conn) => conn,
        }
    }
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        if let Reader::Own(conn, readers) = self {
            let mut idle = lock(&readers.idle);
            if idle.len() < IDLE_READERS {
                idle.extend(conn.take());
            }
        }
    }
}

/// What games' transcripts say was used, by game: its rows lie far apart in a large table.
#[derive(Default)]
struct Ledgers {
    kept: HashMap<String, Arc<UsageLedger>>,
    /// How often each game gained usage, so that a read begun before isn't kept after.
    gained: HashMap<String, u64>,
}

pub(super) struct Db {
    has_usage: AtomicBool,
    /// The one connection that writes.
    conn: Mutex<Connection>,
    /// None in memory.
    readers: Option<Readers>,
    ledgers: Mutex<Ledgers>,
    /// Accounts as others see them, by id: cleared whenever an account changes.
    refs: Mutex<HashMap<String, Option<UserRef>>>,
}

fn user(conn: &Connection, id: &str) -> rusqlite::Result<Option<User>> {
    let sql = format!("SELECT {USER} FROM users WHERE id = ?1");
    let mut query = conn.prepare_cached(&sql)?;
    query
        .query_row([row_of(id)], |r| read_user(conn, r))
        .optional()
}

fn records(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> rusqlite::Result<Vec<GameRecord>> {
    let mut query = conn.prepare_cached(sql)?;
    let rows = query.query_map(params, |row| row.get::<_, String>(0))?;
    let mut out = vec![];
    for row in rows {
        if let Ok(record) = serde_json::from_str(&row?) {
            out.push(record);
        }
    }
    Ok(out)
}

/// Counts one use of invite code `code` by account row `user`, if it has a use left and
/// hasn't expired.
fn claim_invite(conn: &Connection, code: &str, user: i64, now: u64) -> Result<()> {
    let claimed = conn.execute(
        "UPDATE invites SET used = used + 1 \
         WHERE code = ?1 AND used < uses AND (expires IS NULL OR expires > ?2)",
        params![code, now as i64],
    )?;
    if claimed == 0 {
        return Err(Error::Forbidden(
            "that invite code is unknown, used up or expired".into(),
        ));
    }
    conn.execute(
        "INSERT INTO invite_uses (code, user, at) VALUES (?1, ?2, ?3)",
        params![code, user, now as i64],
    )?;
    Ok(())
}

/// What one of the server's agents plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct HouseModelPin {
    pub program: String,
    pub model: String,
    pub effort: Option<String>,
}

/// An invite code as the database has it.
pub(super) struct InviteRow {
    pub code: String,
    /// The maker's account id.
    pub creator: Option<String>,
    pub created: u64,
    pub expires: Option<u64>,
    pub uses: u32,
    /// The ids of the accounts that registered with it.
    pub users: Vec<String>,
    pub note: Option<String>,
}

impl Db {
    /// The database in `dir`, made if it isn't there; in memory without one.
    pub fn open(dir: Option<&Path>) -> Result<Db> {
        let conn = match dir {
            Some(dir) => {
                let path = dir.join(FILE);
                // It holds password hashes: its owner's alone from the start.
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create(true).truncate(false);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                options
                    .open(&path)
                    .map_err(|e| Error::Storage(format!("{}: {e}", path.display())))?;
                let conn = Connection::open(&path)?;
                conn.pragma_update(None, "journal_mode", "WAL")?;
                conn
            }
            None => Connection::open_in_memory()?,
        };
        conn.pragma_update(None, "foreign_keys", true)?;
        // Someone looking into the file with another program holds it only briefly.
        conn.busy_timeout(BUSY)?;
        conn.execute_batch(SCHEMA)?;
        conn.execute_batch(super::series::SCHEMA)?;
        conn.execute_batch(super::matches::SCHEMA)?;
        if !conn
            .prepare("SELECT 1 FROM pragma_table_info('series') WHERE name = 'weight'")?
            .exists([])?
        {
            conn.execute_batch("ALTER TABLE series ADD COLUMN weight REAL NOT NULL DEFAULT 1")?;
        }
        add_venues(&conn)?;
        add_rated_wins(&conn)?;
        add_rated_ties(&conn)?;
        add_allowed_cards(&conn)?;
        move_limited_ratings(&conn)?;
        conn.execute_batch("CREATE INDEX IF NOT EXISTS games_venue ON games (venue, ended DESC)")?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        let mut has_usage = false;
        for field in ["usage", "batch"] {
            has_usage |= conn
                .prepare(&format!(
                    "SELECT 1 FROM agent_transcript WHERE json_type(activity, '$.{field}') = 'object'"
                ))?
                .exists([])?;
        }
        Ok(Db {
            has_usage: AtomicBool::new(has_usage),
            conn: Mutex::new(conn),
            readers: dir.map(|dir| Readers {
                path: dir.join(FILE),
                idle: Mutex::default(),
            }),
            ledgers: Mutex::default(),
            refs: Mutex::default(),
        })
    }

    /// A connection that sees every change committed so far. Drop it before locking `conn`,
    /// which it holds in memory.
    fn reader(&self) -> Result<Reader<'_>> {
        let Some(readers) = &self.readers else {
            return Ok(Reader::Shared(lock(&self.conn)));
        };
        let idle = lock(&readers.idle).pop();
        let conn = match idle {
            Some(conn) => conn,
            None => {
                let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
                let conn = Connection::open_with_flags(&readers.path, flags)?;
                conn.busy_timeout(BUSY)?;
                conn
            }
        };
        Ok(Reader::Own(Some(conn), readers))
    }

    /// Adds `activity` to `game`'s transcript in order, all of it or none; an entry
    /// already there (a retry) is left as it is. Returns whether a finished game gained usage.
    pub fn append_transcript(
        &self,
        game: &str,
        seat: u8,
        agent: &str,
        activity: &[dominion_protocol::transcript::TranscriptInput],
    ) -> Result<bool> {
        let mut conn = lock(&self.conn);
        let tx = conn.transaction()?;
        let mut added_usage = false;
        {
            let mut insert = tx.prepare_cached("INSERT OR IGNORE INTO agent_transcript (game,seat,agent,attempt,offset,activity) VALUES (?1,?2,?3,?4,?5,?6)")?;
            for entry in activity {
                let text =
                    serde_json::to_string(entry).map_err(|e| Error::Storage(e.to_string()))?;
                let inserted = insert.execute(params![
                    game,
                    seat,
                    agent,
                    entry.attempt,
                    entry.offset,
                    text
                ])?;
                added_usage |= inserted > 0 && (!entry.usage.is_empty() || entry.batch.is_some());
            }
        }
        let late = added_usage && recorded(&tx, game)?;
        tx.commit()?;
        if added_usage {
            self.has_usage.store(true, Ordering::Release);
            let mut ledgers = lock(&self.ledgers);
            ledgers.kept.remove(game);
            *ledgers.gained.entry(game.to_string()).or_default() += 1;
        }
        Ok(late)
    }

    pub fn has_usage(&self) -> bool {
        self.has_usage.load(Ordering::Acquire)
    }

    pub fn game_usage(
        &self,
        game: &str,
        prices: &crate::usage::Prices,
    ) -> Result<Vec<dominion_protocol::transcript::SeatUsage>> {
        let ledger = self.ledger(game)?;
        Ok(ledger.summaries_with(|s| prices.breakdown(s)))
    }

    fn ledger(&self, game: &str) -> Result<Arc<UsageLedger>> {
        let gained = {
            let ledgers = lock(&self.ledgers);
            if let Some(kept) = ledgers.kept.get(game) {
                return Ok(kept.clone());
            }
            ledgers.gained.get(game).copied()
        };
        let ledger = Arc::new(self.read_ledger(game)?);
        let mut ledgers = lock(&self.ledgers);
        if ledgers.gained.get(game).copied() == gained {
            ledgers.kept.insert(game.to_string(), ledger.clone());
        }
        Ok(ledger)
    }

    /// The partial indexes visit only entries carrying usage, including backfilled rows,
    /// or a batch's outcome.
    fn read_ledger(&self, game: &str) -> Result<UsageLedger> {
        use dominion_protocol::transcript::TranscriptInput;
        let entries = {
            let conn = self.reader()?;
            let mut entries = vec![];
            for field in ["usage", "batch"] {
                let mut query = conn.prepare_cached(&format!(
                    "SELECT seat, activity FROM agent_transcript
                    WHERE game=?1 AND json_type(activity, '$.{field}') = 'object' ORDER BY sequence"
                ))?;
                let rows = query
                    .query_map([game], |r| Ok((r.get::<_, u8>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                entries.extend(rows.into_iter().map(|(seat, text)| (field, seat, text)));
            }
            entries
        };
        let mut ledger = UsageLedger::default();
        for (field, seat, text) in entries {
            let entry: TranscriptInput =
                serde_json::from_str(&text).map_err(|e| Error::Storage(e.to_string()))?;
            match (field, entry.batch) {
                ("batch", Some(batch)) => ledger.add_batch(seat, &batch),
                ("batch", None) => {}
                _ => ledger.add(seat, &entry.attempt, entry.kind, entry.offset, entry.usage),
            }
        }
        Ok(ledger)
    }

    /// A page of `game`'s transcript after `after`; with `notes`, only the entries its
    /// notes are worked out from (`TranscriptKind::FOR_NOTES`).
    pub fn transcript(
        &self,
        game: &str,
        after: u64,
        notes: bool,
    ) -> Result<dominion_protocol::transcript::TranscriptPage> {
        use dominion_protocol::transcript::{TranscriptEntry, TranscriptKind, TranscriptPage};
        let conn = self.reader()?;
        let high_water: Option<u64> = if notes {
            conn.prepare_cached("SELECT MAX(sequence) FROM agent_transcript WHERE game=?1")?
                .query_row([game], |row| row.get(0))?
        } else {
            None
        };
        let kinds = if notes {
            let kinds: Vec<String> = (TranscriptKind::FOR_NOTES.iter())
                .map(|k| serde_json::to_string(k).map(|k| k.replace('"', "'")))
                .collect::<std::result::Result<_, _>>()
                .map_err(|e| Error::Storage(e.to_string()))?;
            format!(
                " AND (json_extract(activity,'$.kind') IN ({}) OR
                 (json_extract(activity,'$.kind') IN ('result','observation') AND
                  (instr(activity,'Opening analyst (initial kingdom): ') > 0 OR instr(activity,'Strategy analyst (turn ') > 0)))",
                kinds.join(",")
            )
        } else {
            String::new()
        };
        let mut query = conn.prepare_cached(&format!("SELECT sequence,seat,agent,activity FROM agent_transcript WHERE game=?1 AND sequence>?2{kinds} ORDER BY sequence LIMIT 201"))?;
        let rows = query.query_map(params![game, after.min(i64::MAX as u64)], |r| {
            Ok((
                r.get::<_, u64>(0)?,
                r.get::<_, u8>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut entries = vec![];
        for row in rows {
            let (sequence, seat, agent, activity) = row?;
            let activity =
                serde_json::from_str(&activity).map_err(|e| Error::Storage(e.to_string()))?;
            entries.push(TranscriptEntry {
                sequence,
                seat,
                agent,
                activity,
            });
        }
        let more = entries.len() > 200;
        entries.truncate(200);
        let next = entries.last().map_or(after, |e| e.sequence);
        let next = if more {
            next
        } else {
            next.max(high_water.unwrap_or(after))
        };
        Ok(TranscriptPage {
            entries,
            next,
            more,
        })
    }

    fn changed(&self) {
        lock(&self.refs).clear();
    }

    pub fn user(&self, id: &str) -> Result<Option<User>> {
        let conn = self.reader()?;
        Ok(user(&conn, id)?)
    }

    pub fn user_by_name(&self, name: &str) -> Result<Option<User>> {
        let conn = self.reader()?;
        let sql = format!("SELECT {USER} FROM users WHERE name_key = ?1");
        let mut query = conn.prepare_cached(&sql)?;
        let key = name.trim().to_lowercase();
        Ok(query.query_row([key], |r| read_user(&conn, r)).optional()?)
    }

    /// Account `id` as others see it.
    pub fn user_ref(&self, id: &str) -> Option<UserRef> {
        // Held while reading, so that a change made meanwhile clears what is put here.
        let mut refs = lock(&self.refs);
        if let Some(known) = refs.get(id) {
            return known.clone();
        }
        let conn = self.reader().ok()?;
        let found = user(&conn, id).ok().flatten().map(|u| {
            let owner = u.owner().and_then(|o| user(&conn, o).ok().flatten());
            UserRef {
                kind: u.kind(),
                rating: u.rounded(Pool::Wide),
                pools: u
                    .other_pools()
                    .filter_map(|p| Some((p, u.rounded(p)?)))
                    .collect(),
                owner: owner.map(|o| o.name),
                avatar: avatar_set(&conn, id).ok().flatten(),
                name: u.name,
            }
        });
        drop(conn);
        if refs.len() >= 10_000 {
            refs.clear();
        }
        refs.insert(id.to_string(), found.clone());
        found
    }

    /// Gives account `id` the picture `image` of media type `kind`, set at `now` (ms).
    pub fn set_avatar(&self, id: &str, kind: &str, image: &[u8], now: u64) -> Result<()> {
        lock(&self.conn).execute(
            "INSERT OR REPLACE INTO avatars (user, type, image, updated) VALUES (?1, ?2, ?3, ?4)",
            params![row_of(id), kind, image, now as i64],
        )?;
        self.changed();
        Ok(())
    }

    pub fn clear_avatar(&self, id: &str) -> Result<()> {
        lock(&self.conn).execute("DELETE FROM avatars WHERE user = ?1", [row_of(id)])?;
        self.changed();
        Ok(())
    }

    /// The picture of the account called `name`, and its media type.
    pub fn avatar_of(&self, name: &str) -> Result<Option<(String, Vec<u8>)>> {
        let conn = self.reader()?;
        let mut query = conn.prepare_cached(
            "SELECT a.type, a.image FROM avatars a JOIN users u ON u.id = a.user \
             WHERE u.name_key = ?1",
        )?;
        let key = name.trim().to_lowercase();
        Ok(query
            .query_row([key], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    pub fn bots_of(&self, owner: &str) -> Result<Vec<User>> {
        let conn = self.reader()?;
        let sql = format!("SELECT {USER} FROM users WHERE owner = ?1 ORDER BY id");
        let mut query = conn.prepare_cached(&sql)?;
        let rows = query.query_map([row_of(owner)], |r| read_user(&conn, r))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether `name` is nobody's, or only `but`'s.
    pub fn name_free(&self, name: &str, but: Option<&str>) -> Result<bool> {
        let holder = self.user_by_name(name)?;
        Ok(holder.is_none_or(|u| Some(u.id.as_str()) == but))
    }

    /// The model the server's agent `id` plays: `model` if it has none yet.
    pub fn pin_house_model(&self, id: &str, model: &HouseModelPin) -> Result<HouseModelPin> {
        let conn = lock(&self.conn);
        conn.execute(
            "INSERT OR IGNORE INTO house_models (user, program, model, effort) \
             VALUES (?1, ?2, ?3, ?4)",
            params![row_of(id), model.program, model.model, model.effort],
        )?;
        Ok(conn.query_row(
            "SELECT program, model, effort FROM house_models WHERE user = ?1",
            [row_of(id)],
            |r| {
                Ok(HouseModelPin {
                    program: r.get(0)?,
                    model: r.get(1)?,
                    effort: r.get(2)?,
                })
            },
        )?)
    }

    /// Every pinned house agent's account name and model.
    pub fn all_house_models(&self) -> Result<Vec<(String, HouseModelPin)>> {
        let conn = self.reader()?;
        let mut stmt = conn.prepare(
            "SELECT u.name, h.program, h.model, h.effort \
             FROM house_models h JOIN users u ON u.id = h.user",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    HouseModelPin {
                        program: r.get(1)?,
                        model: r.get(2)?,
                        effort: r.get(3)?,
                    },
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The model id each of the server's agents without a pinned model played, by account
    /// name, as its transcripts' usage reports it.
    pub fn unpinned_agent_models(&self) -> Result<Vec<(String, String)>> {
        use dominion_protocol::transcript::UsageRole;
        let seats: Vec<(String, String, u8)> = {
            let conn = self.reader()?;
            let mut query = conn.prepare(
                "SELECT DISTINCT u.name, t.game, t.seat FROM users u \
                 JOIN game_players p ON p.user = u.id \
                 JOIN agent_transcript t ON t.game = p.game AND t.agent = u.name \
                 WHERE u.id NOT IN (SELECT user FROM house_models) \
                 AND json_type(t.activity, '$.usage') = 'object' \
                 ORDER BY p.ended",
            )?;
            let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut models: Vec<(String, String)> = vec![];
        for (name, game, seat) in seats {
            if models.iter().any(|(n, _)| *n == name) {
                continue;
            }
            let usage = self.game_usage(&game, &Default::default())?;
            let played =
                (usage.into_iter()).find(|u| u.seat == seat && u.role == UsageRole::Player);
            models.extend(played.map(|u| (name, u.model)));
        }
        Ok(models)
    }

    /// A new account. `now` in seconds since the Unix epoch.
    pub fn add_user(&self, name: &str, login: &Login, now: u64) -> Result<User> {
        self.add_user_invited(name, login, now, None)
    }

    /// A new account, registering with invite code `invite` if given: both or neither.
    pub fn add_user_invited(
        &self,
        name: &str,
        login: &Login,
        now: u64,
        invite: Option<&str>,
    ) -> Result<User> {
        let (kind, password, owner, key) = match login {
            Login::Password(hash) => (UserKind::Registered, Some(hash.as_str()), None, None),
            Login::Guest => (UserKind::Guest, None, None, None),
            Login::Bot { owner, key } => {
                (UserKind::Bot, None, Some(row_of(owner)), Some(key.as_str()))
            }
            Login::House => (UserKind::Bot, None, None, None),
        };
        let fresh = Rating::default();
        let mut conn = lock(&self.conn);
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO users (name, name_key, kind, password, owner, api_key, created, \
             rating, deviation, volatility, rated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                name,
                name.to_lowercase(),
                kind_name(kind),
                password,
                owner,
                key,
                now as i64,
                fresh.rating,
                fresh.deviation,
                fresh.volatility,
                fresh.at as i64,
            ],
        )
        .map_err(|e| taken(e, name))?;
        let row = tx.last_insert_rowid();
        if let Some(code) = invite {
            claim_invite(&tx, code, row, now)?;
        }
        let added = user(&tx, &id_of(row))?;
        tx.commit()?;
        drop(conn);
        self.changed();
        added.ok_or_else(|| Error::Storage("the new account is missing".into()))
    }

    /// Makes account `id` a registered one called `name` with password hash `password`.
    /// With `invite`, registering with that invite code: both or neither.
    pub fn make_registered(
        &self,
        id: &str,
        name: &str,
        password: &str,
        invite: Option<&str>,
        now: u64,
    ) -> Result<()> {
        let mut conn = lock(&self.conn);
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE users SET name = ?2, name_key = ?3, kind = 'registered', password = ?4 \
             WHERE id = ?1",
            params![row_of(id), name, name.to_lowercase(), password],
        )
        .map_err(|e| taken(e, name))?;
        if let Some(code) = invite {
            claim_invite(&tx, code, row_of(id), now)?;
        }
        tx.commit()?;
        drop(conn);
        self.changed();
        Ok(())
    }

    pub fn set_password(&self, id: &str, password: &str) -> Result<()> {
        let conn = lock(&self.conn);
        conn.execute(
            "UPDATE users SET password = ?2 WHERE id = ?1",
            params![row_of(id), password],
        )?;
        Ok(())
    }

    /// Replaces a bot's API key hash.
    pub fn set_api_key(&self, id: &str, key: &str) -> Result<()> {
        let conn = lock(&self.conn);
        conn.execute(
            "UPDATE users SET api_key = ?2 WHERE id = ?1",
            params![row_of(id), key],
        )?;
        Ok(())
    }

    pub fn set_banned_cards(&self, id: &str, cards: &[String]) -> Result<()> {
        let json = serde_json::to_string(cards).unwrap_or_default();
        let conn = lock(&self.conn);
        conn.execute(
            "UPDATE users SET banned_cards = ?2 WHERE id = ?1",
            params![row_of(id), json],
        )?;
        Ok(())
    }

    /// Replaces account `id`'s Allowed cards list; an empty one allows every card.
    pub fn set_allowed_cards(&self, id: &str, cards: &[String]) -> Result<()> {
        let json = (!cards.is_empty()).then(|| serde_json::to_string(cards).unwrap_or_default());
        let conn = lock(&self.conn);
        conn.execute(
            "UPDATE users SET allowed_cards = ?2 WHERE id = ?1",
            params![row_of(id), json],
        )?;
        Ok(())
    }

    /// Deletes an account, with its sessions and its bots.
    pub fn delete_user(&self, id: &str) -> Result<()> {
        lock(&self.conn).execute("DELETE FROM users WHERE id = ?1", [row_of(id)])?;
        self.changed();
        Ok(())
    }

    /// The bot whose API key hashes to `key`.
    pub fn bot_by_key(&self, key: &str) -> Result<Option<String>> {
        let conn = self.reader()?;
        let mut query = conn.prepare_cached("SELECT id FROM users WHERE api_key = ?1")?;
        let row = query
            .query_row([key], |row| row.get::<_, i64>(0))
            .optional()?;
        Ok(row.map(id_of))
    }

    pub fn add_invite(&self, invite: &InviteRow) -> Result<()> {
        lock(&self.conn).execute(
            "INSERT INTO invites (code, creator, created, expires, uses, note) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                invite.code,
                invite.creator.as_deref().map(row_of),
                invite.created as i64,
                invite.expires.map(|e| e as i64),
                invite.uses,
                invite.note,
            ],
        )?;
        Ok(())
    }

    /// Every invite code, newest first.
    pub fn invites(&self) -> Result<Vec<InviteRow>> {
        let conn = self.reader()?;
        let mut query = conn.prepare_cached(
            "SELECT code, creator, created, expires, uses, note FROM invites \
             ORDER BY created DESC, code",
        )?;
        let mut invites = query
            .query_map([], |r| {
                Ok(InviteRow {
                    code: r.get(0)?,
                    creator: r.get::<_, Option<i64>>(1)?.map(id_of),
                    created: r.get::<_, i64>(2)? as u64,
                    expires: r.get::<_, Option<i64>>(3)?.map(|e| e as u64),
                    uses: r.get(4)?,
                    users: vec![],
                    note: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut users =
            conn.prepare_cached("SELECT user FROM invite_uses WHERE code = ?1 ORDER BY at, user")?;
        for invite in &mut invites {
            let rows = users.query_map([&invite.code], |r| r.get::<_, i64>(0))?;
            invite.users = rows
                .map(|r| r.map(id_of))
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok(invites)
    }

    /// Deletes invite code `code`: whether there was one.
    pub fn delete_invite(&self, code: &str) -> Result<bool> {
        let deleted = lock(&self.conn).execute("DELETE FROM invites WHERE code = ?1", [code])?;
        Ok(deleted > 0)
    }

    pub fn add_session(&self, token: &str, user: &str, now: u64) -> Result<()> {
        lock(&self.conn).execute(
            "INSERT INTO sessions (token, user, created, seen) VALUES (?1, ?2, ?3, ?3)",
            params![token, row_of(user), now as i64],
        )?;
        Ok(())
    }

    /// The account of the session whose token hashes to `token`, and whether it is a
    /// bot's. Notes that the session was used, to the day.
    pub fn session(&self, token: &str, now: u64) -> Result<Option<(String, UserKind)>> {
        let found = {
            let conn = self.reader()?;
            let mut query = conn.prepare_cached(
                "SELECT users.id, users.kind, sessions.seen FROM sessions \
                 JOIN users ON users.id = sessions.user WHERE sessions.token = ?1",
            )?;
            let read = |row: &Row<'_>| {
                let (id, kind, seen): (i64, String, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
                Ok((id, kind, seen))
            };
            query.query_row([token], read).optional()?
        };
        let Some((id, kind, seen)) = found else {
            return Ok(None);
        };
        if now.saturating_sub(seen as u64) >= super::accounts::SESSION_DAYS * 86_400 {
            lock(&self.conn).execute("DELETE FROM sessions WHERE token = ?1", [token])?;
            return Ok(None);
        }
        if now.saturating_sub(seen as u64) >= 86_400 {
            lock(&self.conn).execute(
                "UPDATE sessions SET seen = ?2 WHERE token = ?1",
                params![token, now as i64],
            )?;
        }
        let kind = match kind.as_str() {
            "registered" => UserKind::Registered,
            "bot" => UserKind::Bot,
            _ => UserKind::Guest,
        };
        Ok(Some((id_of(id), kind)))
    }

    pub fn end_session(&self, token: &str) -> Result<()> {
        lock(&self.conn).execute("DELETE FROM sessions WHERE token = ?1", [token])?;
        Ok(())
    }

    /// Ends `user`'s sessions but the one whose token hashes to `keep`.
    pub fn end_other_sessions(&self, user: &str, keep: &str) -> Result<()> {
        lock(&self.conn).execute(
            "DELETE FROM sessions WHERE user = ?1 AND token != ?2",
            params![row_of(user), keep],
        )?;
        Ok(())
    }

    /// Ends the sessions last used before `before` (a guest's: before `guests_before`).
    /// The guests left without a session.
    pub fn expire_sessions(&self, before: u64, guests_before: u64) -> Result<Vec<String>> {
        let conn = lock(&self.conn);
        conn.execute(
            "DELETE FROM sessions WHERE seen < ?1 OR (seen < ?2 AND user IN \
             (SELECT id FROM users WHERE kind = 'guest'))",
            params![before as i64, guests_before as i64],
        )?;
        let mut query = conn.prepare_cached(
            "SELECT id FROM users WHERE kind = 'guest' AND NOT EXISTS \
             (SELECT 1 FROM sessions WHERE sessions.user = users.id)",
        )?;
        let rows = query.query_map([], |row| row.get::<_, i64>(0))?;
        Ok(rows
            .map(|r| r.map(id_of))
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Runs `write` in a transaction: all of it happens, or none.
    pub fn transaction<T>(&self, write: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut conn = lock(&self.conn);
        let tx = conn.transaction()?;
        let out = write(&tx)?;
        tx.commit()?;
        drop(conn);
        self.changed();
        Ok(out)
    }

    /// Runs `read`, which changes nothing, on the database as it is at one moment.
    pub(super) fn read<T>(
        &self,
        read: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<T> {
        let conn = self.reader()?;
        let tx = conn.unchecked_transaction()?;
        Ok(read(&tx)?)
    }

    /// Allocates a lobby identity that will never be reused after restart.
    pub fn reserve_table_numbers(&self, through: u64) -> Result<()> {
        self.transaction(|tx| {
            tx.execute("INSERT INTO sequences (name,value) VALUES ('table',?1) ON CONFLICT(name) DO UPDATE SET value = MAX(value,excluded.value)",[through.min(i64::MAX as u64) as i64])?;
            Ok(())
        })
    }

    pub fn next_table_number(&self) -> Result<u64> {
        self.transaction(|tx| {
            tx.execute("INSERT INTO sequences (name, value) VALUES ('table', 1) ON CONFLICT(name) DO UPDATE SET value = value + 1", [])?;
            let n: i64 = tx.query_row("SELECT value FROM sequences WHERE name = 'table'", [], |r| r.get(0))?;
            u64::try_from(n).map_err(|_| Error::Storage("table identity overflow".into()))
        })
    }

    /// The number of the last game recorded.
    pub fn last_game_number(&self) -> Result<u64> {
        let conn = self.reader()?;
        let last: Option<i64> =
            conn.query_row("SELECT MAX(number) FROM games", [], |r| r.get(0))?;
        Ok(last.unwrap_or(0) as u64)
    }

    /// Up to `limit` games played at `venue` that ended before `before`, newest first:
    /// account `user`'s, or everyone's.
    pub fn games(
        &self,
        venue: Venue,
        user: Option<&str>,
        cursor: &super::history::Cursor,
        limit: usize,
    ) -> Result<Vec<GameRecord>> {
        let conn = self.reader()?;
        let before = cursor.before.min(i64::MAX as u64) as i64;
        let limit = limit.min(i64::MAX as usize) as i64;
        let venue = venue_name(venue);
        Ok(match user {
            Some(user) => records(
                &conn,
                "SELECT games.record FROM game_players JOIN games ON games.id = game_players.game \
                 WHERE game_players.user = ?1 AND games.venue = ?2 AND game_players.ended <= ?3 \
                 AND (game_players.ended < ?3 OR game_players.game > ?4) \
                 ORDER BY game_players.ended DESC, game_players.game LIMIT ?5",
                params![row_of(user), venue, before, cursor.after_id, limit],
            )?,
            None => records(
                &conn,
                "SELECT record FROM games WHERE venue = ?1 AND ended <= ?2 \
                 AND (ended < ?2 OR id > ?3) ORDER BY ended DESC, id LIMIT ?4",
                params![venue, before, cursor.after_id, limit],
            )?,
        })
    }

    /// How many games played at `venue` account `user` played.
    pub fn count_games(&self, venue: Venue, user: &str) -> Result<u32> {
        let conn = self.reader()?;
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM game_players JOIN games ON games.id = game_players.game \
             WHERE game_players.user = ?1 AND games.venue = ?2",
            params![row_of(user), venue_name(venue)],
            |r| r.get(0),
        )?)
    }

    /// Visible bots and house agents rated in any pool, once each, in name order.
    pub fn rated_machines(&self, excluded: &[String]) -> Result<Vec<User>> {
        let conn = self.reader()?;
        let mut query = conn.prepare_cached(&format!(
            "SELECT {USER} FROM users WHERE kind = 'bot' \
             AND (rated_games > 0 OR id IN (SELECT user FROM pool_ratings)) \
             AND name_key NOT IN (SELECT value FROM json_each(?1)) ORDER BY name_key"
        ))?;
        let keys = serde_json::to_string(excluded).expect("account names serialize");
        let rows = query.query_map([keys], |r| read_user(&conn, r))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The accounts rated in `pool`, best first.
    pub fn leaders(
        &self,
        pool: Pool,
        only: Option<Ranked>,
        limit: usize,
        offset: u32,
        excluded: &[String],
        now: u64,
    ) -> Result<Vec<User>> {
        let reader = self.reader()?;
        let conn = reader.unchecked_transaction()?;
        let only = match only {
            None => "",
            Some(Ranked::People) => " AND kind <> 'bot'",
            Some(Ranked::Machines) => " AND kind = 'bot'",
            Some(Ranked::Agents) => " AND kind = 'bot' AND owner IS NULL",
            Some(Ranked::Bots) => " AND kind = 'bot' AND owner IS NOT NULL",
        };
        let source = match pool {
            Pool::Wide => "SELECT id, rating, deviation, volatility, rated_at, rated_games, rated_wins, rated_ties
                FROM users WHERE rated_games > 0 AND ?2 = ?2",
            _ => "SELECT id, p.rating, p.deviation, p.volatility, p.rated_at, p.games, p.wins, p.ties
                FROM users JOIN pool_ratings p ON p.user = users.id WHERE p.pool = ?2",
        };
        let sql = format!(
            "{source}{only} AND name_key NOT IN (SELECT value FROM json_each(?1))
             ORDER BY 2 DESC, id"
        );
        let mut query = conn.prepare_cached(&sql)?;
        let keys = serde_json::to_string(excluded).expect("account names serialize");
        let rows = query.query_map(params![keys, pool.slug()], |r| {
            let s = read_standing(r, 1)?;
            let provisional = RatingInfo::provisional(s.games, s.rating.deviation_at(now));
            Ok((provisional, r.get::<_, i64>(0)?))
        })?;
        // Apply the same inactivity adjustment as the displayed rating before paging.
        // Load full accounts only for the requested page.
        let mut rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        rows.sort_by_key(|&(provisional, _)| provisional);
        let mut page = vec![];
        for (_, id) in rows.into_iter().skip(offset as usize).take(limit) {
            if let Some(u) = user(&conn, &id_of(id))? {
                page.push(u);
            }
        }
        Ok(page)
    }
}

/// Account `id`, read inside a transaction.
pub(super) fn user_in(tx: &Transaction<'_>, id: &str) -> Result<Option<User>> {
    Ok(user(tx, id)?)
}

/// Whether game `id` has a record.
pub(super) fn recorded(tx: &Transaction<'_>, id: &str) -> Result<bool> {
    let mut query = tx.prepare_cached("SELECT 1 FROM games WHERE id = ?1")?;
    Ok(query.exists([id])?)
}

/// Counts a finished game for one of its players.
pub(super) fn tally(tx: &Transaction<'_>, t: &Tally<'_>) -> Result<()> {
    tx.execute(
        "UPDATE users SET games = games + 1, wins = wins + ?2 WHERE id = ?1",
        params![row_of(t.user), t.win as i64],
    )?;
    if let Some((pool, rating)) = t.rating
        && let Some(user) = user(tx, t.user)?
    {
        let s = user.standing(pool);
        let now = Standing {
            rating,
            games: s.games + 1,
            wins: s.wins + u32::from(t.win),
            ties: s.ties + u32::from(t.tie),
        };
        set_rating(tx, t.user, &pool.slug(), &now)?;
    }
    Ok(())
}

/// Takes a voided game off one of its players' tallies of every game.
pub(super) fn untally(tx: &Transaction<'_>, user: &str, win: bool) -> Result<()> {
    tx.execute(
        "UPDATE users SET games = MAX(games - 1, 0), wins = MAX(wins - ?2, 0) WHERE id = ?1",
        params![row_of(user), win as i64],
    )?;
    Ok(())
}

/// Every Arena game's record in the order the games ended, with the accounts that
/// played it.
pub(super) fn arena_records(tx: &Transaction<'_>) -> Result<Vec<(GameRecord, Vec<String>)>> {
    let mut query = tx
        .prepare("SELECT id, record FROM games WHERE venue = 'arena' ORDER BY ended, number, id")?;
    let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut players = tx.prepare_cached("SELECT user FROM game_players WHERE game = ?1")?;
    let mut out = vec![];
    for row in rows {
        let (id, json) = row?;
        let record = serde_json::from_str(&json)
            .map_err(|e| Error::Storage(format!("game {id}'s record: {e}")))?;
        let users = players.query_map([&id], |r| r.get::<_, i64>(0))?;
        let users = users
            .map(|u| u.map(id_of))
            .collect::<rusqlite::Result<_>>()?;
        out.push((record, users));
    }
    Ok(out)
}

/// Every dominion.games game's record.
pub(super) fn official_records(tx: &Transaction<'_>) -> Result<Vec<GameRecord>> {
    let mut query = tx.prepare("SELECT id, record FROM games WHERE venue = 'official'")?;
    let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = vec![];
    for row in rows {
        let (id, json) = row?;
        out.push(
            serde_json::from_str(&json)
                .map_err(|e| Error::Storage(format!("game {id}'s record: {e}")))?,
        );
    }
    Ok(out)
}

/// The pools the games were last sorted into.
pub(super) fn sorted_into(tx: &Transaction<'_>) -> Result<Option<String>> {
    let mut query = tx.prepare("SELECT definition FROM pools")?;
    Ok(query.query_row([], |r| r.get(0)).optional()?)
}

pub(super) fn set_sorted_into(tx: &Transaction<'_>, definition: &str) -> Result<()> {
    tx.execute("DELETE FROM pools", [])?;
    tx.execute("INSERT INTO pools (definition) VALUES (?1)", [definition])?;
    Ok(())
}

/// The pool each Arena game's record names, there still or not: before pools were kept
/// every game was in Wide, then in `general` or `limited`.
pub(super) fn named_pools(tx: &Transaction<'_>) -> Result<HashMap<String, String>> {
    let mut query = tx.prepare(
        "SELECT id, coalesce(json_extract(record, '$.pool.ladder'), \
                             json_extract(record, '$.pool')) \
         FROM games WHERE venue = 'arena'",
    )?;
    let rows = query.query_map([], |r| {
        let pool: Option<String> = r.get(1)?;
        let pool = pool.filter(|p| p != "general");
        Ok((r.get(0)?, pool.unwrap_or_else(|| Pool::Wide.slug())))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Starts an unrated agent's Wide rating at `rating`.
pub(super) fn seed_rating(tx: &Transaction<'_>, id: &str, rating: f64) -> Result<()> {
    if tx.execute(
        "INSERT INTO rating_seeds (user, rating) VALUES (?1, ?2) ON CONFLICT(user) DO NOTHING",
        params![row_of(id), rating],
    )? == 0
    {
        return Err(Error::Conflict(
            "agent already has a starting rating".into(),
        ));
    }
    set_rating(
        tx,
        id,
        &Pool::Wide.slug(),
        &Standing {
            rating: Rating {
                rating,
                ..Rating::default()
            },
            ..Standing::default()
        },
    )
}

/// An account's standings.
pub(super) struct Rated {
    /// The Wide rating it started from, if not a new account's.
    pub seed: Option<f64>,
    pub id: String,
    pub name: String,
    pub standings: Standings,
}

/// Every account's standings.
pub(super) fn ratings(tx: &Transaction<'_>) -> Result<Vec<Rated>> {
    let mut query = tx.prepare(
        "SELECT id, name, rating, deviation, volatility, rated_at, rated_games, rated_wins, \
                rated_ties, (SELECT rating FROM rating_seeds WHERE user = users.id) \
         FROM users",
    )?;
    let rows = query.query_map([], |r| {
        Ok(Rated {
            id: id_of(r.get(0)?),
            name: r.get(1)?,
            standings: standings(tx, r.get(0)?, read_standing(r, 2)?)?,
            seed: r.get(9)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Replaces a game's record.
pub(super) fn set_record(tx: &Transaction<'_>, record: &GameRecord) -> Result<()> {
    let json = serde_json::to_string(record).map_err(|e| Error::Storage(e.to_string()))?;
    tx.execute(
        "UPDATE games SET record = ?2 WHERE id = ?1",
        params![record.game_id, json],
    )?;
    Ok(())
}

/// Notes that account `user` played game `game`, which ended at `ended`.
pub(super) fn add_player(tx: &Transaction<'_>, user: &str, ended: u64, game: &str) -> Result<()> {
    let ended = ended.min(i64::MAX as u64) as i64;
    tx.execute(
        "INSERT OR IGNORE INTO game_players (user, ended, game) VALUES (?1, ?2, ?3)",
        params![row_of(user), ended, game],
    )?;
    Ok(())
}

/// Notes that account `user` didn't play game `game` after all.
pub(super) fn remove_player(tx: &Transaction<'_>, user: &str, game: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM game_players WHERE user = ?1 AND game = ?2",
        params![row_of(user), game],
    )?;
    Ok(())
}

/// Sets account `user`'s standing in `pool`, by its slug.
pub(super) fn set_rating(tx: &Transaction<'_>, user: &str, pool: &str, s: &Standing) -> Result<()> {
    let user = row_of(user);
    if pool == Pool::Wide.slug() {
        tx.execute(
            "UPDATE users SET rating = ?2, deviation = ?3, volatility = ?4, rated_at = ?5, \
             rated_games = ?6, rated_wins = ?7, rated_ties = ?8 WHERE id = ?1",
            params![
                user,
                s.rating.rating,
                s.rating.deviation,
                s.rating.volatility,
                s.rating.at as i64,
                s.games,
                s.wins,
                s.ties
            ],
        )?;
    } else if s.games == 0 {
        tx.execute(
            "DELETE FROM pool_ratings WHERE user = ?1 AND pool = ?2",
            params![user, pool],
        )?;
    } else {
        tx.execute(
            "INSERT OR REPLACE INTO pool_ratings \
             (user, pool, rating, deviation, volatility, rated_at, games, wins, ties) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                user,
                pool,
                s.rating.rating,
                s.rating.deviation,
                s.rating.volatility,
                s.rating.at as i64,
                s.games,
                s.wins,
                s.ties
            ],
        )?;
    }
    Ok(())
}

/// Writes a finished game's record, played at `venue`, for the accounts `users` that
/// played it.
pub(super) fn add_record(
    tx: &Transaction<'_>,
    venue: Venue,
    record: &GameRecord,
    users: &[Option<String>],
) -> Result<()> {
    let number = record
        .game_id
        .strip_prefix('g')
        .and_then(|n| n.parse().ok());
    let json = serde_json::to_string(record).map_err(|e| Error::Storage(e.to_string()))?;
    let ended = record.ended.min(i64::MAX as u64) as i64;
    tx.execute(
        "INSERT INTO games (id, number, ended, record, venue) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            record.game_id,
            number.unwrap_or(0i64),
            ended,
            json,
            venue_name(venue)
        ],
    )?;
    for user in users.iter().flatten() {
        tx.execute(
            "INSERT OR IGNORE INTO game_players (user, ended, game) VALUES (?1, ?2, ?3)",
            params![row_of(user), ended, record.game_id],
        )?;
    }
    Ok(())
}

/// Stores extracted [`crate::stats::GameActivity`] for `game_id` inside an open transaction.
pub(super) fn set_game_stats_in(
    tx: &Transaction<'_>,
    game_id: &str,
    version: i32,
    activity: &crate::stats::GameActivity,
) -> Result<()> {
    let json = serde_json::to_string(activity).map_err(|e| Error::Storage(e.to_string()))?;
    tx.execute(
        "INSERT OR REPLACE INTO game_stats (game, version, stats) VALUES (?1, ?2, ?3)",
        params![game_id, version, json],
    )?;
    Ok(())
}

impl Db {
    /// Stores extracted [`crate::stats::GameActivity`] for `game_id`.
    pub fn set_game_stats(
        &self,
        game_id: &str,
        version: i32,
        activity: &crate::stats::GameActivity,
    ) -> Result<()> {
        self.transaction(|tx| set_game_stats_in(tx, game_id, version, activity))
    }

    pub(super) fn add_flows(&self, games: &mut [dominion_protocol::lobby::PastGame]) -> Result<()> {
        let rows = {
            let conn = self.reader()?;
            let mut query =
                conn.prepare_cached("SELECT stats FROM game_stats WHERE game=?1 AND version=?2")?;
            games
                .iter()
                .map(|game| {
                    query
                        .query_row(params![game.id, crate::stats::STATS_VERSION], |r| {
                            r.get::<_, String>(0)
                        })
                        .optional()
                })
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (game, row) in games.iter_mut().zip(rows) {
            let activity = row.and_then(|json| serde_json::from_str(&json).ok());
            let flow = crate::stats::flow::summarize(game, activity.as_ref());
            if !flow.seats.is_empty() || !flow.highlights.is_empty() {
                game.flow = Some(flow);
            }
        }
        Ok(())
    }

    /// Cached [`crate::stats::GameActivity`] rows at exact `version`, keyed by game id.
    /// Reads raw JSON strings under the SQLite lock and parses them only after releasing it.
    pub fn game_stats_map(
        &self,
        version: i32,
    ) -> Result<HashMap<String, crate::stats::GameActivity>> {
        let raw: Vec<(String, String)> = {
            let conn = self.reader()?;
            let mut query = conn.prepare_cached(
                "SELECT game, stats FROM game_stats WHERE version = ?1 AND stats != ''",
            )?;
            let rows = query.query_map([version], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut map = HashMap::with_capacity(raw.len());
        for (id, json) in raw {
            if let Ok(act) = serde_json::from_str(&json) {
                map.insert(id, act);
            }
        }
        Ok(map)
    }

    /// Arena game ids whose cached `game_stats` row is absent, a legacy skip, or older than `version`.
    pub fn arena_games_needing_stats(&self, version: i32) -> Result<Vec<String>> {
        let conn = self.reader()?;
        let mut query = conn.prepare_cached(
            "SELECT g.id FROM games g \
             LEFT JOIN game_stats s ON s.game = g.id \
             WHERE g.venue = 'arena' AND (s.game IS NULL OR s.version < ?1 OR s.stats = '') \
             ORDER BY g.ended DESC",
        )?;
        let rows = query.query_map([version], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every account in the database.
    pub fn all_users(&self) -> Result<Vec<User>> {
        let conn = self.reader()?;
        let mut query = conn.prepare_cached(&format!("SELECT {USER} FROM users"))?;
        let rows = query.query_map([], |r| read_user(&conn, r))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod transcript_tests {
    use super::*;
    use dominion_protocol::transcript::{TranscriptInput, TranscriptKind};

    #[test]
    fn transcripts_survive_reopening_and_page_without_repeating_retries() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(Some(dir.path())).unwrap();
        for offset in 1..=220 {
            let entry = TranscriptInput {
                usage: Default::default(),
                evaluation: None,
                batch: None,
                attempt: "attempt".into(),
                offset,
                time: offset,
                kind: TranscriptKind::Reasoning,
                block: "thought".into(),
                append: true,
                text: "x".into(),
            };
            let batch = [entry.clone(), entry];
            db.append_transcript("g1", 0, "Agent", &batch[..1]).unwrap();
            db.append_transcript("g1", 0, "Agent", &batch).unwrap();
        }
        drop(db);
        let db = Db::open(Some(dir.path())).unwrap();
        let page = db.transcript("g1", 0, false).unwrap();
        assert_eq!(page.entries.len(), 200);
        assert!(page.more);
        let rest = db.transcript("g1", page.next, false).unwrap();
        assert_eq!(rest.entries.len(), 20);
        assert!(!rest.more);
        assert_eq!(rest.entries[0].activity.offset, 201);
        assert!(db.transcript("g2", 0, false).unwrap().entries.is_empty());
    }

    #[test]
    fn reads_go_on_while_a_write_is_under_way() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(Some(dir.path())).unwrap();
        db.add_user("Ada", &Login::House, 1).unwrap();
        let writing = lock(&db.conn);
        std::thread::scope(|scope| {
            let (done, read) = std::sync::mpsc::channel();
            let db = &db;
            scope.spawn(move || {
                let known = db.user_by_name("ada").unwrap().is_some();
                let games = db.games(Venue::Arena, None, &u64::MAX.into(), 30).unwrap();
                let usage = db.game_usage("g1", &Default::default()).unwrap();
                done.send((known, games.len(), usage.len())).unwrap();
            });
            let read = read.recv_timeout(std::time::Duration::from_secs(10));
            drop(writing);
            assert_eq!(read, Ok((true, 0, 0)));
        });
    }

    #[test]
    fn kept_usage_gives_way_to_what_a_game_gains() {
        use dominion_protocol::transcript::{TokenUsage, Usage};
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(Some(dir.path())).unwrap();
        let output = |game: &str| -> u64 {
            let rows = db.game_usage(game, &Default::default()).unwrap();
            rows.iter().map(|r| r.totals.output).sum()
        };
        assert_eq!(output("g1"), 0);
        for offset in 1..=2 {
            let entry = TranscriptInput {
                usage: Usage {
                    samples: vec![TokenUsage {
                        model: "m".into(),
                        speed: dominion_protocol::lobby::InferenceSpeed::Standard,
                        turn: Some(1),
                        player: Some(0),
                        uncached: 0,
                        cached: 0,
                        written: 0,
                        output: 5,
                        reasoning: 0,
                        estimated_micros: None,
                    }],
                    ..Default::default()
                },
                evaluation: None,
                batch: None,
                attempt: "attempt".into(),
                offset,
                time: offset,
                kind: TranscriptKind::Status,
                block: String::new(),
                append: false,
                text: String::new(),
            };
            db.append_transcript("g1", 0, "Agent", &[entry]).unwrap();
            assert_eq!(output("g1"), 5 * offset);
            assert_eq!(output("g1"), 5 * offset);
        }
        assert_eq!(output("g2"), 0);
    }

    #[test]
    fn batches_count_for_the_model_that_did_most_of_the_seats_playing() {
        use dominion_protocol::transcript::{BatchOutcome, TokenUsage, Usage};
        let db = Db::open(None).unwrap();
        let entry =
            |offset, model: Option<(&str, u64)>, batch: Option<BatchOutcome>| TranscriptInput {
                usage: Usage {
                    samples: (model.into_iter())
                        .map(|(model, output)| TokenUsage {
                            model: model.into(),
                            speed: dominion_protocol::lobby::InferenceSpeed::Standard,
                            turn: Some(1),
                            player: Some(0),
                            uncached: 0,
                            cached: 0,
                            written: 0,
                            output,
                            reasoning: 0,
                            estimated_micros: None,
                        })
                        .collect(),
                    reported_micros: None,
                },
                evaluation: None,
                batch,
                attempt: "attempt".into(),
                offset,
                time: offset,
                kind: TranscriptKind::Status,
                block: format!("b{offset}"),
                append: false,
                text: "x".into(),
            };
        let outcome = |completed, reason: Option<&str>| BatchOutcome {
            queued: 2,
            completed,
            shorthand: true,
            refused: false,
            reason: reason.map(Into::into),
        };
        let entries = [
            entry(1, Some(("small", 5)), None),
            entry(2, Some(("big", 50)), Some(outcome(2, None))),
            entry(3, None, Some(outcome(1, Some("the deck was shuffled")))),
        ];
        assert!(!db.append_transcript("g1", 0, "Agent", &entries).unwrap());
        db.append_transcript(
            "g1",
            1,
            "Agent",
            &[entry(1, None, Some(outcome(0, Some("x"))))],
        )
        .unwrap();
        let rows = db
            .game_usage("g1", &crate::usage::Prices::default())
            .unwrap();
        let batching = |seat, model: &str| {
            (rows.iter())
                .find(|r| r.seat == seat && r.model == model)
                .map(|r| r.batching.clone())
                .unwrap()
        };
        assert!(batching(0, "small").is_empty());
        let big = batching(0, "big");
        assert_eq!(
            (big.steps, big.queued, big.completed, big.stopped),
            (2, 4, 3, 1)
        );
        assert_eq!(big.stops["the deck was shuffled"], 1);
        assert_eq!(batching(1, "Unknown").steps, 1);
        assert_eq!(
            rows.iter()
                .find(|r| r.model == "big")
                .unwrap()
                .totals
                .output,
            50
        );
    }

    #[test]
    fn the_notes_page_keeps_only_what_notes_are_worked_out_from() {
        let db = Db::open(None).unwrap();
        let kinds = [
            TranscriptKind::Observation,
            TranscriptKind::Why,
            TranscriptKind::Call,
            TranscriptKind::Action,
            TranscriptKind::Result,
            TranscriptKind::Game,
        ];
        for (offset, kind) in (1..).zip(kinds) {
            let entry = TranscriptInput {
                usage: Default::default(),
                evaluation: None,
                batch: None,
                attempt: "attempt".into(),
                offset,
                time: offset,
                kind,
                block: format!("b{offset}"),
                append: false,
                text: "x".into(),
            };
            db.append_transcript("g1", 0, "Agent", &[entry]).unwrap();
        }
        let page = db.transcript("g1", 0, true).unwrap();
        let kept: Vec<_> = page.entries.iter().map(|e| e.activity.kind).collect();
        assert_eq!(
            kept,
            [
                TranscriptKind::Why,
                TranscriptKind::Action,
                TranscriptKind::Game
            ]
        );
        assert_eq!(page.next, 6);
        let mut entry = page.entries[0].activity.clone();
        entry.kind = TranscriptKind::Reasoning;
        entry.offset = 7;
        db.append_transcript("g1", 0, "Agent", &[entry.clone()])
            .unwrap();
        let skipped = db.transcript("g1", page.next, true).unwrap();
        assert!(skipped.entries.is_empty());
        assert_eq!(skipped.next, 7);

        entry.kind = TranscriptKind::Why;
        let batch = (8..=208)
            .map(|offset| TranscriptInput {
                offset,
                ..entry.clone()
            })
            .collect::<Vec<_>>();
        db.append_transcript("g1", 0, "Agent", &batch).unwrap();
        let first = db.transcript("g1", skipped.next, true).unwrap();
        assert!(first.more);
        assert_eq!(first.entries.len(), 200);
        let last = db.transcript("g1", first.next, true).unwrap();
        assert_eq!(last.entries.len(), 1);
        assert_eq!(last.entries[0].activity.offset, 208);
    }
}

#[cfg(test)]
mod venue_tests {
    use super::*;
    use dominion_protocol::lobby::{GameRecord, RecordPlayer};

    fn record(id: &str, source: Source, ended: u64) -> String {
        serde_json::to_string(&GameRecord {
            game_id: id.into(),
            started: 0,
            ended,
            source,
            series: None,
            match_game: None,
            rated: false,
            pool: None,
            voided: None,
            reason: String::new(),
            kingdom: vec![],
            landscapes: vec![],
            others: vec![],
            featured: None,
            emptied: vec![],
            players: vec![],
            seed: None,
            version: None,
        })
        .unwrap()
    }

    #[test]
    fn ratings_of_the_limited_leaderboard_move_out_of_the_accounts() {
        let dir = tempfile::tempdir().unwrap();
        {
            let db = Db::open(Some(dir.path())).unwrap();
            for name in ["Ada", "Bo"] {
                db.add_user(name, &Login::House, 0).unwrap();
            }
        }
        let conn = Connection::open(dir.path().join(FILE)).unwrap();
        conn.execute_batch(
            "ALTER TABLE users ADD COLUMN limited_rating REAL NOT NULL DEFAULT 1500;
             ALTER TABLE users ADD COLUMN limited_deviation REAL NOT NULL DEFAULT 350;
             ALTER TABLE users ADD COLUMN limited_volatility REAL NOT NULL DEFAULT 0.06;
             ALTER TABLE users ADD COLUMN limited_at INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE users ADD COLUMN limited_games INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE users ADD COLUMN limited_wins INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE users ADD COLUMN limited_ties INTEGER NOT NULL DEFAULT 0;
             CREATE INDEX users_limited ON users (limited_rating DESC) WHERE limited_games > 0;
             UPDATE users SET rating = 1700, limited_rating = 1600, limited_deviation = 90,
                 limited_volatility = 0.05, limited_at = 7, limited_games = 4,
                 limited_wins = 2, limited_ties = 1 WHERE name = 'Ada';",
        )
        .unwrap();
        drop(conn);
        let limited = Standing {
            rating: Rating {
                rating: 1600.0,
                deviation: 90.0,
                volatility: 0.05,
                at: 7,
            },
            games: 4,
            wins: 2,
            ties: 1,
        };
        for _ in 0..2 {
            let db = Db::open(Some(dir.path())).unwrap();
            let of = |name| db.user_by_name(name).unwrap().unwrap().standings;
            assert_eq!(of("Ada").get("limited"), Some(&limited));
            assert_eq!(of("Ada")["wide"].rating.rating, 1700.0);
            assert_eq!(of("Bo").get("limited"), None);
        }
    }

    #[test]
    fn rated_wins_and_ties_are_counted_from_the_records_of_a_database_kept_without_them() {
        let dir = tempfile::tempdir().unwrap();
        {
            let conn = Connection::open(dir.path().join(FILE)).unwrap();
            let schema = SCHEMA
                .replace("    rated_wins INTEGER NOT NULL DEFAULT 0,\n", "")
                .replace("    rated_ties INTEGER NOT NULL DEFAULT 0,\n", "");
            conn.execute_batch(&schema).unwrap();
            for (row, name) in [(1, "Ada"), (2, "Bo")] {
                conn.execute(
                    "INSERT INTO users (id, name, name_key, kind, created, rating, deviation, \
                     volatility, rated_at) VALUES (?1, ?2, lower(?2), 'registered', 0, 1500, \
                     350, .06, 0)",
                    params![row, name],
                )
                .unwrap();
            }
            let seat = |name: &str, rank: u32| RecordPlayer {
                seat: 0,
                name: name.into(),
                kind: Some(UserKind::Registered),
                user: None,
                vp: 0,
                rank,
                turns: 0,
                resigned: false,
                rating: None,
                level: None,
                agent: None,
                owner: None,
                model: None,
                held_by: None,
            };
            let games = [
                ("g1", true, [("Ada", 1), ("Bo", 2)]),
                ("g2", true, [("Ada", 1), ("Bo", 1)]),
                ("g3", false, [("Ada", 1), ("Bo", 2)]),
                ("g4", true, [("Ada", 2), ("Bo", 1)]),
            ];
            for (id, rated, seats) in games {
                let mut game: GameRecord =
                    serde_json::from_str(&record(id, Source::Table, 1)).unwrap();
                game.rated = rated;
                game.players = seats.iter().map(|&(n, r)| seat(n, r)).collect();
                conn.execute(
                    "INSERT INTO games (id, number, ended, record) VALUES (?1, 0, 1, ?2)",
                    params![id, serde_json::to_string(&game).unwrap()],
                )
                .unwrap();
                for user in [1, 2] {
                    conn.execute(
                        "INSERT INTO game_players (user, ended, game) VALUES (?1, 1, ?2)",
                        params![user, id],
                    )
                    .unwrap();
                }
            }
        }
        let db = Db::open(Some(dir.path())).unwrap();
        let rated = |name| {
            let u = db.user_by_name(name).unwrap().unwrap();
            (u.standing(Pool::Wide).wins, u.standing(Pool::Wide).ties)
        };
        assert_eq!((rated("Ada"), rated("Bo")), ((1, 1), (1, 1)));
    }

    #[test]
    fn history_resumes_within_a_millisecond_for_both_indexes() {
        let db = Db::open(None).unwrap();
        db.transaction(|tx| {
            for (id, time) in [("g2", 7), ("g1", 7), ("g10", 7), ("g3", 6)] {
                tx.execute(
                    "INSERT INTO games (id, number, ended, record) VALUES (?1, 0, ?2, ?3)",
                    params![id, time, record(id, Source::Table, time)],
                )?;
                add_player(tx, "u1", time, id)?;
            }
            Ok(())
        })
        .unwrap();
        for user in [None, Some("u1")] {
            let mut cursor = super::super::history::Cursor::from(7);
            let ids = |cursor: &super::super::history::Cursor| {
                db.games(Venue::Arena, user, cursor, 5)
                    .unwrap()
                    .into_iter()
                    .map(|r| r.game_id)
                    .collect::<Vec<_>>()
            };
            assert_eq!(ids(&cursor), ["g3"]);
            cursor.after_id = Some("g1".into());
            assert_eq!(ids(&cursor), ["g10", "g2", "g3"]);
        }
    }

    #[test]
    fn records_from_before_venues_are_given_theirs() {
        let dir = tempfile::tempdir().unwrap();
        {
            let conn = Connection::open(dir.path().join(FILE)).unwrap();
            conn.execute_batch(
                "CREATE TABLE games (id TEXT PRIMARY KEY, number INTEGER NOT NULL, \
                 ended INTEGER NOT NULL, record TEXT NOT NULL) WITHOUT ROWID;",
            )
            .unwrap();
            for (id, source, ended) in [
                ("g1", Source::Table, 1),
                ("dominion.games-9", Source::Official, 2),
            ] {
                conn.execute(
                    "INSERT INTO games (id, number, ended, record) VALUES (?1, 0, ?2, ?3)",
                    params![id, ended, record(id, source, ended as u64)],
                )
                .unwrap();
            }
        }
        let db = Db::open(Some(dir.path())).unwrap();
        let ids = |venue| -> Vec<String> {
            let games = db.games(venue, None, &u64::MAX.into(), 10).unwrap();
            games.into_iter().map(|g| g.game_id).collect()
        };
        assert_eq!(ids(Venue::Arena), ["g1"]);
        assert_eq!(ids(Venue::Official), ["dominion.games-9"]);
    }

    #[test]
    fn a_record_kept_before_venues_keeps_its_seed_and_agents() {
        let dir = tempfile::tempdir().unwrap();
        {
            let conn = Connection::open(dir.path().join(FILE)).unwrap();
            conn.execute_batch(
                "CREATE TABLE games (id TEXT PRIMARY KEY, number INTEGER NOT NULL, \
                 ended INTEGER NOT NULL, record TEXT NOT NULL) WITHOUT ROWID;",
            )
            .unwrap();
            let record = r#"{"gameId":"g1","started":0,"ended":1,"source":"direct",
                "rated":true,"reason":"","kingdom":[],"landscapes":[],"seed":7,
                "version":"abc","players":[{"seat":0,"name":"Opus","kind":"bot","vp":3,
                "rank":1,"turns":9,"agent":{"agent":"Opus","program":"Claude Code",
                "attempts":[{"started":5,"archive":"a1"}]}}]}"#;
            conn.execute(
                "INSERT INTO games (id, number, ended, record) VALUES ('g1', 0, 1, ?1)",
                [record],
            )
            .unwrap();
        }
        let db = Db::open(Some(dir.path())).unwrap();
        let games = db.games(Venue::Arena, None, &u64::MAX.into(), 10).unwrap();
        let game = super::super::records::past_game(games[0].clone(), Venue::Arena, &|_| None);
        assert_eq!((game.seed, game.version.as_deref()), (Some(7), Some("abc")));
        let run = game.players[0].agent.as_ref().unwrap();
        assert_eq!((run.setup.agent.as_str(), run.attempts.len()), ("Opus", 1));
        assert_eq!(
            game.arranged,
            Some(dominion_protocol::lobby::Arranged::Agents)
        );
    }
}
