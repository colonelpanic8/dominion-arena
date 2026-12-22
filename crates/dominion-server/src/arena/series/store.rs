//! Series in the database: each as one JSON document with what lists and ratings need
//! beside it, and the contestants with their ratings.

use super::super::db::Db;
use super::super::{Error, Result};
use super::state::Series;
use crate::rating::{self, Rating};
use dominion_protocol::series::SeriesStage;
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
    -- The Series as JSON.
    document TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS series_state ON series (state, ended);
";

/// A series with what the database says of it beside its document.
pub(super) struct Kept {
    pub series: Series,
    pub voided: Option<u64>,
    pub rated: Vec<(f64, f64)>,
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

fn write(tx: &Transaction<'_>, series: &Series) -> Result<()> {
    let state = match series.stage {
        SeriesStage::Finished => "finished",
        SeriesStage::Cancelled => "cancelled",
        _ => "running",
    };
    let document = serde_json::to_string(series).map_err(|e| Error::Storage(e.to_string()))?;
    tx.execute(
        "INSERT INTO series (number, state, a, b, winner, ended, document) \
         VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT (number) DO UPDATE SET \
         state = excluded.state, winner = excluded.winner, ended = excluded.ended, \
         document = excluded.document",
        params![
            number(&series.id),
            state,
            series.sides[0].contestant,
            series.sides[1].contestant,
            series.winner,
            series.ended.map(|e| e as i64),
            document
        ],
    )?;
    Ok(())
}

/// Makes every contestant's rating what the finished series, voided ones aside, make it in
/// the order they ended.
fn rate(tx: &Transaction<'_>) -> Result<()> {
    type Finished = (i64, [i64; 2], Option<i64>, i64);
    let finished: Vec<Finished> = tx
        .prepare(
            "SELECT number, a, b, winner, ended FROM series \
             WHERE state = 'finished' AND voided IS NULL ORDER BY ended, number",
        )?
        .query_map([], |r| {
            Ok((r.get(0)?, [r.get(1)?, r.get(2)?], r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut standings: HashMap<i64, (Rating, u32, u32, u32)> = HashMap::new();
    tx.execute("UPDATE series SET rated = NULL", [])?;
    for (number, sides, winner, ended) in finished {
        let before = sides.map(|s| standings.entry(s).or_default().0);
        let ranks = match winner {
            None => [1, 1],
            Some(0) => [1, 2],
            Some(_) => [2, 1],
        };
        let after = rating::after_game(&before, &ranks, ended as u64 / 1000);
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

impl Db {
    /// Keeps a new series, which `make` makes of its id and its contestants' rows, for the
    /// players and coaches (0: none) at account rows `sides`.
    pub(super) fn add_series(
        &self,
        sides: [(i64, i64); 2],
        make: impl FnOnce(String, [i64; 2]) -> Series,
    ) -> Result<Series> {
        self.transaction(|tx| {
            tx.execute(
                "INSERT INTO sequences (name, value) VALUES ('series', 1) \
                 ON CONFLICT(name) DO UPDATE SET value = value + 1",
                [],
            )?;
            let number: i64 = tx.query_row(
                "SELECT value FROM sequences WHERE name = 'series'",
                [],
                |r| r.get(0),
            )?;
            let [a, b] = sides;
            let contestants = [contestant(tx, a.0, a.1)?, contestant(tx, b.0, b.1)?];
            let series = make(format!("s{number}"), contestants);
            write(tx, &series)?;
            Ok(series)
        })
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

    /// The last `limit` series, newest first; or only those still running.
    pub(super) fn all_series(&self, running: bool, limit: usize) -> Result<Vec<Kept>> {
        let only = if running {
            "WHERE state = 'running'"
        } else {
            ""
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
