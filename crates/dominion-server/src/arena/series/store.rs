//! Series in the database: each as one JSON document with what lists and ratings need
//! beside it, and the contestants with their ratings.

use super::super::db::{Db, row_of};
use super::super::{Error, Result};
use super::round_robin::Event;
use super::state::{Contender, Series};
use crate::rating::{self, Rating};
use dominion_protocol::round_robin::{MeetingRef, RoundRobinStage};
use dominion_protocol::series::{SeriesSettings, SeriesStage};
use rusqlite::{OptionalExtension, Row, Transaction, params};
use std::collections::HashMap;

pub(in crate::arena) const SCHEMA: &str = "
-- What series rate: a player with its coach, or with none (0).
CREATE TABLE IF NOT EXISTS series_contestants (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    player INTEGER NOT NULL,
    coach INTEGER NOT NULL DEFAULT 0,
    rating REAL NOT NULL,
    deviation REAL NOT NULL,
    volatility REAL NOT NULL,
    rated_at INTEGER NOT NULL,
    series INTEGER NOT NULL DEFAULT 0,
    wins INTEGER NOT NULL DEFAULT 0,
    ties INTEGER NOT NULL DEFAULT 0,
    UNIQUE (player, coach)
);
CREATE TABLE IF NOT EXISTS series (
    number INTEGER PRIMARY KEY,
    state TEXT NOT NULL CHECK (state IN ('running', 'finished', 'cancelled')),
    a INTEGER NOT NULL REFERENCES series_contestants (id),
    b INTEGER NOT NULL REFERENCES series_contestants (id),
    -- 0 or 1, once finished; none for a draw.
    winner INTEGER,
    ended INTEGER,
    voided INTEGER,
    -- Both sides' ratings before and after it, once rated.
    rated TEXT,
    weight REAL NOT NULL DEFAULT 1,
    -- The Series as JSON.
    document TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS series_state ON series (state, ended);
CREATE TABLE IF NOT EXISTS round_robins (
    number INTEGER PRIMARY KEY,
    running INTEGER NOT NULL,
    document TEXT NOT NULL
);
";

/// A series with what the database says of it beside its document.
pub(super) struct Kept {
    pub series: Series,
    pub voided: Option<u64>,
    pub rated: Vec<(f64, f64)>,
}

pub(super) enum SeriesFilter {
    All,
    Running,
    Standalone,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Standing {
    pub id: i64,
    pub player: i64,
    /// 0 for none.
    pub coach: i64,
    pub rating: Rating,
    pub series: u32,
    pub wins: u32,
    pub ties: u32,
}

pub(super) fn number(id: &str) -> Option<i64> {
    let number = id.strip_prefix('s')?;
    (number.bytes().all(|b| b.is_ascii_digit()))
        .then(|| number.parse().ok())
        .flatten()
}

const STANDING: &str =
    "id, player, coach, rating, deviation, volatility, rated_at, series, wins, ties";

fn read_standing(row: &Row<'_>) -> rusqlite::Result<Standing> {
    Ok(Standing {
        id: row.get(0)?,
        player: row.get(1)?,
        coach: row.get(2)?,
        rating: Rating {
            rating: row.get(3)?,
            deviation: row.get(4)?,
            volatility: row.get(5)?,
            at: row.get::<_, i64>(6)? as u64,
        },
        series: row.get(7)?,
        wins: row.get(8)?,
        ties: row.get(9)?,
    })
}

const KEPT: &str = "document, voided, rated";

fn read_kept(row: &Row<'_>) -> rusqlite::Result<(String, Option<i64>, Option<String>)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
}

fn kept((document, voided, rated): (String, Option<i64>, Option<String>)) -> Result<Kept> {
    let broken = |e: serde_json::Error| Error::Storage(format!("reading a series: {e}"));
    Ok(Kept {
        series: serde_json::from_str(&document).map_err(broken)?,
        voided: voided.map(|v| v as u64),
        rated: match rated {
            Some(rated) => serde_json::from_str(&rated).map_err(broken)?,
            None => vec![],
        },
    })
}

/// The contestant `player` is with `coach`, made if there is none yet.
fn contestant(tx: &Transaction<'_>, player: i64, coach: i64) -> Result<i64> {
    let new = Rating::default();
    tx.execute(
        "INSERT OR IGNORE INTO series_contestants \
         (player, coach, rating, deviation, volatility, rated_at) VALUES (?1,?2,?3,?4,?5,?6)",
        params![
            player,
            coach,
            new.rating,
            new.deviation,
            new.volatility,
            new.at as i64
        ],
    )?;
    Ok(tx.query_row(
        "SELECT id FROM series_contestants WHERE player = ?1 AND coach = ?2",
        params![player, coach],
        |r| r.get(0),
    )?)
}

pub(super) fn write(tx: &Transaction<'_>, series: &Series) -> Result<()> {
    // A six-game meeting carries the same information as a full-length series.
    let weight = if series.round_robin.is_some() {
        (f64::from(series.settings.min_games) / 6.0).min(1.0)
    } else {
        1.0
    };
    let state = match series.stage {
        SeriesStage::Finished => "finished",
        SeriesStage::Cancelled => "cancelled",
        _ => "running",
    };
    let document = serde_json::to_string(series).map_err(|e| Error::Storage(e.to_string()))?;
    tx.execute(
        "INSERT INTO series (number, state, a, b, winner, ended, document, weight) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT (number) DO UPDATE SET \
         state = excluded.state, winner = excluded.winner, ended = excluded.ended, \
         document = excluded.document",
        params![
            number(&series.id),
            state,
            series.sides[0].contestant,
            series.sides[1].contestant,
            series.winner,
            series.ended.map(|e| e as i64),
            document,
            weight
        ],
    )?;
    Ok(())
}

/// Makes every contestant's rating what the finished series, voided ones aside, make it in
/// the order they ended.
fn rate(tx: &Transaction<'_>) -> Result<()> {
    type Finished = (i64, [i64; 2], Option<i64>, i64, f64);
    let finished: Vec<Finished> = tx
        .prepare(
            "SELECT number, a, b, winner, ended, weight FROM series \
             WHERE state = 'finished' AND voided IS NULL ORDER BY ended, number",
        )?
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                [r.get(1)?, r.get(2)?],
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut standings: HashMap<i64, (Rating, u32, u32, u32)> = HashMap::new();
    tx.execute("UPDATE series SET rated = NULL", [])?;
    for (number, sides, winner, ended, weight) in finished {
        let before = sides.map(|s| standings.entry(s).or_default().0);
        let ranks = match winner {
            None => [1, 1],
            Some(0) => [1, 2],
            Some(_) => [2, 1],
        };
        let after = rating::after_weighted_game(&before, &ranks, ended as u64 / 1000, weight);
        for i in 0..2 {
            let s = standings.entry(sides[i]).or_default();
            s.0 = after[i];
            s.1 += 1;
            s.2 += u32::from(winner == Some(i as i64));
            s.3 += u32::from(winner.is_none());
        }
        let rated = [0, 1].map(|i| (before[i].rating, after[i].rating));
        let rated = serde_json::to_string(&rated).map_err(|e| Error::Storage(e.to_string()))?;
        tx.execute(
            "UPDATE series SET rated = ?2 WHERE number = ?1",
            params![number, rated],
        )?;
    }
    let all: Vec<i64> = tx
        .prepare("SELECT id FROM series_contestants")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in all {
        let (r, series, wins, ties) = standings.remove(&id).unwrap_or_default();
        tx.execute(
            "UPDATE series_contestants SET rating = ?2, deviation = ?3, volatility = ?4, \
             rated_at = ?5, series = ?6, wins = ?7, ties = ?8 WHERE id = ?1",
            params![
                id,
                r.rating,
                r.deviation,
                r.volatility,
                r.at as i64,
                series,
                wins,
                ties
            ],
        )?;
    }
    Ok(())
}

pub(super) fn register(tx: &Transaction<'_>, sides: &mut [Contender]) -> Result<()> {
    for side in sides {
        let coach = side.coach.as_ref().map_or(0, |c| row_of(&c.user));
        side.contestant = contestant(tx, row_of(&side.player.user), coach)?;
    }
    Ok(())
}

pub(super) fn next(tx: &Transaction<'_>, name: &str) -> Result<i64> {
    Ok(tx.query_row(
        "INSERT INTO sequences (name, value) VALUES (?1, 1) \
         ON CONFLICT(name) DO UPDATE SET value = value + 1 RETURNING value",
        [name],
        |r| r.get(0),
    )?)
}

pub(super) fn start(
    tx: &Transaction<'_>,
    host: &str,
    sides: [Contender; 2],
    settings: SeriesSettings,
    round_robin: Option<MeetingRef>,
    now: u64,
) -> Result<Series> {
    let mut series = Series {
        id: format!("s{}", next(tx, "series")?),
        round_robin,
        host: host.into(),
        created: now,
        saved: now,
        settings,
        sides,
        stage: SeriesStage::Pick,
        turns: Default::default(),
        rounds: vec![],
        ended: None,
        winner: None,
        coach_rules: super::COACH_RULES,
    };
    series.begin_round(super::seeds(), super::tokens(), now);
    write(tx, &series)?;
    Ok(series)
}

fn event_number(id: &str) -> Option<i64> {
    let number = id.strip_prefix('r')?.parse().ok()?;
    (format!("r{number}") == id).then_some(number)
}

pub(super) fn write_event(tx: &Transaction<'_>, event: &Event) -> Result<()> {
    let document = serde_json::to_string(event).map_err(|e| Error::Storage(e.to_string()))?;
    tx.execute(
        "INSERT INTO round_robins (number, running, document) VALUES (?1,?2,?3) \
         ON CONFLICT (number) DO UPDATE SET running = excluded.running, document = excluded.document",
        params![event_number(&event.id), event.stage == RoundRobinStage::Running, document],
    )?;
    Ok(())
}

fn event(document: String) -> Result<Event> {
    serde_json::from_str(&document)
        .map_err(|e| Error::Storage(format!("reading a round robin: {e}")))
}

impl Db {
    pub(super) fn event(&self, id: &str) -> Result<Option<Event>> {
        self.read(|conn| {
            conn.query_row(
                "SELECT document FROM round_robins WHERE number = ?1",
                [event_number(id)],
                |r| r.get(0),
            )
            .optional()
        })?
        .map(event)
        .transpose()
    }

    pub(super) fn events(&self, running: bool, limit: usize) -> Result<Vec<Event>> {
        let documents = self.read(|conn| {
            conn.prepare_cached(
                "SELECT document FROM round_robins WHERE running = ?1 ORDER BY number DESC LIMIT ?2",
            )?.query_map(params![running, limit as i64], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        })?;
        documents.into_iter().map(event).collect()
    }

    /// Keeps `series` as it is now, and rates it once it is finished.
    pub(super) fn save_series(&self, series: &Series) -> Result<()> {
        self.transaction(|tx| {
            write(tx, series)?;
            match series.stage {
                SeriesStage::Finished => rate(tx),
                _ => Ok(()),
            }
        })
    }

    /// Takes a finished series out of the ratings. Whether it was in them.
    pub(super) fn void_series(&self, id: &str, at: u64) -> Result<bool> {
        self.transaction(|tx| {
            let voided = tx.execute(
                "UPDATE series SET voided = ?2 \
                 WHERE number = ?1 AND state = 'finished' AND voided IS NULL",
                params![number(id), at as i64],
            )?;
            if voided > 0 {
                rate(tx)?;
            }
            Ok(voided > 0)
        })
    }

    pub(super) fn series(&self, id: &str) -> Result<Option<Kept>> {
        self.read(|conn| {
            let sql = format!("SELECT {KEPT} FROM series WHERE number = ?1");
            conn.prepare_cached(&sql)?
                .query_row([number(id)], read_kept)
                .optional()
        })?
        .map(kept)
        .transpose()
    }

    /// Apply the format filter before the limit so a tournament cannot bury the other matches.
    pub(super) fn all_series(&self, filter: SeriesFilter, limit: usize) -> Result<Vec<Kept>> {
        let only = match filter {
            SeriesFilter::All => "",
            SeriesFilter::Running => "WHERE state = 'running'",
            SeriesFilter::Standalone => "WHERE json_extract(document, '$.round_robin') IS NULL",
        };
        let sql = format!("SELECT {KEPT} FROM series {only} ORDER BY number DESC LIMIT ?1");
        let rows = self.read(|conn| {
            conn.prepare_cached(&sql)?
                .query_map([limit as i64], read_kept)?
                .collect::<rusqlite::Result<Vec<_>>>()
        })?;
        rows.into_iter().map(kept).collect()
    }

    /// Every contestant that finished a series, best first.
    pub(super) fn series_standings(&self) -> Result<Vec<Standing>> {
        self.read(|conn| {
            let sql = format!(
                "SELECT {STANDING} FROM series_contestants WHERE series > 0 \
                 ORDER BY rating DESC, id"
            );
            conn.prepare_cached(&sql)?
                .query_map([], read_standing)?
                .collect()
        })
    }
}
