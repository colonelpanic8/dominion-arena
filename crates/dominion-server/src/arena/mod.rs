//! Who is playing: accounts and their sessions, the lobby (tables, the automatch queue,
//! chat, who is connected), finished games' records and ratings. Games themselves are
//! the [`Hub`]'s; a lobby game's seats are still played by seat token, which their
//! accounts are handed.
//!
//! Accounts, sessions and records are the database's ([`db`]); `state` holds only what
//! is live: tables, the queue, who is connected, chat.
//!
//! Lock order: `series` or `matches`, then `state`, then the database, then anything of the hub's. The hub calls
//! back (a game ended, naming accounts, describing agents) with no lock of its own held.
//! A game's end and describing agents lock `state`, so no hub method that can end a game,
//! list games or give a seat's view with its meta is called with `state` locked.

mod accounts;
mod agent_cards;
mod assessments;
mod bots;
mod chat;
mod db;
mod files;
pub mod history;
mod house;
mod invites;
mod matches;
mod matching;
mod official;
mod pool;
mod records;
mod rerate;
mod series;
mod tables;
#[cfg(test)]
mod tests;
pub(crate) mod transcripts;
pub use transcripts::{is_official, uploaded};

use crate::hub::{Hub, HubError, Timing, lock, now_ms};
use crate::limits::Limiter;
use crate::rating::Scale;
use db::Db;
use dominion_protocol::lobby::{
    ChatMessage, Lobby, Me, Pool, PoolRating, RatingInfo, Searching, Stats, UserKind, UserRef,
};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};
use tokio::sync::watch;

pub use accounts::SESSION_COOKIE;
pub use bots::BotConnection;
pub(crate) use chat::line as chat_line;
pub use house::RunnerId;
pub use rerate::{Rerated, Seating, VoidHow, Voided};
pub use series::CoachReply;
pub(crate) use series::tools as coach_tools;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    BadRequest(String),
    /// Not signed in, or with the wrong name or password.
    #[error("{0}")]
    Unauthorized(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    /// Too many of something lately; try again after the duration.
    #[error("{0}")]
    TooMany(String, Duration),
    /// The database failed.
    #[error("the server could not read or keep its records ({0})")]
    Storage(String),
    #[error(transparent)]
    Hub(#[from] HubError),
}

pub type Result<T> = std::result::Result<T, Error>;

fn bad<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::BadRequest(message.into()))
}

fn conflict<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::Conflict(message.into()))
}

/// What the server's settings say about accounts and the lobby.
#[derive(Clone, Debug)]
pub struct Settings {
    /// New accounts can be registered.
    pub registration: bool,
    /// People can play without an account.
    pub guests: bool,
    /// Registered accounts that manage invites, leaderboard visibility and the cards the
    /// server's agents play. While there are any,
    /// an invite code lets someone register without `registration`.
    pub admins: Vec<String>,
    pub pools_file: Option<std::path::PathBuf>,
    pub leaderboard_file: Option<std::path::PathBuf>,
    pub leaderboard_hidden: Vec<String>,
    /// Model IDs, without effort suffixes, and their successors.
    pub superseded_by: std::collections::BTreeMap<String, String>,
    /// Where the cards the server's agents don't play are kept once an admin changes them.
    pub agent_cards_file: Option<std::path::PathBuf>,
    /// The cards and sets each of the server's agents doesn't play, by its name, until
    /// `agent_cards_file` exists.
    pub agent_excluded_cards: std::collections::BTreeMap<String, Vec<String>>,
    /// The Banned cards list of anyone who hasn't set their own.
    pub banned_cards: Vec<String>,
    pub timing: Timing,
    pub max_games: usize,
    /// How long a finished game is kept.
    pub keep_finished: Duration,
    /// How long an unfinished game nobody touches is kept.
    pub keep_idle: Duration,
    /// How many seats one account may fill with the server's agents a day (0: no limit).
    pub agent_seats_per_day: u32,
    /// The accounts, players' or bots', that may seat the server's agents (none: every
    /// registered player).
    pub agent_players: Option<Vec<String>>,
    /// Accounts that may seat the server's agents, `agent_players` or not, in only so many
    /// games at once.
    pub agent_limits: Vec<AgentLimit>,
    /// Bots the configuration declares, with their API keys.
    pub bots: Vec<DeclaredBot>,
    /// Players rated here and on dominion.games, which ratings are read off on its scale.
    pub skill_anchors: Vec<SkillAnchor>,
    /// Every lobby table's game is dealt with this seed (none: a random one). For
    /// reproducible tests, such as tools/parity.
    pub table_seed: Option<u64>,
}

/// A bot the configuration declares (`[[bots]]`): made for `owner`, a registered
/// account, if there is no account of its name, and given the API key in `key_file`
/// (`dk_...`) each time the server starts, so the key can live in a secret store.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredBot {
    pub name: String,
    pub owner: String,
    pub key_file: std::path::PathBuf,
}

/// An account that may seat the server's agents in only so many games at once.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentLimit {
    /// The account, a player's: its bots may seat them too, counted with it.
    pub player: String,
    /// Running games with the server's agents it and its bots may have at once.
    pub games_at_once: u32,
}

/// A player rated here and on dominion.games.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillAnchor {
    /// The account here.
    pub player: String,
    /// Its dominion.games skill (mu).
    pub skill: f64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            registration: true,
            guests: true,
            admins: vec![],
            pools_file: None,
            leaderboard_file: None,
            leaderboard_hidden: vec![],
            superseded_by: Default::default(),
            agent_cards_file: None,
            agent_excluded_cards: Default::default(),
            banned_cards: vec![],
            timing: Timing::default(),
            max_games: crate::hub::DEFAULT_MAX_GAMES,
            keep_finished: Duration::from_secs(7 * 86_400),
            keep_idle: Duration::from_secs(30 * 86_400),
            agent_seats_per_day: 5,
            agent_players: None,
            agent_limits: vec![],
            bots: vec![],
            skill_anchors: vec![],
            table_seed: None,
        }
    }
}

/// Who a request comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ident {
    /// The account's id.
    pub user: String,
    /// Connected as an agent: a bot, or anyone over MCP.
    pub agent: bool,
}

#[derive(Clone, Debug)]
enum Login {
    /// An argon2 hash in PHC form.
    Password(String),
    Guest,
    /// The owner's account id, and the SHA-256 of the API key.
    Bot {
        owner: String,
        key: String,
    },
    /// One of the server's own agents (`house`): a bot of nobody's, with no way to sign
    /// in.
    House,
}

/// An account, as the database has it.
#[derive(Clone, Debug)]
struct User {
    /// `u<row>`.
    id: String,
    name: String,
    login: Login,
    standings: pool::Standings,
    games: u32,
    wins: u32,
    /// Their own Banned cards list, once they have set one.
    banned_cards: Option<Vec<String>>,
    /// The only Kingdom cards and landscapes dealt to them at random; empty: every one.
    allowed_cards: Vec<String>,
}

impl User {
    fn kind(&self) -> UserKind {
        match self.login {
            Login::Password(_) => UserKind::Registered,
            Login::Guest => UserKind::Guest,
            Login::Bot { .. } | Login::House => UserKind::Bot,
        }
    }

    fn owner(&self) -> Option<&str> {
        match &self.login {
            Login::Bot { owner, .. } => Some(owner),
            _ => None,
        }
    }

    fn standing(&self, pool: Pool) -> db::Standing {
        pool::standing(&self.standings, pool)
    }

    /// Their rating in `pool` as a whole number, once they have played there.
    fn rounded(&self, pool: Pool) -> Option<i32> {
        let s = self.standing(pool);
        (s.games > 0).then(|| s.rating.rating.round() as i32)
    }

    /// Their rating in `pool`. `scale` reads Wide ratings: its anchors' are.
    fn rating_info(&self, pool: Pool, scale: Option<&Scale>) -> RatingInfo {
        self.rating_info_at(pool, scale, now_ms() / 1000)
    }

    fn rating_info_at(&self, pool: Pool, scale: Option<&Scale>, now: u64) -> RatingInfo {
        let s = self.standing(pool);
        let deviation = s.rating.deviation_at(now);
        RatingInfo {
            rating: s.rating.rating,
            deviation,
            games: s.games,
            wins: s.wins,
            ties: s.ties,
            volatility: Some(s.rating.volatility),
            official: (scale.filter(|_| pool == Pool::Wide && s.games > 0))
                .map(|scale| scale.place(s.rating.rating, deviation)),
        }
    }

    fn other_pools(&self) -> impl Iterator<Item = Pool> {
        let mut pools: Vec<Pool> = self
            .standings
            .keys()
            .filter_map(|s| s.parse().ok())
            .filter(|p| *p != Pool::Wide)
            .collect();
        pools.sort();
        pools.into_iter()
    }

    /// Their ratings in the pools but Wide that they have played in.
    fn pool_ratings(&self) -> Vec<PoolRating> {
        self.other_pools()
            .filter(|p| self.standing(*p).games > 0)
            .map(|pool| PoolRating {
                pool,
                rating: self.rating_info(pool, None),
                history: vec![],
            })
            .collect()
    }

    fn stats(&self) -> Stats {
        Stats {
            games: self.games,
            wins: self.wins,
        }
    }
}

/// Who is connected: lobby feeds and waiting agents count as streams.
struct Presence {
    streams: u32,
    seen: Instant,
}

struct Chat {
    next: u64,
    messages: VecDeque<ChatMessage>,
}

#[derive(Default)]
struct State {
    pools: Arc<pool::Pools>,
    tables: BTreeMap<String, tables::Table>,
    /// The table each account sits at.
    seated: HashMap<String, String>,
    queue: Vec<Arc<matching::Entry>>,
    /// Players committed to a match or a table start while the hub sets it up.
    launching: HashSet<String>,
    /// Accounts an automatch found a game for, until they have seen it.
    matched: HashMap<String, matching::Matched>,
    presence: HashMap<String, Presence>,
    chats: HashMap<String, Chat>,
    house: house::House,
    bots: bots::Bots,
    /// The official accounts `dominion serve` keeps connected, by id.
    official: BTreeMap<String, official::Official>,
}

impl State {
    fn here(&self, user: &str) -> bool {
        self.presence
            .get(user)
            .is_some_and(|p| p.streams > 0 || p.seen.elapsed() < HERE)
    }

    fn touch(&mut self, user: &str) {
        let presence = self.presence.entry(user.to_string()).or_insert(Presence {
            streams: 0,
            seen: Instant::now(),
        });
        presence.seen = Instant::now();
    }
}

/// A player counts as connected this long after their last call.
const HERE: Duration = Duration::from_secs(45);

struct Limits {
    register: Limiter<IpAddr>,
    guest: Limiter<IpAddr>,
    login: Limiter<IpAddr>,
    login_name: Limiter<String>,
    create: Limiter<IpAddr>,
    deal: Limiter<IpAddr>,
    scenario: Limiter<IpAddr>,
    chat: Limiter<String>,
    lobby: Limiter<String>,
    stats: Limiter<IpAddr>,
}

impl Default for Limits {
    fn default() -> Limits {
        let minutes = |m: u64| Duration::from_secs(60 * m);
        Limits {
            register: Limiter::new(5, minutes(60)),
            guest: Limiter::new(20, minutes(60)),
            login: Limiter::new(20, minutes(5)),
            login_name: Limiter::new(10, minutes(5)),
            create: Limiter::new(30, minutes(10)),
            deal: Limiter::new(60, minutes(1)),
            scenario: Limiter::new(60, minutes(1)),
            chat: Limiter::new(8, Duration::from_secs(10)),
            lobby: Limiter::new(60, minutes(1)),
            // The Stats page asks twice per change of filters.
            stats: Limiter::new(120, minutes(1)),
        }
    }
}

fn limited<K: std::hash::Hash + Eq>(limiter: &Limiter<K>, key: K, what: &str) -> Result<()> {
    limiter.take(key).map_err(|wait| {
        let secs = wait.as_secs().max(1);
        Error::TooMany(format!("too many {what}; try again in {secs}s"), wait)
    })
}

pub struct Arena {
    pub hub: Arc<Hub>,
    db: Arc<Db>,
    /// Finished games, as the history and players' pages show them.
    history: history::HistoryModel,
    /// Which of the official accounts' games have recordings to replay.
    official_replays: Arc<OnceLock<official::Replayable>>,
    /// dominion.games' leaderboards and the hosted accounts' ratings.
    official_ratings: OnceLock<crate::online::Ratings>,
    /// What agents from before models were recorded played ([`Db::unpinned_agent_models`]).
    unpinned: OnceLock<HashMap<String, dominion_protocol::lobby::AgentSetup>>,
    leaderboard: Mutex<records::Visibility>,
    /// Locked last, for a moment.
    agent_cards: Mutex<agent_cards::Excluded>,
    settings: Settings,
    state: Mutex<State>,
    /// Bumped whenever what `Arena::lobby` returns may have changed.
    lobby: watch::Sender<u64>,
    /// Bumped whenever something is said in the lobby or at a table.
    chat: watch::Sender<u64>,
    /// Bumped whenever an agent playing on dominion.games adds to its transcript.
    official_transcripts: watch::Sender<u64>,
    /// Running games' transcripts as [`Arena::assessments`] has read them, by game id.
    assessments: Mutex<HashMap<String, assessments::Reader>>,
    limits: Limits,
    /// When the slow part of [`Arena::sweep`] last ran.
    swept: Mutex<Option<Instant>>,
    start_checks: Mutex<HashMap<String, Vec<Weak<StartCheck>>>>,
    /// Draining for a restart: official accounts start no new games (`dominion games
    /// drain`).
    draining: std::sync::atomic::AtomicBool,
    /// Bumped whenever finished games or cached `game_stats` change.
    stats_generation: std::sync::atomic::AtomicU64,
    /// Cached snapshot of finished games (via `history`) + `game_stats` for fast stats queries.
    stats_cache: Mutex<Option<Arc<records::StatsCache>>>,
    /// Held while the snapshot is rebuilt, so that requests share one rebuild.
    stats_build: Mutex<()>,
    /// Asks the stats thread to rebuild the snapshot.
    stats_stale: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    pub(crate) prices: Arc<crate::usage::PriceCache>,
    /// The coached series under way. Locked before `state`.
    series: Mutex<series::Live>,
    /// What their coaches have to do now, for the runner. Nothing is locked under it.
    coaching: Mutex<Vec<crate::house::CoachJob>>,
    /// Bumped whenever a series changes.
    series_changes: watch::Sender<u64>,
    /// The table matches under way. Locked before `state`.
    matches: Mutex<matches::Live>,
}

pub(crate) type StartCheck = dyn Fn(&dominion_engine::GameConfig, &crate::hub::Meta) -> std::result::Result<(), String>
    + Send
    + Sync;

/// Counts an account as connected until dropped.
pub struct Attendance {
    arena: Weak<Arena>,
    user: String,
}

impl Drop for Attendance {
    fn drop(&mut self) {
        if let Some(arena) = self.arena.upgrade() {
            let mut state = lock(&arena.state);
            if let Some(p) = state.presence.get_mut(&self.user) {
                p.streams = p.streams.saturating_sub(1);
                p.seen = Instant::now();
            }
            drop(state);
            arena.bump();
        }
    }
}

impl Arena {
    /// The accounts and records kept with `hub`'s games (in memory if it keeps none),
    /// with the hub told about them.
    pub fn open(hub: Arc<Hub>, settings: Settings) -> std::io::Result<Arc<Arena>> {
        settings.validate_successors()?;
        let store = hub.store();
        let failed = |e: Error| std::io::Error::other(e.to_string());
        let db = Db::open(store.as_deref().map(|s| s.dir())).map_err(failed)?;
        // A finished game's id stays its record's, after the game itself is deleted.
        hub.reserve_ids(db.last_game_number().map_err(failed)?);
        let retained_table = hub
            .list()
            .into_iter()
            .filter_map(|game| {
                hub.meta(&game.game_id)
                    .ok()?
                    .table?
                    .strip_prefix('t')?
                    .parse::<u64>()
                    .ok()
            })
            .max()
            .unwrap_or(0);
        db.reserve_table_numbers(retained_table).map_err(failed)?;
        hub.set_timing(settings.timing);
        hub.set_max_games(settings.max_games);
        let db = Arc::new(db);
        let official_replays = Arc::new(OnceLock::new());
        let history = history::HistoryModel::new(vec![
            Box::new(records::ArenaRecords {
                db: db.clone(),
                hub: hub.clone(),
            }),
            Box::new(official::OfficialRecords {
                db: db.clone(),
                replayable: official_replays.clone(),
            }),
        ]);
        let arena = Arc::new(Arena {
            hub: hub.clone(),
            db,
            history,
            official_replays,
            official_ratings: OnceLock::new(),
            unpinned: OnceLock::new(),
            leaderboard: Mutex::new(records::Visibility::load(&settings)?),
            agent_cards: Mutex::new(agent_cards::Excluded::load(&settings)?),
            state: Mutex::new(State {
                pools: Arc::new(pool::Pools::load(&settings)?),
                ..Default::default()
            }),
            settings,
            lobby: watch::channel(0).0,
            chat: watch::channel(0).0,
            official_transcripts: watch::channel(0).0,
            assessments: Mutex::default(),
            limits: Limits::default(),
            swept: Mutex::new(None),
            draining: Default::default(),
            start_checks: Mutex::default(),
            stats_generation: std::sync::atomic::AtomicU64::new(0),
            stats_cache: Mutex::new(None),
            stats_build: Mutex::default(),
            stats_stale: Mutex::default(),
            prices: Default::default(),
            series: Mutex::default(),
            coaching: Mutex::default(),
            series_changes: watch::channel(0).0,
            matches: Mutex::default(),
        });
        let (on_end, users, ratings, announce, complete) = (
            Arc::downgrade(&arena),
            Arc::downgrade(&arena),
            Arc::downgrade(&arena),
            Arc::downgrade(&arena),
            Arc::downgrade(&arena),
        );
        hub.set_hooks(
            move |ended| {
                if let Some(arena) = on_end.upgrade() {
                    arena.record(ended);
                }
            },
            move |owners| match users.upgrade() {
                Some(arena) => arena.user_refs(owners),
                None => vec![None; owners.len()],
            },
            move |owners, pool| match ratings.upgrade() {
                Some(arena) => arena.seat_ratings(owners, pool),
                None => vec![],
            },
            move |game, line| {
                if let Some(arena) = announce.upgrade() {
                    arena.announce(game, line);
                }
            },
        );
        hub.set_agent_completer(move |agents| {
            if let Some(arena) = complete.upgrade() {
                arena.complete_seat_agents(agents);
            }
        });
        if let Err(e) = arena.sort_past_games() {
            eprintln!("dominion: sorting past games onto the leaderboards: {e}");
        }
        arena.restore_model_hosts().map_err(failed)?;
        for bot in &arena.settings.bots {
            if let Err(e) = arena.declare_bot(bot) {
                eprintln!("dominion: bot {}: {e}", bot.name);
            }
        }
        arena.restore_series().map_err(failed)?;
        arena.restore_matches().map_err(failed)?;
        arena.refresh_agent_limits().map_err(failed)?;
        for ended in hub.unrecorded() {
            arena.record(ended);
        }
        if store.is_some() {
            let indexer = Arc::downgrade(&arena);
            let (stale, rebuild) = std::sync::mpsc::channel();
            *lock(&arena.stats_stale) = Some(stale);
            let _ = std::thread::Builder::new()
                .name("stats-index".into())
                .spawn(move || {
                    let mut prices = None;
                    if let Some(arena) = indexer.upgrade() {
                        // Reads old transcripts the first time.
                        arena.agent_setups();
                        match arena.index_game_stats() {
                            Ok(0) => {}
                            Ok(n) => eprintln!("dominion: indexed advanced stats for {n} games"),
                            Err(e) => eprintln!("dominion: indexing game stats: {e}"),
                        }
                        prices = arena.db.has_usage().then(|| arena.prices.clone());
                        arena.warm_stats();
                    }
                    if prices.is_some_and(|p| p.refresh())
                        && let Some(arena) = indexer.upgrade()
                    {
                        arena.invalidate_stats();
                    }
                    while rebuild.recv().is_ok() {
                        while rebuild.try_recv().is_ok() {}
                        let Some(arena) = indexer.upgrade() else {
                            return;
                        };
                        arena.warm_stats();
                    }
                });
        }
        Ok(arena)
    }

    /// Registers an attached consumer's capabilities. Keeping the handle keeps the
    /// check active; every transport's table start uses the same checks.
    pub(crate) fn check_starts(&self, ident: &Ident, check: Arc<StartCheck>) -> Arc<StartCheck> {
        let mut checks = lock(&self.start_checks);
        checks
            .entry(ident.user.clone())
            .or_default()
            .push(Arc::downgrade(&check));
        check
    }

    pub(crate) fn account_id(&self, name: &str) -> Result<(String, UserKind)> {
        let user = self
            .db
            .user_by_name(name)?
            .ok_or_else(|| Error::NotFound("account no longer exists".into()))?;
        Ok((user.id.clone(), user.kind()))
    }

    pub(crate) fn account_ref(&self, id: &str) -> Result<UserRef> {
        Ok(self.user_ref(&self.user(id)?))
    }

    fn validate_start(
        &self,
        config: &dominion_engine::GameConfig,
        meta: &crate::hub::Meta,
    ) -> Result<()> {
        let active: Vec<Arc<StartCheck>> = {
            let mut checks = lock(&self.start_checks);
            checks.retain(|_, checks| {
                checks.retain(|c| c.strong_count() > 0);
                !checks.is_empty()
            });
            meta.owners
                .iter()
                .flatten()
                .flat_map(|user| checks.get(user).into_iter().flatten())
                .filter_map(Weak::upgrade)
                .collect()
        };
        for check in active {
            check(config, meta).map_err(Error::Conflict)?;
        }
        Ok(())
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    fn bump(&self) {
        self.lobby.send_modify(|v| *v += 1);
    }

    /// The lobby's version and its chat's counter, for the lobby feed.
    pub fn subscribe(&self) -> (watch::Receiver<u64>, watch::Receiver<u64>) {
        (self.lobby.subscribe(), self.chat.subscribe())
    }

    /// Account `id`, which whoever asks is signed in as.
    fn user(&self, id: &str) -> Result<User> {
        let gone = || Error::Unauthorized("that account no longer exists".into());
        self.db.user(id)?.ok_or_else(gone)
    }

    fn user_ref(&self, user: &User) -> UserRef {
        self.db.user_ref(&user.id).unwrap_or_else(|| UserRef {
            name: user.name.clone(),
            kind: user.kind(),
            rating: None,
            pools: vec![],
            owner: None,
            avatar: None,
        })
    }

    fn me_of(&self, user: &User) -> Result<Me> {
        let bots = self.db.bots_of(&user.id)?;
        Ok(Me {
            user: self.user_ref(user),
            rating: user.rating_info(Pool::Wide, self.skill_scale().as_ref()),
            pools: user.pool_ratings(),
            stats: user.stats(),
            bots: bots.iter().map(|b| self.user_ref(b)).collect(),
            admin: self.is_admin(user),
        })
    }

    /// The ratings in `pool` of the accounts playing a game's seats, for those who have
    /// one.
    fn seat_ratings(&self, owners: &[Option<String>], pool: Pool) -> Vec<Option<RatingInfo>> {
        let scale = self.skill_scale();
        let rated = |owner: &Option<String>| {
            let user = self.db.user(owner.as_deref()?).ok().flatten()?;
            (user.standing(pool).games > 0).then(|| user.rating_info(pool, scale.as_ref()))
        };
        owners.iter().map(rated).collect()
    }

    fn user_refs(&self, owners: &[Option<String>]) -> Vec<Option<UserRef>> {
        let who = |owner: &Option<String>| self.db.user_ref(owner.as_deref()?);
        owners.iter().map(who).collect()
    }

    /// Counts `ident` as connected until the result is dropped.
    pub fn attend(self: &Arc<Self>, ident: &Ident) -> Attendance {
        {
            let mut state = lock(&self.state);
            state.touch(&ident.user);
            if let Some(p) = state.presence.get_mut(&ident.user) {
                p.streams += 1;
            }
        }
        self.bump();
        Attendance {
            arena: Arc::downgrade(self),
            user: ident.user.clone(),
        }
    }

    /// Notes that `ident` is around.
    pub fn touch(&self, ident: &Ident) {
        lock(&self.state).touch(&ident.user);
    }

    /// The lobby as `ident` sees it.
    pub fn lobby(&self, ident: Option<&Ident>) -> Lobby {
        let games = match ident {
            Some(ident) => self.hub.seats_of(&ident.user, Duration::from_secs(3600)),
            None => vec![],
        };
        let user = ident.and_then(|i| self.db.user(&i.user).ok().flatten());
        let you = user.as_ref().and_then(|u| self.me_of(u).ok());
        let version = *self.lobby.borrow();
        let mut state = lock(&self.state);
        if let Some(user) = &user {
            state.touch(&user.id);
        }
        let house = self.house_info(&mut state, user.as_ref());
        let state = &*state;
        let agents = state.queue.iter().filter(|e| e.agent).count() as u32;
        let mine = user.as_ref().map(|u| u.id.as_str());
        Lobby {
            card_pools: state.pools.catalog.clone(),
            version,
            you,
            online: state.presence.keys().filter(|u| state.here(u)).count() as u32,
            searching: Searching {
                humans: state.queue.len() as u32 - agents,
                agents,
            },
            tables: (state.tables.values())
                .map(|t| self.info_of(state, t))
                .collect(),
            table: mine.and_then(|id| {
                let table = state.tables.get(state.seated.get(id)?)?;
                Some(table.mine(id))
            }),
            queue: mine.and_then(|id| state.queue_status(id)),
            games,
            house,
            bots: self.ready_bots(state, user.as_ref()),
            official: self.official_accounts(state),
        }
    }

    /// What happens on its own: forfeits, people who left, matches, things that expire.
    /// Called every few seconds.
    pub fn sweep(&self) {
        self.hub.notice_presence();
        self.hub.retry_snapshots();
        self.hub.forfeit_overdue();
        let changed = {
            let mut state = lock(&self.state);
            let left = state.drop_absent(&self.db);
            let seen = state.forget_matches();
            left || seen
        };
        if changed {
            self.bump();
        }
        self.run_matching();
        self.dispatch();
        let mut swept = lock(&self.swept);
        if swept.is_some_and(|at| at.elapsed() < Duration::from_secs(600)) {
            return;
        }
        *swept = Some(Instant::now());
        drop(swept);
        self.expire_sessions();
        let expired = (self.hub).expire(self.settings.keep_finished, self.settings.keep_idle);
        if expired > 0 {
            self.release_expired_tables();
            self.forget_chats();
            self.bump();
            self.dispatch();
        }
        let l = &self.limits;
        l.register.sweep();
        l.guest.sweep();
        l.login.sweep();
        l.login_name.sweep();
        l.create.sweep();
        l.deal.sweep();
        l.chat.sweep();
        l.lobby.sweep();
    }

    /// Stops hosting `games` now ([`Hub::retire`]): what became of each.
    pub fn retire(&self, games: &[String]) -> Vec<(String, std::result::Result<(), String>)> {
        let done: Vec<_> = (games.iter())
            .map(|id| (id.clone(), self.hub.retire(id).map_err(|e| e.to_string())))
            .collect();
        if done.iter().any(|(_, r)| r.is_ok()) {
            self.forget_chats();
            self.bump();
            self.dispatch();
        }
        done
    }

    /// Drops the chats of games no longer hosted.
    fn forget_chats(&self) {
        let games: std::collections::HashSet<String> =
            (self.hub.list().into_iter().map(|g| g.game_id)).collect();
        lock(&self.state).chats.retain(|channel, _| {
            channel
                .strip_prefix("game-")
                .is_none_or(|id| games.contains(id))
        });
    }

    /// Whether `ip` may create another game by hand now.
    pub fn may_create(&self, ip: IpAddr) -> Result<()> {
        limited(&self.limits.create, ip, "games created")
    }

    /// Whether `ip` may have another kingdom dealt now.
    pub fn may_deal(&self, ip: IpAddr) -> Result<()> {
        limited(&self.limits.deal, ip, "kingdoms dealt")
    }

    /// Whether `ip` may have another rules scenario run now.
    pub fn may_run_scenario(&self, ip: IpAddr) -> Result<()> {
        limited(&self.limits.scenario, ip, "scenarios run")
    }
}
