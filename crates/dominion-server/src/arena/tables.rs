//! Lobby tables: a host sets the rules and the seats, players sit down and say they are
//! ready, and the game starts once every seat is taken and everyone is. Tables live in
//! memory only: a restart empties the lobby, and the games go on.

use super::agent_cards::{leave_out, with_bringers};
use super::db::Db;
use super::{Arena, Error, Ident, Result, State, User, bad, conflict, limited};
use crate::hub::{self, ClockState, Meta, lock, seat_name};
use dominion_engine::{GameConfig, KINGDOM_PILES};
use dominion_protocol::api::{DealRequest, SeatToken};
use dominion_protocol::lobby::{
    ChatKind, MyTable, NewTable, Pool, SeatEdit, SeatKind, Source, TableInfo, TableSeat, TableSpec,
    UserKind,
};
use dominion_protocol::matches::{MatchGame, MatchSummary};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

const MAX_TABLES: usize = 200;
/// A seated player who is gone this long, with no game of the table's running, has left.
const ABSENT: Duration = Duration::from_secs(180);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Seat {
    Open,
    Player {
        user: String,
        ready: bool,
    },
    Token(String),
    /// One of the server's agents or a player's connected bot, by its account's id, and
    /// the account that seated it.
    Agent {
        user: String,
        /// The server's own.
        house: bool,
        options: dominion_protocol::lobby::LaunchOptions,
        by: String,
    },
}

pub(super) struct Table {
    id: String,
    /// The host's account id.
    host: String,
    spec: TableSpec,
    /// The current host set these rules in an admin session.
    admin_rules: bool,
    seats: Vec<Seat>,
    /// Accounts at the table without a seat, who watch its game.
    spectators: Vec<String>,
    /// The host, watching, has said the game may start.
    host_ready: bool,
    /// The game it started, while that runs.
    game: Option<String>,
    last_game: Option<String>,
    /// The token seats' tokens of the game it started last, for the host.
    tokens: Vec<SeatToken>,
    /// A game is being set up for it.
    starting: bool,
    /// The match it is playing, or played last.
    match_played: Option<MatchSummary>,
    /// When it last had a game running or a seat changed.
    idle_since: Instant,
}

fn players(seats: &[Seat]) -> impl Iterator<Item = &str> {
    seats.iter().filter_map(|s| match s {
        Seat::Player { user, .. } => Some(user.as_str()),
        _ => None,
    })
}

impl Table {
    fn players(&self) -> impl Iterator<Item = &str> {
        players(&self.seats)
    }

    /// Everyone at the table: its players, then those watching.
    fn people(&self) -> impl Iterator<Item = &str> {
        self.players()
            .chain(self.spectators.iter().map(String::as_str))
    }

    fn sits(&self, user: &str) -> bool {
        self.players().any(|p| p == user)
    }

    /// The server's agents and connected bots seated, by account id.
    fn agents(&self) -> impl Iterator<Item = &str> {
        self.seats.iter().filter_map(|s| match s {
            Seat::Agent { user, .. } => Some(user.as_str()),
            _ => None,
        })
    }

    pub(super) fn pool_changed(&mut self, id: Pool) {
        if self.spec.rated
            && self.spec.pool.is_none_or(|p| p == id)
            && self.game.is_none()
            && !self.starting
        {
            self.unready();
        }
    }

    fn unready(&mut self) {
        for seat in &mut self.seats {
            if let Seat::Player { ready, .. } = seat {
                *ready = false;
            }
        }
        self.host_ready = false;
        self.idle_since = Instant::now();
    }

    /// Whether its game may start: no seat open, every player ready, and the host ready
    /// when watching.
    fn all_ready(&self) -> bool {
        let seats = self.seats.iter().all(|s| match s {
            Seat::Open => false,
            Seat::Player { ready, .. } => *ready,
            Seat::Token(_) | Seat::Agent { .. } => true,
        });
        seats && (self.host_ready || self.sits(&self.host))
    }

    /// Its match is under way: its rules and seats stay as they are.
    pub(super) fn in_match(&self) -> bool {
        (self.match_played.as_ref()).is_some_and(|m| m.stage.running())
    }

    /// Whether everyone playing at it is ready: the host, if nobody is.
    fn players_ready(&self) -> bool {
        let mut ready = (self.seats.iter()).filter_map(|s| match s {
            Seat::Player { ready, .. } => Some(*ready),
            _ => None,
        });
        match ready.next() {
            Some(first) => first && ready.all(|r| r),
            None => self.host_ready,
        }
    }

    /// Refuses a change while a game or a match of the table's is under way.
    fn check_idle(&self) -> Result<()> {
        if self.game.is_some() || self.starting {
            return conflict("the table's game is running");
        }
        if self.in_match() {
            return conflict("the table is playing a match");
        }
        Ok(())
    }

    fn info(&self, state: &State, db: &Db) -> TableInfo {
        TableInfo {
            id: self.id.clone(),
            host: db.user_ref(&self.host).map(|u| u.name).unwrap_or_default(),
            spec: self.spec.clone(),
            pool: None,
            missing: vec![],
            seats: (self.seats.iter())
                .map(|seat| match seat {
                    Seat::Open => TableSeat::default(),
                    Seat::Player { user, ready } => TableSeat {
                        options: Default::default(),
                        kind: SeatKind::Player,
                        user: db.user_ref(user),
                        name: None,
                        ready: *ready,
                        here: state.here(user),
                        by: None,
                    },
                    Seat::Token(name) => TableSeat {
                        options: Default::default(),
                        kind: SeatKind::Token,
                        user: None,
                        name: Some(name.clone()),
                        ready: true,
                        here: false,
                        by: None,
                    },
                    Seat::Agent {
                        user,
                        house,
                        options,
                        by,
                    } => TableSeat {
                        options: *options,
                        kind: SeatKind::Agent,
                        user: db.user_ref(user),
                        name: None,
                        ready: true,
                        here: match house {
                            true => state.house.offers(user),
                            false => state.bots.here(user),
                        },
                        by: db.user_ref(by).map(|u| u.name),
                    },
                })
                .collect(),
            spectators: (self.spectators.iter())
                .filter_map(|u| db.user_ref(u))
                .collect(),
            host_ready: self.host_ready,
            game: self.game.clone(),
            last_game: self.last_game.clone(),
            match_played: self.match_played.clone().map(|m| MatchSummary {
                now: hub::now_ms(),
                ..m
            }),
        }
    }

    pub(super) fn mine(&self, user: &str) -> MyTable {
        MyTable {
            id: self.id.clone(),
            tokens: if self.host == user {
                self.tokens.clone()
            } else {
                vec![]
            },
        }
    }
}

/// The connected bots seated, each with the account that seated it.
fn bots(seats: &[Seat]) -> Vec<(String, String)> {
    (seats.iter())
        .filter_map(|s| match s {
            Seat::Agent {
                user,
                house: false,
                by,
                ..
            } => Some((user.clone(), by.clone())),
            _ => None,
        })
        .collect()
}

/// What a table's rules ask a deal for, for `players` seats.
fn deal_request(spec: &TableSpec, players: usize, banned: Vec<String>) -> DealRequest {
    DealRequest {
        players: players as u8,
        sets: spec.sets.clone(),
        kingdom: spec.kingdom.clone(),
        from_sets: spec.from_sets.clone(),
        removed_from: spec.removed_from.clone(),
        landscapes: spec.landscapes.clone(),
        slots: spec.slots.clone(),
        banned,
        featured: spec.featured.clone(),
        seed: None,
    }
}

/// Refuses rules no game can be set up with.
fn check_spec(spec: &TableSpec, players: usize) -> Result<()> {
    if spec.turn_limit == Some(0) {
        return bad("a turn limit is at least 1");
    }
    if let Some(clock) = spec.clock {
        clock.check().map_err(Error::BadRequest)?;
    }
    if let Some(settings) = &spec.match_settings {
        settings.check().map_err(Error::BadRequest)?;
        if players != 2 {
            return bad("a match is between two players");
        }
    }
    hub::deal(&deal_request(spec, players, vec![]))?;
    Ok(())
}

/// Refuses seats that `spec`'s match can't be played in.
fn check_match_seats(spec: &TableSpec, seats: &[Seat]) -> Result<()> {
    if spec.match_settings.is_some() && seats.iter().any(|s| matches!(s, Seat::Token(_))) {
        return bad("a match is played by accounts, not by seat tokens");
    }
    Ok(())
}

fn check_seats(seats: &[Seat]) -> Result<()> {
    if !(2..=6).contains(&seats.len()) {
        return bad("a table has 2 to 6 seats");
    }
    let names: Vec<String> = (seats.iter())
        .filter_map(|s| match s {
            Seat::Token(name) => Some(format!("token {}", name.to_lowercase())),
            Seat::Agent { user, .. } => Some(format!("agent {user}")),
            _ => None,
        })
        .collect();
    if (1..names.len()).any(|i| names[..i].contains(&names[i])) {
        return bad("two seats have the same name");
    }
    Ok(())
}

/// A seat for the server's agent or the connected bot `name`, set by `by`: one of the
/// table's seats already (kept as it is, with whoever seated it), else one that can be
/// seated now. `may`: they may seat the server's agents.
fn agent_seat(
    arena: &Arena,
    state: &State,
    by: &User,
    may: bool,
    selection: &dominion_protocol::lobby::AgentSelection,
    old: &[Seat],
) -> Result<Seat> {
    let name = selection.name();
    let key = name.trim().to_lowercase();
    let seated = old.iter().find(|s| match s {
        Seat::Agent { user, .. } => {
            (arena.db.user_ref(user)).is_some_and(|u| u.name.to_lowercase() == key)
        }
        _ => false,
    });
    if let Some(seat @ Seat::Agent { options, .. }) = seated
        && *options == selection.options()
    {
        return Ok(seat.clone());
    }
    if let Some(bot) = arena.bot_named(state, name, by)? {
        if selection.options() != Default::default() {
            return bad(format!("{} has no strategy or speed to choose", bot.name));
        }
        return Ok(Seat::Agent {
            user: bot.id,
            house: false,
            options: Default::default(),
            by: by.id.clone(),
        });
    }
    if !may {
        return Err(super::house::no_agents());
    }
    if let Some(agent) = state.house.agent_named(name) {
        state.house.check_options(name, selection.options())?;
        return Ok(Seat::Agent {
            user: agent.user.clone(),
            house: true,
            options: selection.options(),
            by: by.id.clone(),
        });
    }
    match seated {
        Some(_) => bad("unavailable agent cannot change launch options"),
        None => bad(format!("the server has no agent called {}", name.trim())),
    }
}

fn vacate(seats: &mut [Seat], user: &str) {
    for seat in seats {
        if matches!(seat, Seat::Player { user: u, .. } | Seat::Agent { by: u, .. } if u == user) {
            *seat = Seat::Open;
        }
    }
}

impl State {
    /// Takes `user` out of the table they are at, with the agents they seated; the table
    /// goes with the last person at it, and the next player (else the next one watching)
    /// hosts when the host leaves.
    pub(super) fn leave_table(&mut self, db: &Db, user: &str) -> Option<String> {
        let id = self.seated.remove(user)?;
        let name = db.user_ref(user).map(|u| u.name);
        let table = self.tables.get_mut(&id)?;
        table.spectators.retain(|s| s != user);
        let playing = table.in_match();
        if !playing {
            vacate(&mut table.seats, user);
            table.unready();
        }
        let next = table.people().next().map(str::to_string);
        match next {
            None if playing => {}
            None => {
                self.tables.remove(&id);
                self.chats.remove(&format!("table-{id}"));
            }
            Some(next) => {
                if table.host == user {
                    table.host = next;
                    table.admin_rules = false;
                    table.tokens.clear();
                }
                if let Some(name) = name {
                    self.say(
                        &format!("table-{id}"),
                        "",
                        ChatKind::System,
                        &format!("{name} left."),
                    );
                }
            }
        }
        Some(id)
    }

    /// Takes `user` out of the lobby: their table and their search.
    pub(super) fn leave_all(&mut self, db: &Db, user: &str) {
        self.leave_table(db, user);
        self.queue.retain(|e| e.user != user);
        self.matched.remove(user);
    }

    /// Removes the players who are gone from tables and the queue. Whether any were.
    pub(super) fn drop_absent(&mut self, db: &Db) -> bool {
        let gone: Vec<String> = (self.tables.values())
            .filter(|t| t.check_idle().is_ok() && t.idle_since.elapsed() >= ABSENT)
            .flat_map(|t| t.people())
            .filter(|u| {
                (self.presence.get(*u)).is_none_or(|p| p.streams == 0 && p.seen.elapsed() >= ABSENT)
            })
            .map(str::to_string)
            .collect();
        for user in &gone {
            self.leave_table(db, user);
        }
        let before = self.queue.len();
        let here: Vec<bool> = self.queue.iter().map(|e| self.here(&e.user)).collect();
        let mut here = here.into_iter();
        self.queue.retain(|_| here.next().unwrap_or(true));
        self.presence
            .retain(|_, p| p.streams > 0 || p.seen.elapsed() < Duration::from_secs(3600));
        !gone.is_empty() || self.queue.len() != before
    }

    fn table_of(&mut self, id: &str) -> Result<&mut Table> {
        self.tables
            .get_mut(id)
            .ok_or_else(|| Error::NotFound(format!("there is no table {id}")))
    }

    fn hosted(&mut self, id: &str, user: &str) -> Result<&mut Table> {
        let table = self.table_of(id)?;
        if table.host != user {
            return Err(Error::Forbidden("only the table's host does that".into()));
        }
        table.check_idle()?;
        Ok(table)
    }

    /// The match `user` is playing at the table they sit at.
    pub(super) fn match_of(&self, user: &str) -> Option<&MatchSummary> {
        let table = self.tables.get(self.seated.get(user)?)?;
        (table.in_match() && table.sits(user)).then_some(table.match_played.as_ref()?)
    }

    /// Whether a match under way needs account `user`, a person's or an agent's.
    pub(super) fn plays_match(&self, user: &str) -> bool {
        (self.tables.values())
            .filter(|t| t.in_match())
            .any(|t| t.players().chain(t.agents()).any(|p| p == user))
    }

    /// Refuses `user` another table or a search while they play a match.
    pub(super) fn may_leave(&self, user: &str) -> Result<()> {
        match self.match_of(user) {
            Some(m) => conflict(format!(
                "you are playing a match at table {}: finish or concede it first",
                m.table
            )),
            None => Ok(()),
        }
    }
}

/// What a table's game is set up from, taken while the table is locked.
pub(super) struct Start {
    pub table: String,
    pub host: String,
    pub spec: TableSpec,
    pub admin_rules: bool,
    pub seats: Vec<Seat>,
    /// Never dealt at random, nor added later: what the agents can't play, and the
    /// players' Banned lists and what their Allowed lists leave out, when the table
    /// respects them.
    pub banned: BTreeSet<String>,
    pub pool: Option<Pool>,
    pub rated: bool,
}

impl Arena {
    /// Makes the accounts of the server's agents `host` seats, if they may seat them.
    fn summon_seated(&self, host: &User, edits: &[SeatEdit]) -> Result<()> {
        if !self.may_seat_agents(host) {
            return Ok(());
        }
        for edit in edits {
            if let SeatEdit::Agent(name) = edit {
                self.summon(name.name())?;
            }
        }
        Ok(())
    }

    fn table_pool(
        &self,
        pools: &super::pool::Pools,
        table: &Table,
        banned: &BTreeSet<String>,
    ) -> std::result::Result<Pool, Vec<String>> {
        if !table.admin_rules && self.settings.table_seed.is_some() {
            return Err(vec![]);
        }
        pools.of_table(&table.spec, banned, table.admin_rules)
    }

    pub(super) fn info_of(&self, state: &State, table: &Table) -> TableInfo {
        let banned = self.banned_at(table, &self.users_at(table));
        let (pool, missing) = match self.table_pool(&state.pools, table, &banned) {
            Ok(pool) => (Some(pool), vec![]),
            Err(missing) => (None, missing),
        };
        TableInfo {
            pool,
            missing,
            ..table.info(state, &self.db)
        }
    }

    fn table_info(&self, state: &State, id: &str) -> Result<TableInfo> {
        let table = state.tables.get(id);
        table
            .map(|t| self.info_of(state, t))
            .ok_or_else(|| Error::NotFound(format!("there is no table {id}")))
    }

    pub fn table(&self, id: &str) -> Result<TableInfo> {
        self.table_info(&lock(&self.state), id)
    }

    /// A new table hosted by `ident`, who leaves the one they sat at.
    pub fn new_table(&self, ident: &Ident, new: &NewTable) -> Result<TableInfo> {
        limited(&self.limits.lobby, ident.user.clone(), "changes to tables")?;
        let host = self.user(&ident.user)?;
        let default: &[SeatEdit] = match new.watch {
            true => &[SeatEdit::Open, SeatEdit::Open],
            false => &[SeatEdit::Open],
        };
        let edits = new.seats.as_deref().unwrap_or(default);
        if new.watch && !new.spec.watchable {
            return bad("a table its host watches must allow spectators");
        }
        self.summon_seated(&host, edits)?;
        let may = self.may_seat_agents(&host);
        let mut state = lock(&self.state);
        let mut seats = vec![];
        if !new.watch {
            seats.push(Seat::Player {
                user: ident.user.clone(),
                ready: false,
            });
        }
        for seat in edits {
            seats.push(match seat {
                SeatEdit::Open => Seat::Open,
                SeatEdit::Token(name) => Seat::Token(
                    seat_name(name).map_err(|e| Error::BadRequest(format!("a seat's name {e}")))?,
                ),
                SeatEdit::Agent(name) => agent_seat(self, &state, &host, may, name, &[])?,
                SeatEdit::Player(_) => return bad("a new table seats only its host"),
            });
        }
        check_seats(&seats)?;
        let admin_rules = !ident.agent && self.is_admin(&host);
        let mut spec = new.spec.clone();
        state.pools.prepare_table(&mut spec, admin_rules)?;
        check_spec(&spec, seats.len())?;
        check_match_seats(&spec, &seats)?;
        if state.tables.len() >= MAX_TABLES {
            return conflict("the lobby is full of tables; join one");
        }
        state.may_leave(&ident.user)?;
        state.leave_all(&self.db, &ident.user);
        let id = format!("t{}", self.db.next_table_number()?);
        let table = Table {
            id: id.clone(),
            host: ident.user.clone(),
            spec,
            admin_rules,
            seats,
            spectators: match new.watch {
                true => vec![ident.user.clone()],
                false => vec![],
            },
            host_ready: false,
            game: None,
            last_game: None,
            tokens: vec![],
            starting: false,
            match_played: None,
            idle_since: Instant::now(),
        };
        state.tables.insert(id.clone(), table);
        state.seated.insert(ident.user.clone(), id.clone());
        state.touch(&ident.user);
        let info = self.table_info(&state, &id);
        drop(state);
        self.bump();
        info
    }

    /// Replaces a table's rules, which nobody is ready for yet.
    pub fn set_spec(&self, ident: &Ident, id: &str, spec: &TableSpec) -> Result<TableInfo> {
        self.transform_spec(ident, id, |current| {
            *current = spec.clone();
            Ok(())
        })
    }

    /// Applies one rule to the latest spec while membership and rules are locked.
    pub fn transform_spec(
        &self,
        ident: &Ident,
        id: &str,
        change: impl FnOnce(&mut TableSpec) -> Result<()>,
    ) -> Result<TableInfo> {
        self.transform_table_spec(ident, id, |spec, _| change(spec))
    }

    pub(crate) fn transform_table_spec(
        &self,
        ident: &Ident,
        id: &str,
        change: impl FnOnce(&mut TableSpec, usize) -> Result<()>,
    ) -> Result<TableInfo> {
        limited(&self.limits.lobby, ident.user.clone(), "changes to tables")?;
        let mut state = lock(&self.state);
        let pools = state.pools.clone();
        let admin_rules = !ident.agent && self.is_admin(&self.user(&ident.user)?);
        let table = state.hosted(id, &ident.user)?;
        let mut spec = table.spec.clone();
        change(&mut spec, table.seats.len())?;
        pools.prepare_table(&mut spec, admin_rules)?;
        check_spec(&spec, table.seats.len())?;
        check_match_seats(&spec, &table.seats)?;
        if !spec.watchable && !table.spectators.is_empty() {
            return conflict("people are watching the table: it must allow spectators");
        }
        if table.spec != spec || table.admin_rules != admin_rules {
            table.admin_rules = admin_rules;
            table.spec = spec;
            table.unready();
        }
        let info = self.table_info(&state, id);
        drop(state);
        self.bump();
        info
    }

    /// Replaces a table's seats: the host's and any other seated player's to keep, by
    /// name, open ones and token ones. A seated player left out leaves the table.
    pub fn set_seats(&self, ident: &Ident, id: &str, edits: &[SeatEdit]) -> Result<TableInfo> {
        limited(&self.limits.lobby, ident.user.clone(), "changes to tables")?;
        let spec = lock(&self.state).hosted(id, &ident.user)?.spec.clone();
        check_spec(&spec, edits.len().clamp(2, 6))?;
        let host = self.user(&ident.user)?;
        self.summon_seated(&host, edits)?;
        let may = self.may_seat_agents(&host);
        let mut state = lock(&self.state);
        let old = state.hosted(id, &ident.user)?.seats.clone();
        let mut seats = vec![];
        for edit in edits {
            seats.push(match edit {
                SeatEdit::Open => Seat::Open,
                SeatEdit::Token(name) => Seat::Token(
                    seat_name(name).map_err(|e| Error::BadRequest(format!("a seat's name {e}")))?,
                ),
                SeatEdit::Agent(name) => agent_seat(self, &state, &host, may, name, &old)?,
                SeatEdit::Player(name) => {
                    let user = self.db.user_by_name(name)?.map(|u| u.id);
                    let seat = old.iter().find(
                        |s| matches!(s, Seat::Player { user: u, .. } if Some(u) == user.as_ref()),
                    );
                    match seat {
                        Some(seat) if !seats.contains(seat) => seat.clone(),
                        _ => return bad(format!("{name} isn't sitting at the table")),
                    }
                }
            });
        }
        check_seats(&seats)?;
        check_match_seats(&spec, &seats)?;
        let sits = |seats: &[Seat], user: &str| {
            (seats.iter()).any(|s| matches!(s, Seat::Player { user: u, .. } if u == user))
        };
        let watching = state
            .hosted(id, &ident.user)?
            .spectators
            .contains(&ident.user);
        if !watching && !sits(&seats, &ident.user) {
            return bad("the host keeps a seat; watch or leave the table instead");
        }
        let removed: Vec<String> = (old.iter())
            .filter_map(|s| match s {
                Seat::Player { user, .. } if !sits(&seats, user) => Some(user.clone()),
                _ => None,
            })
            .collect();
        let reset = seats.len() != old.len() || !removed.is_empty();
        for user in removed {
            vacate(&mut seats, &user);
            state.seated.remove(&user);
            if let Some(gone) = self.db.user_ref(&user) {
                let line = format!("{} was removed from the table.", gone.name);
                state.say(&format!("table-{id}"), "", ChatKind::System, &line);
            }
        }
        let table = state.hosted(id, &ident.user)?;
        table.seats = seats;
        if reset {
            table.unready();
        }
        table.idle_since = Instant::now();
        let info = self.table_info(&state, id);
        drop(state);
        self.bump();
        self.chat.send_modify(|v| *v += 1);
        info
    }

    /// Sits `ident` down at a table: at seat `seat`, or the first open one. Someone
    /// watching the table takes a seat at it.
    pub fn join_table(&self, ident: &Ident, id: &str, seat: Option<u8>) -> Result<TableInfo> {
        limited(&self.limits.lobby, ident.user.clone(), "changes to tables")?;
        let name = self.user(&ident.user)?.name;
        let mut state = lock(&self.state);
        let here = state.seated.get(&ident.user).is_some_and(|t| t == id);
        if here && state.table_of(id)?.sits(&ident.user) {
            return self.table_info(&state, id);
        }
        let table = state.table_of(id)?;
        table.check_idle()?;
        let open = |i: usize| table.seats.get(i) == Some(&Seat::Open);
        let at = match seat {
            Some(i) if open(usize::from(i)) => usize::from(i),
            Some(i) => return conflict(format!("seat {i} isn't open")),
            None => match (0..table.seats.len()).find(|&i| open(i)) {
                Some(i) => i,
                None => return conflict("the table has no open seat"),
            },
        };
        if !here {
            state.may_leave(&ident.user)?;
            state.leave_all(&self.db, &ident.user);
        }
        let table = state.table_of(id)?;
        if table.seats.get(at) != Some(&Seat::Open) {
            return conflict("the table has no open seat");
        }
        table.seats[at] = Seat::Player {
            user: ident.user.clone(),
            ready: false,
        };
        table.spectators.retain(|s| *s != ident.user);
        table.host_ready = false;
        table.idle_since = Instant::now();
        state.seated.insert(ident.user.clone(), id.to_string());
        state.touch(&ident.user);
        state.say(
            &format!("table-{id}"),
            "",
            ChatKind::System,
            &format!("{name} sat down."),
        );
        let info = self.table_info(&state, id);
        drop(state);
        self.bump();
        self.chat.send_modify(|v| *v += 1);
        info
    }

    /// Has `ident` watch a table: from its lobby, or giving up their seat at it, which
    /// opens. They stay at the table, and watch its game once it starts.
    pub fn spectate_table(&self, ident: &Ident, id: &str) -> Result<TableInfo> {
        limited(&self.limits.lobby, ident.user.clone(), "changes to tables")?;
        let name = self.user(&ident.user)?.name;
        let mut state = lock(&self.state);
        let here = state.seated.get(&ident.user).is_some_and(|t| t == id);
        let table = state.table_of(id)?;
        if here && !table.sits(&ident.user) {
            return self.table_info(&state, id);
        }
        if !table.spec.watchable {
            return Err(Error::Forbidden("the table allows no spectators".into()));
        }
        if here {
            table.check_idle()?;
        }
        if !here {
            state.may_leave(&ident.user)?;
            state.leave_all(&self.db, &ident.user);
        }
        let table = state.table_of(id)?;
        for seat in &mut table.seats {
            if matches!(seat, Seat::Player { user, .. } if *user == ident.user) {
                *seat = Seat::Open;
            }
        }
        table.spectators.push(ident.user.clone());
        if here {
            table.unready();
        }
        table.idle_since = Instant::now();
        state.seated.insert(ident.user.clone(), id.to_string());
        state.touch(&ident.user);
        state.say(
            &format!("table-{id}"),
            "",
            ChatKind::System,
            &format!("{name} is watching."),
        );
        let info = self.table_info(&state, id);
        drop(state);
        self.bump();
        self.chat.send_modify(|v| *v += 1);
        info
    }

    /// Sets seat `seat` of the table `ident` is at: one of the server's agents in an open
    /// seat, by anyone at the table who may seat them (and counted as theirs), a
    /// connected bot, or an agent seat open again, by whoever seated it or the host.
    pub fn set_table_seat(
        &self,
        ident: &Ident,
        id: &str,
        seat: u8,
        edit: &SeatEdit,
    ) -> Result<TableInfo> {
        limited(&self.limits.lobby, ident.user.clone(), "changes to tables")?;
        let user = self.user(&ident.user)?;
        let may = match edit {
            SeatEdit::Agent(selection) => {
                let may = self.may_seat_agents(&user);
                if may {
                    self.summon(selection.name())?;
                }
                may
            }
            SeatEdit::Open => false,
            _ => {
                return bad(
                    "a seat is set to one of the server's agents, a connected bot, or open",
                );
            }
        };
        let mut state = lock(&self.state);
        if state.seated.get(&ident.user).is_none_or(|t| t != id) {
            return Err(Error::Forbidden("you aren't at that table".into()));
        }
        let table = state.table_of(id)?;
        table.check_idle()?;
        let host = table.host == ident.user;
        let at = usize::from(seat);
        let old = table.seats.clone();
        let new = match (old.get(at), edit) {
            (None, _) => return Err(Error::NotFound(format!("the table has no seat {seat}"))),
            (Some(Seat::Open), SeatEdit::Agent(selection)) => {
                agent_seat(self, &state, &user, may, selection, &[])?
            }
            (Some(Seat::Agent { by, .. }), SeatEdit::Open) if host || *by == ident.user => {
                Seat::Open
            }
            (Some(Seat::Agent { by, .. }), SeatEdit::Agent(selection))
                if host || *by == ident.user =>
            {
                agent_seat(self, &state, &user, may, selection, &old)?
            }
            (Some(Seat::Open), SeatEdit::Open) => Seat::Open,
            _ => return Err(Error::Forbidden("that seat isn't yours to change".into())),
        };
        let mut seats = old;
        seats[at] = new;
        check_seats(&seats)?;
        let table = state.table_of(id)?;
        table.seats = seats;
        table.idle_since = Instant::now();
        let info = self.table_info(&state, id);
        drop(state);
        self.bump();
        info
    }

    /// Takes `ident` out of the table they are at. They lose the match they were playing
    /// there.
    pub fn leave_table(&self, ident: &Ident) -> Result<()> {
        let playing = lock(&self.state)
            .match_of(&ident.user)
            .map(|m| m.id.clone());
        if let Some(id) = playing {
            self.concede_match(ident, &id)?;
        }
        let left = lock(&self.state).leave_table(&self.db, &ident.user);
        if left.is_some() {
            self.bump();
            self.chat.send_modify(|v| *v += 1);
        }
        Ok(())
    }

    pub(crate) fn resize_table(&self, ident: &Ident, id: &str, seats: usize) -> Result<TableInfo> {
        limited(&self.limits.lobby, ident.user.clone(), "changes to tables")?;
        if !(2..=6).contains(&seats) {
            return bad("a table has 2 to 6 seats");
        }
        let mut state = lock(&self.state);
        let table = state.hosted(id, &ident.user)?;
        if table
            .seats
            .get(seats..)
            .is_some_and(|tail| tail.iter().any(|s| *s != Seat::Open))
        {
            return conflict("only open seats can be removed");
        }
        check_spec(&table.spec, seats)?;
        if table.seats.len() != seats {
            table.seats.resize(seats, Seat::Open);
            table.unready();
        }
        let info = self.table_info(&state, id);
        drop(state);
        self.bump();
        info
    }

    pub(crate) fn transfer_host(&self, ident: &Ident, id: &str, target: &str) -> Result<TableInfo> {
        limited(&self.limits.lobby, ident.user.clone(), "changes to tables")?;
        let mut state = lock(&self.state);
        let table = state.hosted(id, &ident.user)?;
        if !table.people().any(|p| p == target) {
            return bad("the new host must be at the table");
        }
        table.host = target.into();
        table.admin_rules = false;
        table.unready();
        let info = self.table_info(&state, id);
        drop(state);
        self.bump();
        info
    }

    pub(crate) fn remove_player(&self, ident: &Ident, id: &str, target: &str) -> Result<TableInfo> {
        limited(&self.limits.lobby, ident.user.clone(), "changes to tables")?;
        let mut state = lock(&self.state);
        let table = state.hosted(id, &ident.user)?;
        if target == ident.user {
            return bad("leave your own table instead");
        }
        if !table.sits(target) {
            return Err(Error::NotFound("player is not at this table".into()));
        }
        vacate(&mut table.seats, target);
        table.unready();
        state.seated.remove(target);
        let info = self.table_info(&state, id);
        drop(state);
        self.bump();
        info
    }

    /// Says whether `ident` is ready. With everyone ready and no seat open, the table's
    /// game starts, or the next one of its match.
    pub fn ready(&self, ident: &Ident, id: &str, ready: bool) -> Result<TableInfo> {
        let mut next_of = None;
        let start = {
            let mut state = lock(&self.state);
            let pools = state.pools.clone();
            let launching = state.launching.contains(&ident.user);
            let table = state.table_of(id)?;
            if table.game.is_some() || table.starting {
                return conflict("the table's game is running");
            }
            let watching_host = table.host == ident.user && !table.sits(&ident.user);
            if ready && !watching_host && (launching || self.hub.in_timed_game(&ident.user)) {
                return conflict("finish or resign the game you are in first");
            }
            let seat = table.seats.iter_mut().find_map(|s| match s {
                Seat::Player { user, ready } if *user == ident.user => Some(ready),
                _ => None,
            });
            match seat {
                Some(seat) => *seat = ready,
                None if watching_host => table.host_ready = ready,
                None => {
                    return Err(Error::Forbidden("you aren't sitting at that table".into()));
                }
            }
            table.idle_since = Instant::now();
            if table.in_match() && table.players_ready() {
                next_of = table.match_played.as_ref().map(|m| m.id.clone());
            }
            let start = (!table.in_match() && table.all_ready()).then(|| {
                table.starting = true;
                self.starting(&pools, table)
            });
            if let Some(start) = &start {
                state
                    .launching
                    .extend(players(&start.seats).map(str::to_owned));
            }
            state.touch(&ident.user);
            start
        };
        self.bump();
        if let Some(start) = start {
            let started = match start.spec.match_settings {
                Some(_) => self.begin_match(&start),
                None => self.start(&start),
            };
            self.started(&start);
            started?;
        }
        if let Some(id) = next_of {
            self.resume_match(&id)?;
        }
        self.table(id)
    }

    /// Commits a table that is playing a match to its next game, until [`Arena::started`].
    pub(super) fn start_next(&self, id: &str) -> Result<Start> {
        let mut state = lock(&self.state);
        let pools = state.pools.clone();
        let table = state.table_of(id)?;
        if table.game.is_some() || table.starting {
            return conflict("the table's game is running");
        }
        table.starting = true;
        let start = self.starting(&pools, table);
        state
            .launching
            .extend(players(&start.seats).map(str::to_owned));
        Ok(start)
    }

    /// Setting `start`'s game up is over, whether it is running or couldn't be.
    pub(super) fn started(&self, start: &Start) {
        let mut state = lock(&self.state);
        for user in players(&start.seats) {
            state.launching.remove(user);
        }
        if let Some(table) = state.tables.get_mut(&start.table) {
            table.starting = false;
            table.unready();
        }
        drop(state);
        self.bump();
    }

    /// A person playing at table `id` who is neither connected nor ready.
    pub(super) fn absent_player(&self, id: &str) -> Option<String> {
        let state = lock(&self.state);
        let table = state.tables.get(id)?;
        let user = table.seats.iter().find_map(|s| match s {
            Seat::Player { user, ready: false } => (state.presence.get(user))
                .is_none_or(|p| p.streams == 0)
                .then_some(user),
            _ => None,
        })?;
        let name = self.db.user_ref(user).map(|u| u.name);
        Some(name.unwrap_or_default())
    }

    /// Puts the table of a match that was under way when the server stopped back in the
    /// lobby.
    pub(super) fn restore_table(&self, start: Start, game: Option<String>, played: MatchSummary) {
        let mut state = lock(&self.state);
        for user in players(&start.seats) {
            state.seated.insert(user.into(), start.table.clone());
        }
        let table = Table {
            id: start.table.clone(),
            host: start.host,
            spec: start.spec,
            admin_rules: start.admin_rules,
            seats: start.seats,
            spectators: vec![],
            host_ready: false,
            game,
            last_game: None,
            tokens: vec![],
            starting: false,
            match_played: Some(played),
            idle_since: Instant::now(),
        };
        state.tables.insert(start.table, table);
    }

    /// Shows `played` at its table, with `line` said there. A match that is over frees the
    /// table for whoever is still at it.
    pub(super) fn show_match(&self, played: MatchSummary, line: Option<&str>) {
        let mut state = lock(&self.state);
        let id = played.table.clone();
        let running = played.stage.running();
        if let Some(table) = state.tables.get_mut(&id)
            && (table.match_played.as_ref()).is_none_or(|m| m.id == played.id || running)
        {
            let ended = table.in_match() && !running;
            table.match_played = Some(played);
            if ended {
                let people: BTreeSet<String> = table.people().map(str::to_string).collect();
                for seat in &mut table.seats {
                    if matches!(seat, Seat::Agent { by, .. } if !people.contains(by)) {
                        *seat = Seat::Open;
                    }
                }
                table.unready();
                if people.is_empty() {
                    state.tables.remove(&id);
                    state.chats.remove(&format!("table-{id}"));
                }
            }
        }
        if let Some(line) = line
            && state.tables.contains_key(&id)
        {
            state.say(&format!("table-{id}"), "", ChatKind::System, line);
        }
        drop(state);
        self.bump();
        if line.is_some() {
            self.chat.send_modify(|v| *v += 1);
        }
    }

    /// Those playing `table`'s game, seated agents among them.
    fn users_at(&self, table: &Table) -> Vec<User> {
        (table.players().chain(table.agents()))
            .filter_map(|u| self.db.user(u).ok().flatten())
            .collect()
    }

    /// What `table`'s game is never dealt, with `users` playing it.
    fn banned_at(&self, table: &Table, users: &[User]) -> BTreeSet<String> {
        let bots = bots(&table.seats);
        let mut banned: BTreeSet<String> = BTreeSet::new();
        for user in users {
            let connected = bots.iter().any(|(bot, _)| *bot == user.id);
            if table.spec.respect_banned && (connected || table.sits(&user.id)) {
                banned.extend(self.excluded(user));
            } else if user.kind() == UserKind::Bot {
                banned.extend(self.unplayable(user));
            }
        }
        with_bringers(banned)
    }

    fn starting(&self, pools: &super::pool::Pools, table: &Table) -> Start {
        let users = self.users_at(table);
        let banned = self.banned_at(table, &users);
        // A bot against its owner, or two bots of one owner, play for no rating.
        let owners: std::collections::HashSet<&str> =
            users.iter().map(super::bots::owner).collect();
        let rated = table.spec.rated
            && users.len() == table.seats.len()
            && owners.len() == users.len()
            && users.iter().all(|u| u.kind() != UserKind::Guest);
        Start {
            table: table.id.clone(),
            host: table.host.clone(),
            spec: table.spec.clone(),
            admin_rules: table.admin_rules,
            seats: table.seats.clone(),
            pool: self.table_pool(pools, table, &banned).ok(),
            banned,
            rated,
        }
    }

    /// Sets a table's game up and tells the table. No lock is held meanwhile.
    fn start(&self, start: &Start) -> Result<()> {
        self.check_free(start)?;
        let config = self.deal_start(start, self.settings.table_seed)?;
        let mut order: Vec<usize> = (0..start.seats.len()).collect();
        if start.spec.randomize_order {
            order.shuffle(&mut rand::rng());
        }
        self.host_start(start, config, &order, None).map(|_| ())
    }

    /// Refuses a start whose players are still in another game.
    pub(super) fn check_free(&self, start: &Start) -> Result<()> {
        if let Some(user) = players(&start.seats).find(|user| self.hub.in_timed_game(user)) {
            let name = self.db.user_ref(user).map(|u| u.name);
            return conflict(format!("{} is still in a game", name.unwrap_or_default()));
        }
        Ok(())
    }

    /// Deals a game by the table's rules.
    pub(super) fn deal_start(&self, start: &Start, seed: Option<u64>) -> Result<GameConfig> {
        let lists = !start.banned.is_empty();
        let banned = start.banned.iter().cloned().collect();
        let mut request = deal_request(&start.spec, start.seats.len(), banned);
        request.seed = seed;
        let (mut config, _) = hub::deal_config(&request)?;
        if lists && config.kingdom.len() < KINGDOM_PILES {
            return conflict(format!(
                "the players' Banned and Allowed cards lists and the cards the agents don't \
                 play leave fewer than {KINGDOM_PILES} Kingdom piles to deal"
            ));
        }
        config.colonies = start.spec.colonies;
        config.shelters = start.spec.shelters;
        config.turn_limit = start.spec.turn_limit;
        leave_out(&mut config, &start.banned);
        // A bot may also have sat down itself, as a player does.
        let bot = |user: &str| self.user(user).is_ok_and(|u| u.kind() == UserKind::Bot);
        let agents = start.seats.iter().filter_map(|s| match s {
            Seat::Agent { user, .. } => Some(user.as_str()),
            Seat::Player { user, .. } if bot(user) => Some(user.as_str()),
            _ => None,
        });
        self.hold_to_players(agents, &mut config)?;
        Ok(config)
    }

    /// Hosts `config` as the table's game, its seats playing in `order`: the game's id.
    pub(super) fn host_start(
        &self,
        start: &Start,
        config: GameConfig,
        order: &[usize],
        match_game: Option<MatchGame>,
    ) -> Result<String> {
        let played_by = |by_house: bool| -> Vec<bool> {
            (order.iter())
                .map(|&i| matches!(start.seats[i], Seat::Agent { house, .. } if house == by_house))
                .collect()
        };
        let bots = bots(&start.seats);
        if !bots.is_empty() && !start.spec.timed && start.spec.clock.is_none() {
            return conflict(
                "a game with a player's bot is timed or has a clock, so that nobody can leave \
                 it waiting",
            );
        }
        let (names, owners): (Vec<String>, Vec<Option<String>>) = (order.iter())
            .map(|&i| match &start.seats[i] {
                Seat::Player { user, .. } => {
                    let name = self.db.user_ref(user).map(|u| u.name);
                    (name.unwrap_or_default(), Some(user.clone()))
                }
                Seat::Agent { user, .. } => {
                    let name = self.db.user_ref(user).map(|u| u.name);
                    (name.unwrap_or_default(), Some(user.clone()))
                }
                Seat::Token(name) => (name.clone(), None),
                Seat::Open => (String::new(), None),
            })
            .unzip();
        if (1..names.len()).any(|i| {
            names[..i]
                .iter()
                .any(|n| n.to_lowercase() == names[i].to_lowercase())
        }) {
            return bad("two seats have the same name");
        }
        let meta = Meta {
            source: Source::Table,
            host: Some(start.host.clone()),
            owners: owners.clone(),
            rated: start.rated && start.pool.is_some(),
            pool: start.pool,
            watchable: start.spec.watchable,
            timed: start.spec.timed,
            clock: start.spec.clock.map(ClockState::new),
            undo: start.spec.undo,
            agents: played_by(true),
            remote_agents: match bots.is_empty() {
                true => vec![],
                false => played_by(false),
            },
            launch_options: order
                .iter()
                .map(|&i| match &start.seats[i] {
                    Seat::Agent { options, .. } => *options,
                    _ => Default::default(),
                })
                .collect(),
            seated_by: order
                .iter()
                .map(|&i| match &start.seats[i] {
                    Seat::Agent {
                        by, house: true, ..
                    } => Some(by.clone()),
                    _ => None,
                })
                .collect(),
            table: Some(start.table.clone()),
            match_game,
            ..Meta::default()
        };
        let mut by: std::collections::BTreeMap<&str, u32> = Default::default();
        for seat in &start.seats {
            if let Seat::Agent {
                by: who,
                house: true,
                ..
            } = seat
            {
                *by.entry(who).or_default() += 1;
            }
        }
        self.validate_start(&config, &meta)?;
        let reservations = (by.into_iter())
            .map(|(who, seats)| self.reserve(who, seats))
            .collect::<Result<Vec<_>>>()?;
        let _booked = self.book_bots(&bots, start.seats.len())?;
        let created = self.hub.host(config, names, meta)?;
        let tokens = created
            .seats
            .into_iter()
            .filter(|s| owners[usize::from(s.seat)].is_none())
            .collect();
        self.publish_table_game(&start.table, &start.host, &created.game_id, tokens);
        reservations.into_iter().for_each(|r| r.keep());
        Ok(created.game_id)
    }

    pub(super) fn publish_table_game(
        &self,
        id: &str,
        host: &str,
        game: &str,
        tokens: Vec<SeatToken>,
    ) {
        let mut state = lock(&self.state);
        if let Some(table) = state.tables.get_mut(id) {
            table.game = Some(game.into());
            if table.host == host {
                table.tokens = tokens;
            }
            // The end callback may have run before the table knew its game id.
            if !self.hub.holds_table(game) {
                self.table_game_over(&mut state, id, game);
            }
        }
    }

    /// Idle games expire without an end callback.
    pub(super) fn release_expired_tables(&self) {
        let mut state = lock(&self.state);
        let expired: Vec<_> = state
            .tables
            .values()
            .filter_map(|table| {
                let game = table.game.as_ref()?;
                (!self.hub.holds_table(game)).then(|| (table.id.clone(), game.clone()))
            })
            .collect();
        for (id, game) in expired {
            self.table_game_over(&mut state, &id, &game);
        }
    }

    /// Tells the table that started game `game` that it is over.
    pub(super) fn table_game_over(&self, state: &mut State, table: &str, game: &str) {
        if let Some(table) = state.tables.get_mut(table)
            && table.game.as_deref() == Some(game)
        {
            table.game = None;
            table.last_game = Some(game.to_string());
            table.unready();
            let players: Vec<String> = table.players().map(str::to_string).collect();
            for user in players {
                state.touch(&user);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::{Settings, tests::player};

    #[test]
    fn a_game_that_ends_before_its_id_is_published_releases_the_table() {
        let arena = Arena::open(Default::default(), Settings::default()).unwrap();
        let host = player(&arena, "Ada");
        let id = arena.new_table(&host, &NewTable::default()).unwrap().id;
        let config = hub::config(&hub::NewGame {
            players: 2,
            kingdom: vec!["Village".into()],
            seed: Some(1),
            ..Default::default()
        })
        .unwrap();
        let meta = Meta {
            source: Source::Table,
            table: Some(id.clone()),
            ..Default::default()
        };
        let game = arena.hub.host(config, vec![], meta).unwrap();
        let seat = arena.hub.find(&game.seats[0].token).unwrap();
        arena.hub.resign(&seat, "resigned").unwrap();
        arena.publish_table_game(&id, &host.user, &game.game_id, vec![]);
        let table = arena.table(&id).unwrap();
        assert_eq!((table.game, table.last_game), (None, Some(game.game_id)));
    }

    #[test]
    fn replacing_the_seats_resets_readiness_on_the_new_roster() {
        let arena = Arena::open(Default::default(), Settings::default()).unwrap();
        let host = player(&arena, "Ada");
        let id = arena.new_table(&host, &NewTable::default()).unwrap().id;
        arena.ready(&host, &id, true).unwrap();
        let edits = [
            SeatEdit::Player("Ada".into()),
            SeatEdit::Open,
            SeatEdit::Open,
        ];
        let table = arena.set_seats(&host, &id, &edits).unwrap();
        assert!(!table.seats[0].ready);
    }
}
