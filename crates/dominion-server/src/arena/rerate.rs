//! Voiding rated games, or rating unrated ones: their records are marked so, and every
//! rating is worked out again from the rated records, in the order the games ended.

use super::db::{self, Standing};
use super::{Arena, Error, Result, pool};
use crate::hub::now_ms;
use crate::rating::{self, Rating};
use dominion_protocol::lobby::{GameRecord, Pool};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// How to void games.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoidHow {
    /// Only say what would change.
    pub dry_run: bool,
    /// Only mark games voided that a void made unrated before it kept that: they change
    /// no rating, only the games and wins they still count in.
    pub record_only: bool,
}

/// What a void changed, or would.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Voided {
    pub games: Vec<String>,
    /// Each rating that changes: whose, in which card pool, then before and after.
    pub ratings: Vec<(String, String, f64, f64)>,
    /// Each account the games counted for: its name, then the games and wins taken off
    /// its tally of every game.
    #[serde(default)]
    pub tallies: Vec<(String, u32, u32)>,
}

/// A seat given an account when its game is rated: `rate_games`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seating {
    pub game: String,
    pub seat: u8,
    /// The account's name.
    pub account: String,
}

/// What rating games changed, or would.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rerated {
    pub games: Vec<String>,
    /// Each rating that changes: whose, in which card pool, then before and after.
    pub ratings: Vec<(String, String, f64, f64)>,
    /// Each account the games now count for that they didn't: its name, then the games
    /// and wins added to its tally of every game.
    pub tallies: Vec<(String, u32, u32)>,
}

/// Accounts' standings by account (or account gone, as `gone:name`), then pool. Pools go by
/// their slugs here, so that ratings in one no longer there can still be checked.
type Standings = HashMap<(String, String), Standing>;

/// The pool each record is rated in.
fn pools_of(played: &[(GameRecord, Vec<String>)]) -> Vec<String> {
    let pool = |r: &GameRecord| r.pool.unwrap_or_default().to_string();
    played.iter().map(|(r, _)| pool(r)).collect()
}

/// Each account's id with every pool any of `standings` has a rating in.
fn everywhere<'a>(
    accounts: &'a [db::Rated],
    standings: &[&Standings],
) -> Vec<(&'a db::Rated, String)> {
    let mut pools: BTreeSet<&String> = accounts.iter().flat_map(|a| a.standings.keys()).collect();
    pools.extend(
        standings
            .iter()
            .flat_map(|s| s.keys())
            .map(|(_, pool)| pool),
    );
    (accounts.iter())
        .flat_map(|a| pools.iter().map(move |p| (a, p.to_string())))
        .collect()
}

/// How far a rating kept may be from the one worked out again: the records keep them
/// as JSON, which may not give back the last bit.
const EPSILON: f64 = 1e-6;

impl Arena {
    /// Copy only the point estimate of the Wide rating, keeping a fresh agent's
    /// uncertainty and tallies.
    pub fn seed_agent_rating(&self, agent: &str, from: &str) -> Result<f64> {
        let source = self.account_id(from)?.0;
        self.summon(agent)?;
        let target = self.account_id(agent)?.0;
        let rating = self.db.transaction(|tx| {
            let get = |id: &str| {
                db::user_in(tx, id)?
                    .ok_or_else(|| Error::NotFound("account no longer exists".into()))
            };
            let source = get(&source)?;
            let target = get(&target)?;
            let from = source.standing(Pool::Wide);
            if from.games == 0 {
                return super::bad("the source has no rated games");
            }
            if !matches!(target.login, super::Login::House)
                || target.standing(Pool::Wide).games != 0
            {
                return super::conflict("only a house agent without rated games can be seeded");
            }
            db::seed_rating(tx, &target.id, from.rating.rating)?;
            Ok(from.rating.rating)
        })?;
        self.bump();
        Ok(rating)
    }

    /// Sorts the rated games into the card pools there are, if those have changed since they
    /// last were, and gives every account the ratings that makes. The ratings must be what
    /// the records make them, as for a void.
    pub(super) fn sort_past_games(&self) -> Result<()> {
        let sorted = self.db.transaction(|tx| {
            let definition = pool::definition();
            if db::sorted_into(tx)?.as_ref() == Some(&definition) {
                return Ok(None);
            }
            let mut played = db::arena_records(tx)?;
            let accounts = db::ratings(tx)?;
            let names: HashMap<&str, &str> = (accounts.iter())
                .map(|a| (a.id.as_str(), a.name.as_str()))
                .collect();
            let keys = rated_keys(&played, &names)?;
            let at = now_ms();
            let mut named = db::named_pools(tx)?;
            let old: Vec<String> = (played.iter())
                .map(|(r, _)| named.remove(&r.game_id).unwrap_or_default())
                .collect();
            let kept = kept_standings(&mut played, &keys, &old, &accounts, at)?;
            let mut counts: BTreeMap<Pool, usize> = BTreeMap::new();
            for (record, _) in played.iter_mut().filter(|(r, _)| r.rated) {
                let pool = pool::of_dealt(&record.kingdom, &record.landscapes);
                record.pool = Some(pool);
                *counts.entry(pool).or_default() += 1;
            }
            let new = pools_of(&played);
            let none = HashSet::new();
            let after = replay(&mut played, &keys, &new, &accounts, &none, at, false)
                .map_err(Error::Conflict)?;
            apply_ratings(tx, &accounts, &kept, &after, false)?;
            for (record, _) in &played {
                db::set_record(tx, record)?;
            }
            db::set_sorted_into(tx, &definition)?;
            Ok(Some(counts))
        })?;
        if let Some(counts) = sorted.filter(|c| !c.is_empty()) {
            let counts: Vec<String> = (counts.iter())
                .map(|(pool, n)| format!("{n} in {}", pool.name()))
                .collect();
            eprintln!(
                "dominion: past rated games by card pool: {}",
                counts.join(", ")
            );
            self.invalidate_stats();
        }
        Ok(())
    }

    /// Voids `games`, rated games: marks them so, takes them off their players' tallies,
    /// and makes every rating what the other rated games make it. Refuses unless the
    /// records as they stand give exactly the ratings kept, so that nothing the records
    /// don't say is lost.
    pub fn void_ratings(&self, games: &[String], how: VoidHow) -> Result<Voided> {
        let void: HashSet<&str> = games.iter().map(String::as_str).collect();
        let at = now_ms();
        let dry_run = how.dry_run;
        let voided = self.db.transaction(|tx| {
            let mut played = db::arena_records(tx)?;
            let accounts = db::ratings(tx)?;
            let names: HashMap<&str, &str> = (accounts.iter())
                .map(|a| (a.id.as_str(), a.name.as_str()))
                .collect();
            for id in &void {
                let Some((r, _)) = played.iter_mut().find(|(r, _)| r.game_id == *id) else {
                    return Err(Error::NotFound(format!("no record of game {id}")));
                };
                let refused = match (r.voided, r.rated, how.record_only) {
                    (Some(_), ..) => Some("is voided already"),
                    (None, true, false) | (None, false, true) => None,
                    (None, false, false) => Some("is not rated"),
                    (None, true, true) => Some("is rated: void it without --record-only"),
                };
                let refused = match &r.series {
                    Some(_) => Some("is a game of a series, which is rated as a whole"),
                    None => refused,
                };
                if let Some(why) = refused {
                    return Err(Error::Conflict(format!("{id} {why}")));
                }
                if how.record_only {
                    if r.players.iter().any(|p| p.kind.is_none()) {
                        return Err(Error::Conflict(format!(
                            "{id} has a seat of no account: it was never rated"
                        )));
                    }
                    r.voided = Some(at);
                    if !dry_run {
                        db::set_record(tx, r)?;
                    }
                }
            }
            let tallies = untally(tx, &played, &void, &names, dry_run)?;
            if how.record_only {
                return Ok(Voided {
                    games: games.to_vec(),
                    ratings: vec![],
                    tallies,
                });
            }
            let keys = rated_keys(&played, &names)?;
            let pools = pools_of(&played);
            let kept = kept_standings(&mut played, &keys, &pools, &accounts, at)?;
            let after = replay(&mut played, &keys, &pools, &accounts, &void, at, false)
                .map_err(Error::Conflict)?;
            let ratings = apply_ratings(tx, &accounts, &kept, &after, dry_run)?;
            if !dry_run {
                for (record, _) in &played {
                    db::set_record(tx, record)?;
                }
            }
            Ok(Voided {
                games: games.to_vec(),
                ratings,
                tallies,
            })
        })?;
        if !dry_run {
            for id in games {
                self.hub.void(id, at);
            }
            self.revise_matches(games);
            self.invalidate_stats();
            self.bump();
        }
        Ok(voided)
    }

    /// Rates finished unrated (or voided) games: gives the seats in `seats` their
    /// accounts, counts the games for every account they didn't count for, and makes every
    /// rating what the rated games, these among them, make it, played again in the order
    /// they ended. A voided game's seat may be given another account. Every seat must end
    /// with an account of its own. Refuses unless the
    /// records as they stand give exactly the ratings kept.
    pub fn rate_games(
        &self,
        games: &[String],
        seats: &[Seating],
        dry_run: bool,
    ) -> Result<Rerated> {
        if let Some(s) = seats.iter().find(|s| !games.contains(&s.game)) {
            return Err(Error::BadRequest(format!(
                "a seat of {}, which is not one of the games to rate",
                s.game
            )));
        }
        let at = now_ms();
        let mut owners: HashMap<String, Vec<(u8, String)>> = HashMap::new();
        let rerated = self.db.transaction(|tx| {
            owners.clear();
            let mut played = db::arena_records(tx)?;
            let accounts = db::ratings(tx)?;
            let names: HashMap<&str, &str> = (accounts.iter())
                .map(|a| (a.id.as_str(), a.name.as_str()))
                .collect();
            let keys = rated_keys(&played, &names)?;
            let pools = pools_of(&played);
            let kept = kept_standings(&mut played, &keys, &pools, &accounts, at)?;
            let mut tallies: Vec<(String, u32, u32)> = vec![];
            let mut joined: Vec<(String, String, u64)> = vec![];
            let mut left: Vec<(String, String)> = vec![];
            for id in games {
                let Some((r, users)) = played.iter_mut().find(|(r, _)| r.game_id == *id) else {
                    return Err(Error::NotFound(format!("no record of game {id}")));
                };
                if r.rated {
                    return Err(Error::Conflict(format!("{id} is rated already")));
                }
                if r.series.is_some() {
                    return Err(Error::Conflict(format!(
                        "{id} is a game of a series, which is rated as a whole"
                    )));
                }
                // An unrated game counted for its accounts when it ended; a voided one no
                // longer does.
                let counted: Vec<bool> = (r.players.iter())
                    .map(|p| p.kind.is_some() && r.voided.is_none())
                    .collect();
                // A voided game was rated, so it can say who played each seat.
                let old_keys = match r.voided {
                    Some(_) => seat_keys(r, users, &names).map_err(Error::Conflict)?,
                    None => vec![],
                };
                for s in seats.iter().filter(|s| s.game == *id) {
                    let Some(i) = r.players.iter().position(|p| p.seat == s.seat) else {
                        return Err(Error::BadRequest(format!("{id} has no seat {}", s.seat)));
                    };
                    let p = &mut r.players[i];
                    if p.kind.is_some() {
                        // Its account still counts it unless it is voided.
                        if r.voided.is_none() {
                            return Err(Error::Conflict(format!(
                                "{id}'s seat {} has an account already: void the game to \
                                 give it another",
                                s.seat
                            )));
                        }
                        if let Some(old) = old_keys.get(i).cloned().flatten() {
                            users.retain(|u| *u != old);
                            left.push((old, id.clone()));
                        }
                    }
                    let found = (accounts.iter())
                        .find(|a| a.name.eq_ignore_ascii_case(&s.account))
                        .ok_or_else(|| {
                            Error::NotFound(format!("nobody is called {}", s.account))
                        })?;
                    let user = db::user_in(tx, &found.id)?.ok_or_else(|| {
                        Error::NotFound(format!("nobody is called {}", s.account))
                    })?;
                    p.kind = Some(user.kind());
                    p.user = Some(user.name.clone()).filter(|n| *n != p.name);
                    p.owner = (user.owner())
                        .and_then(|o| names.get(o))
                        .map(|n| n.to_string());
                    users.push(user.id.clone());
                    joined.push((user.id.clone(), id.clone(), r.ended));
                    owners
                        .entry(id.clone())
                        .or_default()
                        .push((s.seat, user.id.clone()));
                }
                if let Some(p) = r.players.iter().find(|p| p.kind.is_none()) {
                    return Err(Error::Conflict(format!(
                        "{id}'s seat {} ({}) has no account: give it one",
                        p.seat, p.name
                    )));
                }
                let seated = seat_keys(r, users, &names).map_err(Error::Conflict)?;
                let distinct: HashSet<&Option<String>> = seated.iter().collect();
                if distinct.len() != seated.len() {
                    return Err(Error::Conflict(format!(
                        "{id} has one account in two seats"
                    )));
                }
                let won = r.players.iter().filter(|p| p.rank == 1).count() < r.players.len();
                for (i, p) in r.players.iter().enumerate() {
                    let Some((key, name)) = (seated[i].as_deref())
                        .filter(|_| !counted[i])
                        .and_then(|k| names.get(k).map(|n| (k, n)))
                    else {
                        continue;
                    };
                    let win = won && p.rank == 1;
                    match tallies.iter_mut().find(|(n, ..)| n == name) {
                        Some(t) => (t.1, t.2) = (t.1 + 1, t.2 + u32::from(win)),
                        None => tallies.push((name.to_string(), 1, u32::from(win))),
                    }
                    if !dry_run {
                        let t = db::Tally {
                            user: key,
                            win,
                            tie: !won,
                            rating: None,
                        };
                        db::tally(tx, &t)?;
                    }
                }
                r.rated = true;
                r.voided = None;
                r.pool = r
                    .pool
                    .or_else(|| Some(pool::of_dealt(&r.kingdom, &r.landscapes)));
            }
            let keys = rated_keys(&played, &names)?;
            let pools = pools_of(&played);
            let none = HashSet::new();
            let after = replay(&mut played, &keys, &pools, &accounts, &none, at, false)
                .map_err(Error::Conflict)?;
            let ratings = apply_ratings(tx, &accounts, &kept, &after, dry_run)?;
            if !dry_run {
                for (record, _) in &played {
                    db::set_record(tx, record)?;
                }
                for (user, game) in &left {
                    db::remove_player(tx, user, game)?;
                }
                for (user, game, ended) in &joined {
                    db::add_player(tx, user, *ended, game)?;
                }
            }
            Ok(Rerated {
                games: games.to_vec(),
                ratings,
                tallies,
            })
        })?;
        if !dry_run {
            for id in games {
                self.hub
                    .rate(id, owners.get(id).map(Vec::as_slice).unwrap_or_default());
            }
            self.revise_matches(games);
            self.invalidate_stats();
            self.bump();
        }
        Ok(rerated)
    }
}

/// Whose rating each seat of every record moves. Only a rated game moves a rating: an
/// unrated one needs no account per seat, and one whose accounts were renamed since can't
/// always say which.
fn rated_keys(
    played: &[(GameRecord, Vec<String>)],
    names: &HashMap<&str, &str>,
) -> Result<Vec<Vec<Option<String>>>> {
    (played.iter())
        .map(|(record, users)| match record.rated {
            true => seat_keys(record, users, names),
            false => Ok(vec![None; record.players.len()]),
        })
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Error::Conflict)
}

/// The standing of every account as the rated records make it, refused unless it is
/// exactly the standing each account keeps, so that nothing the records don't say is lost.
fn kept_standings(
    played: &mut [(GameRecord, Vec<String>)],
    keys: &[Vec<Option<String>>],
    pools: &[String],
    accounts: &[db::Rated],
    at: u64,
) -> Result<Standings> {
    let none = HashSet::new();
    let kept = replay(played, keys, pools, accounts, &none, at, true).map_err(Error::Conflict)?;
    for (a, pool) in everywhere(accounts, &[&kept]) {
        let stored = a.standings.get(&pool).copied().unwrap_or_default();
        let expected = (kept.get(&(a.id.clone(), pool)).copied()).unwrap_or_default();
        if !same(stored, expected) {
            return Err(Error::Conflict(format!(
                "{}'s rating is not what the records make it ({:.2} kept, {:.2} \
                 from the records): nothing changed",
                a.name, stored.rating.rating, expected.rating.rating
            )));
        }
    }
    Ok(kept)
}

/// Sets each account's standings from `kept` to `after` where they change; with `dry_run`,
/// only says so. Each such account's name and pool, then its rating before and after.
fn apply_ratings(
    tx: &rusqlite::Transaction<'_>,
    accounts: &[db::Rated],
    kept: &Standings,
    after: &Standings,
    dry_run: bool,
) -> Result<Vec<(String, String, f64, f64)>> {
    let mut changed = vec![];
    for (a, pool) in everywhere(accounts, &[kept, after]) {
        let key = (a.id.clone(), pool);
        let (old, new) = (kept.get(&key), after.get(&key));
        if old == new {
            continue;
        }
        let new = new.copied().unwrap_or_default();
        let old = old.copied().unwrap_or_default();
        if !dry_run {
            db::set_rating(tx, &a.id, &key.1, &new)?;
        }
        changed.push((a.name.clone(), key.1, old.rating.rating, new.rating.rating));
    }
    Ok(changed)
}

/// Takes the games `void` of `played` off the tallies of the accounts that played them, as
/// they were counted when each ended; with `dry_run`, only says so. Each account's name,
/// games and wins taken off.
fn untally(
    tx: &rusqlite::Transaction<'_>,
    played: &[(GameRecord, Vec<String>)],
    void: &HashSet<&str>,
    names: &HashMap<&str, &str>,
    dry_run: bool,
) -> Result<Vec<(String, u32, u32)>> {
    let mut off: Vec<(String, u32, u32)> = vec![];
    for (record, users) in played {
        if !void.contains(record.game_id.as_str()) {
            continue;
        }
        let keys = seat_keys(record, users, names).map_err(Error::Conflict)?;
        let won = record.players.iter().any(|p| p.rank != 1);
        for (p, key) in record.players.iter().zip(keys) {
            let Some(name) = key.as_deref().and_then(|k| names.get(k)) else {
                continue;
            };
            let key = key.as_deref().unwrap_or_default();
            let win = u32::from(won && p.rank == 1);
            match off.iter_mut().find(|(n, ..)| n == name) {
                Some(t) => (t.1, t.2) = (t.1 + 1, t.2 + win),
                None => off.push((name.to_string(), 1, win)),
            }
            if !dry_run {
                db::untally(tx, key, win == 1)?;
            }
        }
    }
    Ok(off)
}

fn same(a: Standing, b: Standing) -> bool {
    let close = |x: f64, y: f64| (x - y).abs() <= EPSILON;
    close(a.rating.rating, b.rating.rating)
        && close(a.rating.deviation, b.rating.deviation)
        && close(a.rating.volatility, b.rating.volatility)
        && a.rating.at == b.rating.at
        && (a.games, a.wins, a.ties) == (b.games, b.wins, b.ties)
}

/// Whose rating each seat of `record` moves: the account of `users` (those that played
/// it) with the seat's account name, else the one account left; a seat whose account is
/// gone keeps a rating of its own by name. A seat without an account has none.
fn seat_keys(
    record: &GameRecord,
    users: &[String],
    names: &HashMap<&str, &str>,
) -> std::result::Result<Vec<Option<String>>, String> {
    let account = |p: &dominion_protocol::lobby::RecordPlayer| {
        p.kind
            .map(|_| p.user.clone().unwrap_or_else(|| p.name.clone()))
    };
    let mut left: Vec<&String> = users.iter().collect();
    let mut keys: Vec<Option<String>> = record.players.iter().map(|_| None).collect();
    for (i, p) in record.players.iter().enumerate() {
        let Some(name) = account(p) else { continue };
        let found = left.iter().position(|u| {
            names
                .get(u.as_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(&name))
        });
        if let Some(at) = found {
            keys[i] = Some(left.remove(at).clone());
        }
    }
    let unmatched: Vec<usize> = (0..keys.len())
        .filter(|&i| keys[i].is_none() && account(&record.players[i]).is_some())
        .collect();
    match (unmatched.as_slice(), left.as_slice()) {
        ([], _) => {}
        ([seat], [user]) => keys[*seat] = Some((*user).clone()),
        (seats, []) => {
            for &i in seats {
                let name = account(&record.players[i]).unwrap_or_default();
                keys[i] = Some(format!("gone:{}", name.to_lowercase()));
            }
        }
        _ => {
            return Err(format!(
                "can't tell which account played which seat of {}",
                record.game_id
            ));
        }
    }
    Ok(keys)
}

/// Plays the rated records again but `void`'s, each in its pool of `pools`, from fresh ratings,
/// giving each its players' ratings before and after and voiding `void`'s at `at`. With `check`,
/// changes nothing and fails at the first rating a record keeps that isn't the one
/// worked out.
fn replay(
    played: &mut [(GameRecord, Vec<String>)],
    keys: &[Vec<Option<String>>],
    pools: &[String],
    accounts: &[db::Rated],
    void: &HashSet<&str>,
    at: u64,
    check: bool,
) -> std::result::Result<Standings, String> {
    let mut standings = HashMap::new();
    for account in accounts {
        if let Some(rating) = account.seed {
            standings.insert(
                (account.id.clone(), Pool::Wide.to_string()),
                Standing {
                    rating: Rating {
                        rating,
                        ..Rating::default()
                    },
                    ..Standing::default()
                },
            );
        }
    }
    for (((record, _), keys), pool) in played.iter_mut().zip(keys).zip(pools) {
        if !record.rated {
            continue;
        }
        if void.contains(record.game_id.as_str()) {
            record.rated = false;
            record.voided = Some(at);
            for p in &mut record.players {
                p.rating = None;
            }
            continue;
        }
        let keys: Option<Vec<(String, String)>> = (keys.iter())
            .map(|k| k.clone().map(|k| (k, pool.clone())))
            .collect();
        let Some(keys) = keys else {
            return Err(format!(
                "{} is rated with a seat of no account",
                record.game_id
            ));
        };
        let before: Vec<Rating> = (keys.iter())
            .map(|k| standings.get(k).map(|s| s.rating).unwrap_or_default())
            .collect();
        let ranks: Vec<u32> = record.players.iter().map(|p| p.rank).collect();
        let after = rating::after_game(&before, &ranks, record.ended / 1000);
        let won = ranks.iter().filter(|&&r| r == 1).count() < ranks.len();
        for (i, p) in record.players.iter_mut().enumerate() {
            let pair = (before[i].rating, after[i].rating);
            if check {
                let close = |(a, b): (f64, f64)| {
                    (a - pair.0).abs() <= EPSILON && (b - pair.1).abs() <= EPSILON
                };
                if !p.rating.is_some_and(close) {
                    return Err(format!(
                        "{}'s record doesn't give {} the rating the records before it make: \
                         nothing changed",
                        record.game_id, p.name
                    ));
                }
            } else {
                p.rating = Some(pair);
            }
            let s = standings.entry(keys[i].clone()).or_default();
            s.rating = after[i];
            s.games += 1;
            s.wins += u32::from(p.rank == 1 && won);
            s.ties += u32::from(!won);
        }
    }
    Ok(standings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::Login;
    use crate::hub::Hub;
    use dominion_protocol::lobby::{
        HistoryQuery, LeaderboardQuery, RecordPlayer, Source, UserKind, Venue,
    };
    use std::sync::Arc;

    fn seat(name: &str, rank: u32) -> RecordPlayer {
        RecordPlayer {
            seat: 0,
            name: name.into(),
            kind: Some(UserKind::Bot),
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
        }
    }

    /// Records rated games as the server does when they end: Ada and Bo, Bo and Cy, Ada
    /// and Cy, each won by the first named.
    fn arena() -> Arc<Arena> {
        let arena = Arena::open(Arc::new(Hub::default()), Default::default()).unwrap();
        let ids: Vec<String> = ["Ada", "Bo", "Cy"]
            .iter()
            .map(|n| arena.db.add_user(n, &Login::House, 0).unwrap().id)
            .collect();
        for (n, (a, b)) in [(0, 1), (1, 2), (0, 2)].into_iter().enumerate() {
            arena
                .db
                .transaction(|tx| {
                    let users = [&ids[a], &ids[b]];
                    let mut accounts = vec![];
                    for u in users {
                        accounts.push(db::user_in(tx, u)?.unwrap());
                    }
                    let before: Vec<Rating> = accounts
                        .iter()
                        .map(|u| u.standing(Pool::Wide).rating)
                        .collect();
                    let ended = (n as u64 + 1) * 86_400_000;
                    let after = rating::after_game(&before, &[1, 2], ended / 1000);
                    let mut record = GameRecord {
                        game_id: format!("g{}", n + 1),
                        started: 0,
                        ended,
                        source: Source::Direct,
                        series: None,
                        match_game: None,
                        rated: true,
                        pool: None,
                        voided: None,
                        reason: String::new(),
                        kingdom: vec![],
                        landscapes: vec![],
                        others: vec![],
                        featured: None,
                        emptied: vec![],
                        players: vec![seat(&accounts[0].name, 1), seat(&accounts[1].name, 2)],
                        seed: None,
                        version: None,
                    };
                    for i in 0..2 {
                        record.players[i].rating = Some((before[i].rating, after[i].rating));
                        db::tally(
                            tx,
                            &db::Tally {
                                user: users[i],
                                win: i == 0,
                                tie: false,
                                rating: Some((Pool::Wide, after[i])),
                            },
                        )?;
                    }
                    let users: Vec<Option<String>> = users.map(|u| Some(u.clone())).to_vec();
                    db::add_record(tx, Venue::Arena, &record, &users)
                })
                .unwrap();
        }
        arena
    }

    fn standing(arena: &Arena, name: &str) -> (f64, u32, u32) {
        standing_in(arena, Pool::Wide, name)
    }

    fn standing_in(arena: &Arena, pool: Pool, name: &str) -> (f64, u32, u32) {
        let u = arena.db.user_by_name(name).unwrap().unwrap();
        let s = u.standing(pool);
        (s.rating.rating, s.games, s.wins)
    }

    /// An account's tally of every game: games, wins.
    fn tally(arena: &Arena, name: &str) -> (u32, u32) {
        let u = arena.db.user_by_name(name).unwrap().unwrap();
        (u.games, u.wins)
    }

    const VOID: VoidHow = VoidHow {
        dry_run: false,
        record_only: false,
    };

    fn record(arena: &Arena, id: &str) -> GameRecord {
        let games = arena
            .db
            .games(Venue::Arena, None, &u64::MAX.into(), 10)
            .unwrap();
        games.into_iter().find(|g| g.game_id == id).unwrap()
    }

    /// The games the history lists, newest first, asked for only the rated ones or with the
    /// voided ones too; and the voided ones among them.
    fn listed(arena: &Arena, rated: bool, voided: bool) -> (Vec<String>, Vec<String>) {
        let q = HistoryQuery {
            rated,
            voided,
            ..HistoryQuery::default()
        };
        let games = arena.history(&q).unwrap().games;
        let ids = |voided: bool| {
            (games.iter())
                .filter(|g| !voided || g.voided.is_some())
                .map(|g| g.id.clone())
                .collect()
        };
        (ids(false), ids(true))
    }

    #[test]
    fn agent_seed_survives_rating_and_voiding_its_first_game() {
        let arena = arena();
        arena.db.add_user("New", &Login::House, 0).unwrap();
        let seed = standing(&arena, "Ada").0;
        assert_ne!(seed, Rating::default().rating);
        assert!(arena.seed_agent_rating("Bo", "Ada").is_err());
        assert_eq!(arena.seed_agent_rating("New", "Ada").unwrap(), seed);
        assert!(arena.seed_agent_rating("New", "Bo").is_err());
        let fresh = Rating {
            rating: seed,
            ..Rating::default()
        };
        let new = arena.db.user_by_name("New").unwrap().unwrap();
        assert_eq!(new.standing(Pool::Wide).rating, fresh);
        arena.void_ratings(&["g1".into()], VOID).unwrap();
        let seat = Seating {
            game: "g1".into(),
            seat: 0,
            account: "New".into(),
        };
        arena.rate_games(&["g1".into()], &[seat], false).unwrap();
        assert_eq!(record(&arena, "g1").players[0].rating.unwrap().0, seed);
        arena.void_ratings(&["g1".into()], VOID).unwrap();
        assert_eq!(standing(&arena, "New"), (seed, 0, 0));
        let new = arena.db.user_by_name("New").unwrap().unwrap();
        assert_eq!(new.standing(Pool::Wide).rating, fresh);
    }

    #[test]
    fn voiding_a_game_rates_the_rest_as_if_it_never_was() {
        let arena = arena();
        let bo = standing(&arena, "Bo");
        let dry = VoidHow {
            dry_run: true,
            ..VOID
        };
        let dry = arena.void_ratings(&["g1".into()], dry).unwrap();
        assert_eq!(standing(&arena, "Bo"), bo);
        assert_eq!(record(&arena, "g1").voided, None);
        assert_eq!(
            (tally(&arena, "Ada"), tally(&arena, "Bo")),
            ((2, 2), (2, 1))
        );
        let voided = arena.void_ratings(&["g1".into()], VOID).unwrap();
        assert_eq!(voided, dry);
        // Without g1, Bo's first game is g2, from a fresh rating, and Ada's is g3.
        let (fresh, cy) = (Rating::default(), Rating::default());
        let g2 = rating::after_game(&[fresh, cy], &[1, 2], 2 * 86_400);
        let g3 = rating::after_game(&[fresh, g2[1]], &[1, 2], 3 * 86_400);
        assert_eq!(standing(&arena, "Bo"), (g2[0].rating, 1, 1));
        assert_eq!(standing(&arena, "Ada"), (g3[0].rating, 1, 1));
        assert_eq!(standing(&arena, "Cy"), (g3[1].rating, 2, 0));
        // Off every tally too: Ada won g1, Bo lost it.
        assert_eq!(
            (tally(&arena, "Ada"), tally(&arena, "Bo")),
            ((1, 1), (1, 1))
        );
        assert_eq!(tally(&arena, "Cy"), (2, 0));
        let mut off = voided.tallies.clone();
        off.sort();
        assert_eq!(off, [("Ada".into(), 1, 1), ("Bo".into(), 1, 0)]);
        let g1 = record(&arena, "g1");
        assert!(!g1.rated && g1.voided.is_some());
        assert!(g1.players.iter().all(|p| p.rating.is_none()));
        let g3r = record(&arena, "g3");
        assert_eq!(g3r.players[0].rating, Some((fresh.rating, g3[0].rating)));
        assert!(matches!(
            arena.void_ratings(&["g1".into()], VOID),
            Err(Error::Conflict(_))
        ));
        // Out of the rated games and, unless asked for, every list; marked voided when it is.
        assert_eq!(listed(&arena, true, true).0, ["g3", "g2"]);
        assert_eq!(
            listed(&arena, false, false),
            (vec!["g3".into(), "g2".into()], vec![])
        );
        assert_eq!(
            listed(&arena, false, true),
            (
                vec!["g3".into(), "g2".into(), "g1".into()],
                vec!["g1".into()]
            )
        );
        let ada = arena.profile("Ada").unwrap();
        assert_eq!((ada.rating.games, ada.rating.wins), (1, 1));
        assert_eq!((ada.stats.games, ada.stats.wins), (1, 1));
        assert!(ada.recent.iter().all(|g| g.id != "g1"));
        assert_eq!(ada.rating_history.len(), 1);
        let q = HistoryQuery {
            voided: true,
            ..HistoryQuery::default()
        };
        let all = arena.history(&q).unwrap().games;
        let shown = all.iter().find(|g| g.id == "g1").unwrap();
        assert!(shown.players.iter().all(|p| p.rating.is_none()));
    }

    #[test]
    fn an_unrated_game_whose_accounts_were_renamed_doesnt_stop_a_void() {
        let arena = arena();
        let ids = ["Ada", "Bo"].map(|n| arena.db.user_by_name(n).unwrap().unwrap().id);
        // Played as Ada and Bo under names they no longer have, unrated.
        let old = GameRecord {
            rated: false,
            players: vec![seat("Ada 1.0", 1), seat("Bo 1.0", 2)],
            ..record(&arena, "g1")
        };
        let old = GameRecord {
            game_id: "g0".into(),
            ended: 1,
            ..old
        };
        let users = ids.map(Some).to_vec();
        (arena.db)
            .transaction(|tx| db::add_record(tx, Venue::Arena, &old, &users))
            .unwrap();
        arena.void_ratings(&["g1".into()], VOID).unwrap();
        assert!(record(&arena, "g1").voided.is_some());
    }

    #[test]
    fn a_game_voided_before_voids_were_kept_is_marked_without_rerating() {
        let arena = arena();
        arena.void_ratings(&["g1".into()], VOID).unwrap();
        // As a void left it before it kept when: only unrated, and still on the tallies.
        let mut g1 = record(&arena, "g1");
        g1.voided = None;
        let ids = ["Ada", "Bo"].map(|n| arena.db.user_by_name(n).unwrap().unwrap().id);
        arena
            .db
            .transaction(|tx| {
                db::set_record(tx, &g1)?;
                for (user, win) in ids.iter().zip([true, false]) {
                    let t = db::Tally {
                        user,
                        win,
                        tie: false,
                        rating: None,
                    };
                    db::tally(tx, &t)?;
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(
            (tally(&arena, "Ada"), tally(&arena, "Bo")),
            ((2, 2), (2, 1))
        );
        assert_eq!(listed(&arena, false, true).1, Vec::<String>::new());
        let before: Vec<_> = ["Ada", "Bo", "Cy"].map(|n| standing(&arena, n)).to_vec();
        let only = VoidHow {
            record_only: true,
            ..VOID
        };
        let refused = |id: &str| {
            matches!(
                arena.void_ratings(&[id.into()], only),
                Err(Error::Conflict(_))
            )
        };
        assert!(refused("g2"), "a rated game is voided with its ratings");
        let marked = arena.void_ratings(&["g1".into()], only).unwrap();
        assert!(marked.ratings.is_empty());
        assert!(record(&arena, "g1").voided.is_some());
        assert_eq!(listed(&arena, false, true).1, ["g1"]);
        assert_eq!(
            ["Ada", "Bo", "Cy"].map(|n| standing(&arena, n)).to_vec(),
            before
        );
        assert_eq!(
            (tally(&arena, "Ada"), tally(&arena, "Bo")),
            ((1, 1), (1, 1))
        );
        assert!(refused("g1"), "voided already");
        // A game with a seat of no account was never rated.
        let mut g4 = record(&arena, "g3");
        g4.game_id = "g4".into();
        g4.rated = false;
        g4.players[1].kind = None;
        let no_one: [Option<String>; 0] = [];
        (arena.db)
            .transaction(|tx| db::add_record(tx, Venue::Arena, &g4, &no_one))
            .unwrap();
        assert!(refused("g4"));
    }

    #[test]
    fn rating_a_token_seat_game_rates_everything_after_it_too() {
        let arena = arena();
        let bo = arena.db.user_by_name("Bo").unwrap().unwrap().id;
        // Between g1 and g2: Bo beat a token seat Ada played, counted for Bo alone.
        let mut g4 = record(&arena, "g1");
        g4.game_id = "g4".into();
        g4.ended = 36 * 3_600_000;
        g4.rated = false;
        g4.players = vec![seat("Ada (token)", 2), seat("Bo", 1)];
        g4.players[0].kind = None;
        g4.players[1].seat = 1;
        (arena.db)
            .transaction(|tx| {
                db::add_record(tx, Venue::Arena, &g4, &[None, Some(bo.clone())])?;
                let t = db::Tally {
                    user: &bo,
                    win: true,
                    tie: false,
                    rating: None,
                };
                db::tally(tx, &t)
            })
            .unwrap();
        let before = ["Ada", "Bo", "Cy"].map(|n| (standing(&arena, n), tally(&arena, n)));
        let rate = |seats: &[Seating], dry_run| arena.rate_games(&["g4".into()], seats, dry_run);
        assert!(matches!(rate(&[], false), Err(Error::Conflict(_))));
        let seat_0 = |account: &str| Seating {
            game: "g4".into(),
            seat: 0,
            account: account.into(),
        };
        assert!(matches!(
            rate(&[seat_0("Bo")], false),
            Err(Error::Conflict(_))
        ));
        let dry = rate(&[seat_0("ada")], true).unwrap();
        assert_eq!(
            ["Ada", "Bo", "Cy"].map(|n| (standing(&arena, n), tally(&arena, n))),
            before
        );
        assert_eq!(rate(&[seat_0("Ada")], false).unwrap(), dry);
        assert_eq!(dry.tallies, [("Ada".to_string(), 1, 0)]);
        let fresh = Rating::default();
        let g1 = rating::after_game(&[fresh, fresh], &[1, 2], 86_400);
        let g4r = rating::after_game(&[g1[0], g1[1]], &[2, 1], 36 * 3_600);
        let g2 = rating::after_game(&[g4r[1], fresh], &[1, 2], 2 * 86_400);
        let g3 = rating::after_game(&[g4r[0], g2[1]], &[1, 2], 3 * 86_400);
        assert_eq!(standing(&arena, "Ada"), (g3[0].rating, 3, 2));
        assert_eq!(standing(&arena, "Bo"), (g2[0].rating, 3, 2));
        assert_eq!(standing(&arena, "Cy"), (g3[1].rating, 2, 0));
        assert_eq!(
            (tally(&arena, "Ada"), tally(&arena, "Bo")),
            ((3, 2), (3, 2))
        );
        let rated = record(&arena, "g4");
        assert!(rated.rated && rated.voided.is_none());
        assert_eq!(rated.players[0].kind, Some(UserKind::Bot));
        assert_eq!(rated.players[0].user.as_deref(), Some("Ada"));
        assert_eq!(rated.players[0].rating, Some((g1[0].rating, g4r[0].rating)));
        assert_eq!(
            record(&arena, "g3").players[0].rating,
            Some((g4r[0].rating, g3[0].rating))
        );
        let shown = arena.profile("Ada").unwrap();
        assert!(shown.recent.iter().any(|g| g.id == "g4"));
        let history = &shown.rating_history;
        assert_eq!(history.len(), 3);
        assert!(history.windows(2).all(|w| w[0].after == w[1].before));
        assert_eq!(history[2].after, shown.rating.rating);
        assert!(matches!(rate(&[], false), Err(Error::Conflict(_))));
        // The seat was Cy's: voided, it is given to Cy instead, and Ada is as before.
        arena.void_ratings(&["g4".into()], VOID).unwrap();
        rate(&[seat_0("Cy")], false).unwrap();
        assert_eq!(standing(&arena, "Ada").1, 2);
        assert_eq!(tally(&arena, "Ada"), before[0].1);
        assert_eq!(standing(&arena, "Cy").1, 3);
        assert_eq!(record(&arena, "g4").players[0].user.as_deref(), Some("Cy"));
        let shown = arena.profile("Ada").unwrap();
        assert!(shown.recent.iter().all(|g| g.id != "g4"));
    }

    #[test]
    fn past_games_are_sorted_again_when_the_pools_change() {
        const BASE: [&str; 3] = ["Cellar", "Moat", "Village"];
        const SIX: [&str; 3] = ["Cellar", "Wharf", "Bank"];
        const MIXED: [&str; 3] = ["Cellar", "Wharf", "Bridge Troll"];
        let arena = arena();
        let set_kingdom = |id: &str, kingdom: &[&str]| {
            let mut r = record(&arena, id);
            r.kingdom = kingdom.iter().map(|n| n.to_string()).collect();
            arena.db.transaction(|tx| db::set_record(tx, &r)).unwrap();
        };
        set_kingdom("g1", &BASE);
        set_kingdom("g2", &SIX);
        set_kingdom("g3", &MIXED);
        let of = |pool, name: &str| standing_in(&arena, pool, name);
        let wide = ["Ada", "Bo", "Cy"].map(|n| of(Pool::Wide, n));
        arena.sort_past_games().unwrap();
        assert_eq!(["Ada", "Bo", "Cy"].map(|n| of(Pool::Wide, n)), wide);

        let other_pools = || {
            (arena.db)
                .transaction(|tx| db::set_sorted_into(tx, "other pools"))
                .unwrap();
            arena.sort_past_games().unwrap();
        };
        other_pools();
        let fresh = Rating::default();
        let game = |day: u64| rating::after_game(&[fresh, fresh], &[1, 2], day * 86_400);
        let none = (fresh.rating, 0, 0);
        for (pool, winner, loser, other, day) in [
            (Pool::Base, "Ada", "Bo", "Cy", 1),
            (Pool::BasePlusFive, "Bo", "Cy", "Ada", 2),
            (Pool::Wide, "Ada", "Cy", "Bo", 3),
        ] {
            assert_eq!(of(pool, winner), (game(day)[0].rating, 1, 1), "{pool}");
            assert_eq!(of(pool, loser), (game(day)[1].rating, 1, 0), "{pool}");
            assert_eq!(of(pool, other), none, "{pool}");
            let q = LeaderboardQuery {
                pool,
                ..Default::default()
            };
            let players = arena.leaderboard(&q).unwrap().players;
            let names: Vec<_> = players.into_iter().map(|p| p.user.name).collect();
            assert_eq!(names, [winner, loser], "{pool}");
        }
        let ada = arena.profile("Ada").unwrap();
        assert_eq!(ada.rating_history.len(), 1);
        let [base] = &ada.pools[..] else {
            panic!("{:?}", ada.pools);
        };
        assert_eq!((base.pool, base.history.len()), (Pool::Base, 1));

        // Voiding a game changes only its own pool's ratings.
        let voided = arena.void_ratings(&["g1".into()], VOID).unwrap();
        assert!(voided.ratings.iter().all(|r| r.1 == "base"));
        assert_eq!(of(Pool::Base, "Ada"), none);
        assert_eq!(of(Pool::Wide, "Ada"), (game(3)[0].rating, 1, 1));

        // A pool left empty keeps no ratings.
        set_kingdom("g2", &MIXED);
        other_pools();
        assert_eq!(of(Pool::BasePlusFive, "Bo"), none);
        assert_eq!(of(Pool::Wide, "Cy").1, 2);
    }

    /// The database as it was with a General and a Limited leaderboard.
    #[test]
    fn ratings_of_the_limited_leaderboard_are_checked_then_sorted_into_the_pools() {
        let arena = arena();
        let ids = ["Ada", "Bo"].map(|n| arena.db.user_by_name(n).unwrap().unwrap().id);
        let (g1, fresh) = (record(&arena, "g1"), Rating::default());
        let limited = rating::after_game(&[fresh, fresh], &[1, 2], g1.ended / 1000);
        arena.void_ratings(&["g1".into()], VOID).unwrap();
        (arena.db)
            .transaction(|tx| {
                db::set_record(tx, &g1)?;
                tx.execute(
                    "UPDATE games SET record = json_set(record, \
                     '$.pool', json('{\"ladder\":\"limited\"}'), \
                     '$.kingdom', json('[\"Cellar\",\"Bank\"]')) WHERE id = 'g1'",
                    [],
                )?;
                for (i, id) in ids.iter().enumerate() {
                    let s = Standing {
                        rating: limited[i],
                        games: 1,
                        wins: u32::from(i == 0),
                        ties: 0,
                    };
                    db::set_rating(tx, id, "limited", &s)?;
                }
                db::set_sorted_into(tx, "general and limited")
            })
            .unwrap();
        let wide = standing(&arena, "Ada");
        arena.sort_past_games().unwrap();
        assert_eq!(record(&arena, "g1").pool, Some(Pool::BasePlusFive));
        assert_eq!(
            standing_in(&arena, Pool::BasePlusFive, "Ada"),
            (limited[0].rating, 1, 1)
        );
        assert_eq!(standing(&arena, "Ada"), wide);
        let ada = arena.db.user_by_name("Ada").unwrap().unwrap();
        assert!(!ada.standings.contains_key("limited"));
    }

    #[test]
    fn rating_a_voided_game_again_undoes_the_void() {
        let arena = arena();
        let names = ["Ada", "Bo", "Cy"];
        let before = names.map(|n| (standing(&arena, n), tally(&arena, n)));
        arena.void_ratings(&["g1".into()], VOID).unwrap();
        let rated = arena.rate_games(&["g1".into()], &[], false).unwrap();
        let mut added = rated.tallies.clone();
        added.sort();
        assert_eq!(added, [("Ada".into(), 1, 1), ("Bo".into(), 1, 0)]);
        for (n, (s, t)) in names.iter().zip(before) {
            let (now, then) = (standing(&arena, n), s);
            assert!((now.0 - then.0).abs() < EPSILON, "{n}");
            assert_eq!((now.1, now.2, tally(&arena, n)), (then.1, then.2, t));
        }
        let g1 = record(&arena, "g1");
        assert!(g1.rated && g1.voided.is_none());
    }

    #[test]
    fn a_rating_the_records_dont_explain_refuses_the_void() {
        let arena = arena();
        let bo = arena.db.user_by_name("Bo").unwrap().unwrap();
        arena
            .db
            .transaction(|tx| {
                let kept = Standing {
                    rating: Rating::default(),
                    ..bo.standing(Pool::Wide)
                };
                db::set_rating(tx, &bo.id, &Pool::Wide.slug(), &kept)
            })
            .unwrap();
        assert!(matches!(
            arena.void_ratings(&["g1".into()], VOID),
            Err(Error::Conflict(_))
        ));
        assert_eq!(standing(&arena, "Bo").0, Rating::default().rating);
    }
}
