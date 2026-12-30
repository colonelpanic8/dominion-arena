//! Finished games: each lobby game's record, its players' ratings and tallies.

use super::db::{self, Db, Tally};
use super::history::{self, Ask, GameSource};
use super::house::Setups;
use super::{Arena, Error, Login, Result, User, pool};
use crate::hub::{Ended, Hub, lock, now_ms};
use crate::rating::{self, Scale};
use dominion_protocol::lobby::{
    AgentRun, AgentSetup, Arranged, CardCoverage, Expansion, GameRecord, HeadToHead,
    HeadToHeadQuery, History, HistoryQuery, KeptAccount, Leader, Leaderboard, LeaderboardQuery,
    LeaderboardVisibility, OfficialName, OfficialPlayer, PastGame, PastPlayer, PlayedBy,
    PlayerCoverage, Pool, Profile, RatingChange, RatingInfo, RecordPlayer, RecordedLevel,
    RecordedLevels, SeatAgent, Sitter, Source, UserKind, UserRef, Venue, split_model_effort,
};
use dominion_protocol::stats::{CardStat, GlobalStats, PlayerStats, StatsQuery};
use rusqlite::Transaction;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

/// The most rating deviation an anchor may have here to count, and the least spread of
/// the anchors' ratings: closer than that, they can't tell a slope.
const ANCHOR_DEVIATION: f64 = 100.0;

#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Visibility {
    hidden: Vec<String>,
}

impl Visibility {
    pub(super) fn load(settings: &super::Settings) -> std::io::Result<Self> {
        let kept = match &settings.leaderboard_file {
            Some(path) => super::files::load(path)?,
            None => None,
        };
        Ok(kept.unwrap_or_else(|| Self {
            hidden: settings.leaderboard_hidden.clone(),
        }))
    }
}

impl Arena {
    pub fn set_leaderboard_visibility(
        &self,
        ident: &super::Ident,
        change: &LeaderboardVisibility,
    ) -> Result<()> {
        if ident.agent || !self.is_admin(&self.user(&ident.user)?) {
            return Err(Error::Forbidden(
                "only admins can change leaderboard visibility".into(),
            ));
        }
        let user = self.named(&change.name)?;
        let key = user.name.to_lowercase();
        let mut current = lock(&self.leaderboard);
        let hidden = current
            .hidden
            .iter()
            .any(|name| name.trim().to_lowercase() == key);
        if hidden != change.visible {
            return Ok(());
        }
        let mut next = current.clone();
        next.hidden.retain(|name| name.trim().to_lowercase() != key);
        if !change.visible {
            next.hidden.push(user.name);
        }
        if let Some(path) = &self.settings.leaderboard_file {
            super::files::save(path, &next)
                .map_err(|e| Error::Storage(format!("saving leaderboard visibility: {e}")))?;
        }
        *current = next;
        Ok(())
    }

    /// Writes an ended game's record and counts it for its players, all or nothing. A
    /// game played only by seat tokens leaves none.
    pub(super) fn record(&self, ended: Ended) {
        let id = ended.id.clone();
        if let Some(table) = &ended.meta.table {
            self.table_game_over(&mut lock(&self.state), table, &id);
        }
        self.dispatch();
        if ended.meta.recorded || ended.meta.owners.iter().all(Option::is_none) {
            return;
        }
        match self.write_record(ended) {
            Ok(()) => {
                self.hub.set_recorded(&id);
                self.invalidate_stats();
            }
            Err(e) => eprintln!("dominion: recording game {id}: {e}"),
        }
        self.bump();
    }

    fn write_record(&self, ended: Ended) -> Result<()> {
        let Ended {
            id,
            meta,
            seed,
            info,
            setup,
            featured,
            emptied,
            activity,
        } = ended;
        let Some(result) = info.result else {
            return Ok(());
        };
        let now = meta.ended_at.unwrap_or_else(now_ms);
        let owner = |seat: u8| meta.owners.get(usize::from(seat)).cloned().flatten();
        let setups = lock(&self.state).house.setups();
        self.db.transaction(|tx| {
            if db::recorded(tx, &id)? {
                return Ok(());
            }
            let mut accounts: Vec<Option<User>> = vec![];
            for p in &result.players {
                accounts.push(match owner(p.index) {
                    Some(user) => db::user_in(tx, &user)?,
                    None => None,
                });
            }
            let rated = meta.rated && accounts.iter().all(Option::is_some);
            let voided = meta.voided.filter(|_| accounts.iter().all(Option::is_some));
            // A game made before pools were kept goes by its cards.
            let pool = (meta.pool)
                .or_else(|| rated.then(|| super::pool::of_dealt(&info.kingdom, &info.landscapes)));
            let counts_in = pool.unwrap_or_default();
            let before: Vec<rating::Rating> = (accounts.iter())
                .map(|u| u.as_ref().map(|u| u.standing(counts_in).rating))
                .map(Option::unwrap_or_default)
                .collect();
            let ranks: Vec<u32> = result.players.iter().map(|p| p.rank).collect();
            let after = rating::after_game(&before, &ranks, now / 1000);
            // Everyone tied for first has no win to show for it.
            let won = ranks.iter().filter(|&&r| r == 1).count() < ranks.len();
            // A series is rated and counted as one result of its own.
            let tallied = voided.is_none() && meta.series.is_none();
            let mut players = vec![];
            for (i, p) in result.players.iter().enumerate() {
                if let Some(user) = accounts[i].as_ref().filter(|_| tallied) {
                    let tally = Tally {
                        user: &user.id,
                        win: p.rank == 1 && won,
                        tie: !won,
                        rating: rated.then_some((counts_in, after[i])),
                    };
                    db::tally(tx, &tally)?;
                }
                let reported = meta.runs.get(usize::from(p.index)).cloned().flatten();
                let (agent, bot_owner) = match &accounts[i] {
                    Some(user) => who_played(
                        tx,
                        user,
                        &setups,
                        reported,
                        meta.launch_options.get(i).copied().unwrap_or_default(),
                    )?,
                    None => (None, None),
                };
                let control = meta.model_controls.get(usize::from(p.index));
                players.push(RecordPlayer {
                    seat: p.index,
                    name: p.name.clone(),
                    kind: accounts[i].as_ref().map(|u| u.kind()),
                    user: (accounts[i].as_ref())
                        .map(|u| u.name.clone())
                        .filter(|n| *n != p.name),
                    vp: p.vp,
                    rank: p.rank,
                    turns: p.turns,
                    resigned: p.resigned,
                    rating: rated.then(|| (before[i].rating, after[i].rating)),
                    level: None,
                    agent,
                    owner: bot_owner,
                    model: control.and_then(|c| c.aided.clone()),
                    held_by: match control.and_then(|c| c.held_by.as_ref()) {
                        Some(id) => db::user_in(tx, id)?.map(|u| u.name),
                        None => None,
                    },
                });
            }
            let record = GameRecord {
                game_id: id.clone(),
                started: meta.started,
                ended: now,
                source: meta.source,
                series: meta.series.clone(),
                match_game: meta.match_game.clone(),
                rated,
                pool,
                voided,
                reason: (meta.ended.clone())
                    .or(result.reason.clone())
                    .unwrap_or_default(),
                kingdom: info.kingdom.clone(),
                landscapes: info.landscapes.clone(),
                others: setup,
                featured,
                emptied,
                players,
                seed: Some(seed),
                version: crate::commit(),
            };
            let users: Vec<Option<String>> = (accounts.iter())
                .map(|u| u.as_ref().map(|u| u.id.clone()))
                .collect();
            db::add_record(tx, Venue::Arena, &record, &users)?;
            if let Some(act) = &activity {
                db::set_game_stats_in(tx, &record.game_id, crate::stats::STATS_VERSION, act)?;
            }
            Ok(())
        })
    }

    /// The line from Wide ratings here to dominion.games skill, through the anchors whose
    /// rating here is settled.
    pub(super) fn skill_scale(&self) -> Option<Scale> {
        let now = now_ms() / 1000;
        let points: Vec<(f64, f64)> = (self.settings.skill_anchors.iter())
            .filter_map(|a| {
                let user = self.db.user_by_name(&a.player).ok().flatten()?;
                let wide = user.standing(Pool::Wide);
                let settled = wide.games > 0 && wide.rating.deviation_at(now) <= ANCHOR_DEVIATION;
                settled.then_some((wide.rating.rating, a.skill))
            })
            .collect();
        Scale::fit(&points, ANCHOR_DEVIATION)
    }

    fn named(&self, name: &str) -> Result<User> {
        (self.db.user_by_name(name)?)
            .ok_or_else(|| Error::NotFound(format!("nobody is called {name}")))
    }

    /// A player's page.
    pub fn profile(&self, name: &str) -> Result<Profile> {
        let user = self.named(name)?;
        let ask = Ask {
            user: Some(&user.id),
            ..Ask::default()
        };
        let mut recent = self.history.find(&ask, u64::MAX, 20)?.games;
        let about = matches!(user.login, Login::House)
            .then(|| lock(&self.state).house.about_of(&user.name))
            .flatten();
        let setups = self.agent_setups();
        complete_agents(&mut recent, &setups);
        let agent = matches!(user.login, Login::House).then(|| agent_of(&user, &setups, &recent));
        let mut histories = self.rating_histories(&user)?;
        let mut pools = user.pool_ratings();
        for p in &mut pools {
            p.history = histories.remove(&p.pool).unwrap_or_default();
        }
        Ok(Profile {
            user: self.user_ref(&user),
            rating: user.rating_info(Pool::Wide, self.skill_scale().as_ref()),
            stats: user.stats(),
            official_games: self.history.count(&user.id, Venue::Official)?,
            official_names: self.official_names(&user)?,
            agent,
            about,
            rating_history: histories.remove(&Pool::Wide).unwrap_or_default(),
            pools,
            recent,
        })
    }

    /// What each rated game `user` finished did to their rating in its pool, oldest first.
    fn rating_histories(&self, user: &User) -> Result<HashMap<Pool, Vec<RatingChange>>> {
        let ask = Ask {
            user: Some(&user.id),
            venue: Some(Venue::Arena),
            rated: true,
            ..Ask::default()
        };
        let theirs = |p: &&PastPlayer| {
            (p.account.as_deref()).is_some_and(|a| a.eq_ignore_ascii_case(&user.name))
        };
        let mut histories: HashMap<Pool, Vec<RatingChange>> = HashMap::new();
        for g in self.history.all(&ask)?.iter().rev() {
            let Some((before, after)) = g.players.iter().find(theirs).and_then(|p| p.rating) else {
                continue;
            };
            let history = histories.entry(g.pool.unwrap_or_default()).or_default();
            history.push(RatingChange {
                ended: g.ended,
                before,
                after,
            });
        }
        Ok(histories)
    }

    /// The names `user` played under on dominion.games, most games first.
    fn official_names(&self, user: &User) -> Result<Vec<OfficialName>> {
        let ask = Ask {
            user: Some(&user.id),
            venue: Some(Venue::Official),
            ..Ask::default()
        };
        let mut names: Vec<OfficialName> = vec![];
        for game in self.history.all(&ask)? {
            let theirs = |p: &&PastPlayer| {
                (p.account.as_deref()).is_some_and(|a| a.eq_ignore_ascii_case(&user.name))
            };
            let Some(seat) = game.players.iter().find(theirs) else {
                continue;
            };
            match names
                .iter_mut()
                .find(|n| n.name.eq_ignore_ascii_case(&seat.name))
            {
                Some(n) => n.games += 1,
                None => names.push(OfficialName {
                    name: seat.name.clone(),
                    games: 1,
                }),
            }
        }
        names.sort_by_key(|n| std::cmp::Reverse(n.games));
        Ok(names)
    }

    /// Player `name` on dominion.games, as the games recorded here know them.
    pub fn official_player(&self, name: &str) -> Result<OfficialPlayer> {
        let ask = Ask {
            venue: Some(Venue::Official),
            player: Some(name),
            ..Ask::default()
        };
        let mut games = self.history.all(&ask)?;
        complete_agents(&mut games, &self.agent_setups());
        let kept = (lock(&self.state).official.values())
            .find(|o| o.info.account.eq_ignore_ascii_case(name))
            .map(|o| KeptAccount {
                id: o.info.id.clone(),
                owner: o.info.owner.clone(),
            });
        let theirs = |p: &PastPlayer| p.name.eq_ignore_ascii_case(name);
        let seats: Vec<_> = (games.iter())
            .filter_map(|g| g.players.iter().find(|p| theirs(p)).map(|seat| (g, seat)))
            .collect();
        if seats.is_empty() && kept.is_none() {
            return Err(Error::NotFound(format!(
                "no game here has {name} on dominion.games"
            )));
        }
        let mut played_by: Vec<Sitter> = vec![];
        let mut levels: BTreeMap<usize, Vec<RecordedLevel>> = BTreeMap::new();
        for &(game, seat) in &seats {
            if let Some(level) = seat.level {
                levels
                    .entry(game.players.len())
                    .or_default()
                    .push(RecordedLevel {
                        started: game.started,
                        level,
                    });
            }
            if seat.account.is_none() {
                continue;
            }
            let who = history::player_key(seat);
            let same = |s: &&mut Sitter| history::player_key(&s.seat) == who;
            let sitter = match played_by.iter_mut().find(same) {
                Some(s) => s,
                None => {
                    played_by.push(Sitter {
                        seat: PastPlayer {
                            agent: None,
                            ..seat.clone()
                        },
                        games: 0,
                        wins: 0,
                    });
                    played_by.last_mut().expect("just pushed")
                }
            };
            sitter.games += 1;
            sitter.wins += u32::from(seat.rank == 1);
        }
        played_by.sort_by_key(|s| std::cmp::Reverse(s.games));
        let recorded_levels = levels
            .into_iter()
            .map(|(players, mut points)| {
                points.sort_by_key(|p| p.started);
                RecordedLevels { players, points }
            })
            .collect();
        Ok(OfficialPlayer {
            name: seats
                .first()
                .map_or(name.to_string(), |(_, s)| s.name.clone()),
            kept,
            games: seats.len() as u32,
            level: seats.iter().find_map(|(_, s)| s.level),
            recorded_levels,
            played_by,
            opponents: history::head_to_head_of(&games, theirs),
        })
    }

    /// Finished games, newest first, as `q` asks.
    pub fn history(&self, q: &HistoryQuery) -> Result<History> {
        let user = q.user.as_deref().map(|name| self.named(name)).transpose()?;
        let setups = self.agent_setups();
        let complete = |g: &mut PastGame| complete_agents(std::slice::from_mut(g), &setups);
        let boards = q
            .boards
            .as_deref()
            .map(serde_json::from_str::<StatsQuery>)
            .transpose()
            .map_err(|_| Error::BadRequest("Invalid board filters".into()))?;
        let accept = |g: &PastGame| {
            crate::stats::flow::matches(
                g,
                q.style.as_deref(),
                q.user.as_deref(),
                q.model.as_deref(),
                boards.as_ref(),
            )
        };
        let enrich = |games: &mut [PastGame]| self.db.add_flows(games);
        let ask = Ask {
            accept: Some(&accept),
            enrich: if q.style.is_some() {
                Some(&enrich)
            } else {
                None
            },

            user: user.as_ref().map(|u| u.id.as_str()),
            venue: q.venue,
            rated: q.rated,
            voided: q.voided,
            text: q.q.as_deref(),
            vs: q.vs.as_deref(),
            vs_model: q.vs_model.as_deref(),
            player: q.player.as_deref(),
            complete: Some(&complete),
        };
        let before = history::Cursor {
            before: q.before.unwrap_or(u64::MAX),
            after_id: q.after_id.clone(),
        };
        let mut page = self
            .history
            .find(&ask, before, q.limit.unwrap_or(20).clamp(1, 100))?;
        if q.style.is_none() {
            enrich(&mut page.games)?;
        }
        self.add_usage(&mut page.games)?;
        Ok(page)
    }

    /// A player's record against everyone they played, over their finished games `q`
    /// picks.
    pub fn head_to_head(&self, name: &str, q: &HeadToHeadQuery) -> Result<HeadToHead> {
        let user = self.named(name)?;
        let setups = self.agent_setups();
        let complete = |g: &mut PastGame| complete_agents(std::slice::from_mut(g), &setups);
        let ask = Ask {
            user: Some(&user.id),
            venue: q.venue,
            rated: q.rated,
            complete: Some(&complete),
            ..Ask::default()
        };
        let games = self.history.all(&ask)?;
        Ok(HeadToHead {
            opponents: history::head_to_head(&games, &user.name),
        })
    }

    /// The rated players `q` asks for, best first.
    pub fn leaderboard(&self, q: &LeaderboardQuery) -> Result<Leaderboard> {
        let limit = q.limit.unwrap_or(50).clamp(1, 200);
        let hidden = self.hidden_leaders();
        let setups = self.agent_setups();
        let superseded: HashMap<_, _> = setups
            .iter()
            .filter_map(|(name, setup)| {
                let next = self.settings.successor(setup.model.as_deref()?)?;
                Some((name, next))
            })
            .collect();
        let mut excluded = if q.include_hidden {
            vec![]
        } else {
            hidden.clone()
        };
        if !q.include_superseded {
            excluded.extend(superseded.keys().copied().cloned());
        }
        let now = now_ms() / 1000;
        let leaders = self
            .db
            .leaders(q.pool, q.only, limit, q.offset, &excluded, now)?;
        let scale = self.skill_scale();
        let mut players = vec![];
        for (i, u) in leaders.iter().enumerate() {
            let agent = self.leader_agent(u, &setups)?;
            let rating = u.rating_info_at(q.pool, scale.as_ref(), now);
            players.push(Leader {
                provisional: RatingInfo::provisional(rating.games, rating.deviation),
                superseded_by: superseded.get(&u.name.to_lowercase()).copied().cloned(),
                rank: q.offset + i as u32 + 1,
                hidden: q.include_hidden && hidden.contains(&u.name.to_lowercase()),
                user: self.user_ref(u),
                rating,
                agent,
            });
        }
        Ok(Leaderboard { players })
    }

    /// The names left out of the default standings, in lower case.
    fn hidden_leaders(&self) -> Vec<String> {
        (lock(&self.leaderboard).hidden.iter())
            .map(|n| n.trim().to_lowercase())
            .collect()
    }

    /// What `u` is, if it is one of the server's agents.
    fn leader_agent(&self, u: &User, setups: &Setups) -> Result<Option<SeatAgent>> {
        if !matches!(u.login, Login::House) {
            return Ok(None);
        }
        // Their latest games say what played them once they are no longer offered.
        let recent = match setups.contains_key(&u.name.to_lowercase()) {
            true => vec![],
            false => {
                let ask = Ask {
                    user: Some(&u.id),
                    ..Ask::default()
                };
                self.history.find(&ask, u64::MAX, 5)?.games
            }
        };
        Ok(Some(agent_of(u, setups, &recent)))
    }

    /// How much of each expansion the bots and agents rated in any pool play.
    pub fn card_coverage(&self) -> Result<CardCoverage> {
        let rated = self.db.rated_machines(&self.hidden_leaders())?;
        let setups = self.agent_setups();
        let mut players = vec![];
        for u in &rated {
            let out = self.unplayable(u);
            players.push(PlayerCoverage {
                user: self.user_ref(u),
                agent: self.leader_agent(u, &setups)?,
                plays: pool::covered().map(|s| pool::count(s, &out)).collect(),
            });
        }
        // Stable: ties stay in order of name.
        players.sort_by_key(|p| std::cmp::Reverse(p.piles()));
        let expansion = |s: dominion_engine::Set| Expansion {
            name: s.name().to_string(),
            counted: pool::counted(s),
            cards: pool::count(s, &BTreeSet::new()),
        };
        Ok(CardCoverage {
            expansions: pool::covered().map(expansion).collect(),
            players,
        })
    }

    /// Rate-limits stats requests per client IP.
    pub fn may_stats(&self, ip: std::net::IpAddr) -> Result<()> {
        super::limited(&self.limits.stats, ip, "stats requests")
    }

    /// Marks cached stats data stale after a game is recorded, voided, rated, or indexed.
    pub(super) fn invalidate_stats(&self) {
        self.stats_generation
            .fetch_add(1, std::sync::atomic::Ordering::Release);
        if let Some(stale) = lock(&self.stats_stale).as_ref() {
            let _ = stale.send(());
        }
    }

    /// Rebuilds a stale snapshot, and what the Stats page opens with, before a request
    /// needs them.
    pub(super) fn warm_stats(&self) {
        let opening = StatsQuery {
            players: Some(2),
            ..StatsQuery::default()
        };
        if let Err(e) = self.global_stats(&opening) {
            eprintln!("dominion: reading games for stats: {e}");
        }
    }

    fn cached_stats(&self) -> Option<Arc<StatsCache>> {
        let generation = self
            .stats_generation
            .load(std::sync::atomic::Ordering::Acquire);
        lock(&self.stats_cache)
            .as_ref()
            .filter(|c| c.generation == generation)
            .cloned()
    }

    /// Loads (or returns the cached) history read-model snapshot and current-version
    /// `game_stats` map. Reads finished games strictly through `self.history`.
    fn stats_snapshot(&self) -> Result<Arc<StatsCache>> {
        if let Some(cached) = self.cached_stats() {
            return Ok(cached);
        }
        let _building = lock(&self.stats_build);
        if let Some(cached) = self.cached_stats() {
            return Ok(cached);
        }
        let generation = self
            .stats_generation
            .load(std::sync::atomic::Ordering::Acquire);
        let mut games = self.history.all(&Ask::default())?;
        let setups = self.agent_setups();
        complete_agents(&mut games, &setups);
        self.add_usage(&mut games)?;
        let snapshot = Arc::new(StatsCache {
            generation,
            games,
            activities: self.db.game_stats_map(crate::stats::STATS_VERSION)?,
            summaries: Recent::default(),
            cards: Recent::default(),
            players: Recent::default(),
        });
        if self
            .stats_generation
            .load(std::sync::atomic::Ordering::Acquire)
            == generation
        {
            *lock(&self.stats_cache) = Some(snapshot.clone());
        }
        Ok(snapshot)
    }

    /// Returns the number of games indexed. Leave failures eligible for the next run.
    pub fn index_game_stats(&self) -> Result<usize> {
        use crate::hub::ActivityError;
        let version = crate::stats::STATS_VERSION;
        let ids = self.db.arena_games_needing_stats(version)?;
        let (mut indexed, mut missing, mut unreadable, mut invalid) = (0, 0, 0, 0);
        for id in ids {
            match self.hub.game_activity(&id) {
                Ok(activity) => {
                    if let Err(error) = self.db.set_game_stats(&id, version, &activity) {
                        if indexed > 0 {
                            self.invalidate_stats();
                        }
                        return Err(error);
                    }
                    indexed += 1;
                }
                Err(ActivityError::Missing) => missing += 1,
                Err(error) => {
                    match error {
                        ActivityError::Read(_) => unreadable += 1,
                        _ => invalid += 1,
                    }
                    eprintln!("indexing stats for {id}: {error}");
                }
            }
        }
        if missing + unreadable + invalid > 0 {
            eprintln!(
                "stats skipped {missing} missing, {unreadable} unreadable, {invalid} invalid snapshots"
            );
        }
        if indexed > 0 {
            self.invalidate_stats();
        }
        Ok(indexed)
    }

    /// Global advanced statistics, card meta, and player/agent comparisons.
    pub fn global_stats(&self, q: &StatsQuery) -> Result<GlobalStats> {
        Ok(GlobalStats {
            cards: self.card_stats(q)?,
            ..self.stats_summary(q)?
        })
    }

    /// The card meta of [`Arena::global_stats`].
    pub fn card_stats(&self, q: &StatsQuery) -> Result<Vec<CardStat>> {
        let stats = self.stats_snapshot()?;
        Ok(stats.cards.get_or(q.clone(), || {
            crate::stats::compute_cards(&stats.games, &stats.activities, q)
        }))
    }

    /// [`Arena::global_stats`] with `cards` left empty.
    pub fn stats_summary(&self, q: &StatsQuery) -> Result<GlobalStats> {
        let stats = self.stats_snapshot()?;
        let users = self.db.all_users()?;
        let setups = self.agent_setups();
        let mut by_key = Accounts::with_capacity(users.len());
        for u in &users {
            let key = u.name.to_ascii_lowercase();
            let agent = matches!(u.login, Login::House).then(|| agent_of(u, &setups, &[]));
            let wide = u.standing(Pool::Wide);
            let rating = (wide.games > 0).then_some(wide.rating.rating);
            by_key.insert(key, (self.user_ref(u), agent, rating));
        }
        let key = (q.clone(), by_key);
        Ok(stats.summaries.get_or(key.clone(), || {
            crate::stats::compute_summary(&stats.games, &stats.activities, q, |k| {
                key.1.get(k).cloned()
            })
        }))
    }

    /// Advanced statistics for Arena account `name`.
    pub fn player_stats(&self, name: &str, q: &StatsQuery) -> Result<PlayerStats> {
        let user = self.named(name)?;
        Ok(self.stats_snapshot()?.player(&user.name, false, q))
    }

    /// Advanced statistics for dominion.games player `name`.
    pub fn official_player_stats(&self, name: &str, q: &StatsQuery) -> Result<PlayerStats> {
        let snapshot = self.stats_snapshot()?;
        let stats = snapshot.player(name, true, q);
        if stats.overview.games == 0 {
            let has_any = snapshot.games.iter().any(|g| {
                g.venue == Venue::Official
                    && g.players.iter().any(|p| p.name.eq_ignore_ascii_case(name))
            });
            if !has_any {
                return Err(Error::NotFound(format!(
                    "no game here has {name} on dominion.games"
                )));
            }
        }
        Ok(stats)
    }
    /// Every known agent setup: the models old transcripts name, overlaid with those pinned
    /// in SQLite, then with the live setups last offered by the runner, so retired agents
    /// and offline runners still resolve to their versioned models.
    pub(super) fn agent_setups(&self) -> Setups {
        let mut setups = self.unpinned.get_or_init(|| self.unpinned_setups()).clone();
        if let Ok(pins) = self.db.all_house_models() {
            for (name, pin) in pins {
                setups.insert(
                    name.trim().to_lowercase(),
                    AgentSetup {
                        agent: name,
                        program: pin.program,
                        model: Some(pin.model),
                        effort: pin.effort,
                        ..AgentSetup::default()
                    },
                );
            }
        }
        for (key, setup) in lock(&self.state).house.setups() {
            setups.insert(key, setup);
        }
        setups
    }

    fn unpinned_setups(&self) -> Setups {
        let models = self.db.unpinned_agent_models().unwrap_or_else(|e| {
            eprintln!("dominion: the models of old agents are unknown: {e}");
            vec![]
        });
        (models.into_iter())
            .map(|(name, id)| {
                let (model, effort) = split_model_effort(&id);
                let setup = AgentSetup {
                    agent: name.clone(),
                    model: Some(model),
                    effort,
                    ..AgentSetup::default()
                };
                (name.trim().to_lowercase(), setup)
            })
            .collect()
    }

    /// Fills in missing model metadata on games' seat agents from known setups, which are
    /// read only if some is missing.
    pub(super) fn complete_seat_agents(&self, mut agents: Vec<&mut SeatAgent>) {
        agents.retain(|a| a.model.is_none() || a.program.is_none() || a.name.is_none());
        if agents.is_empty() {
            return;
        }
        let setups = self.agent_setups();
        for agent in agents {
            complete_seat_agent(agent, &setups);
        }
    }
}

/// Finds a display name for `agent`'s model from any known setup playing the same model.
fn model_name_from(agent: &SeatAgent, setups: &Setups) -> Option<String> {
    let key = agent.model_key();
    setups.values().find_map(|s| {
        let same = match (&key, SeatAgent::from(s).model_key()) {
            (Some(a), Some(b)) => a == &b,
            _ => s.model.is_some() && s.model == agent.model,
        };
        (same && s.model_name != s.model)
            .then(|| s.model_name.clone())
            .flatten()
    })
}

/// Fills in missing model, program, effort and display name on `a` from `setups`.
pub(super) fn complete_seat_agent(a: &mut SeatAgent, setups: &Setups) {
    if a.model.is_none()
        && let Some(setup) = setups.get(&a.agent.trim().to_lowercase())
    {
        *a = SeatAgent {
            agent: std::mem::take(&mut a.agent),
            runner_strategy: a.runner_strategy,
            speed: a.speed,
            ..SeatAgent::from(setup)
        };
    } else {
        if let Some(setup) = setups.get(&a.agent.trim().to_lowercase()) {
            let same_model = match (a.model_key(), SeatAgent::from(setup).model_key()) {
                (Some(x), Some(y)) => x == y,
                _ => a.model == setup.model,
            };
            if same_model {
                if a.program.is_none() && !setup.program.is_empty() {
                    a.program = Some(setup.program.clone());
                }
                if a.effort.is_none() {
                    a.effort = setup.effort.clone();
                }
            }
        }
        if a.name.is_none() || a.name == a.model {
            a.name = model_name_from(a, setups).or_else(|| a.name.clone());
        }
    }
}

type ActivityMap = HashMap<String, crate::stats::GameActivity>;

/// Each account as the stats show it, by lowercase name: its agent and its rating.
type Accounts = HashMap<String, (UserRef, Option<SeatAgent>, Option<f64>)>;

/// Cached history & activity snapshot shared across concurrent stats queries, with the
/// answers worked out from it.
pub(super) struct StatsCache {
    generation: u64,
    games: Vec<PastGame>,
    activities: ActivityMap,
    /// Accounts change without the games changing.
    summaries: Recent<(StatsQuery, Accounts), GlobalStats>,
    cards: Recent<StatsQuery, Vec<CardStat>>,
    /// By name, whether that is a dominion.games name, and filters.
    players: Recent<(String, bool, StatsQuery), PlayerStats>,
}

impl StatsCache {
    fn player(&self, name: &str, official: bool, q: &StatsQuery) -> PlayerStats {
        (self.players).get_or((name.to_string(), official, q.clone()), || {
            crate::stats::compute_player(name, official, &self.games, &self.activities, q)
        })
    }
}

/// The answers given last, newest first.
struct Recent<K, V>(Mutex<Vec<(K, Arc<V>)>>);

impl<K, V> Default for Recent<K, V> {
    fn default() -> Self {
        Recent(Mutex::default())
    }
}

impl<K: PartialEq, V: Clone> Recent<K, V> {
    const LIMIT: usize = 32;

    fn get_or(&self, key: K, compute: impl FnOnce() -> V) -> V {
        let kept = lock(&self.0)
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.clone());
        if let Some(kept) = kept {
            return V::clone(&kept);
        }
        let value = compute();
        let mut recent = lock(&self.0);
        recent.insert(0, (key, Arc::new(value.clone())));
        recent.truncate(Self::LIMIT);
        value
    }
}

/// What one of the server's agents is: as it is offered now, else as it played its latest
/// of `recent`, else only its name. A model offered without a name of its own takes the
/// name another offer gives it.
fn agent_of(user: &User, setups: &Setups, recent: &[PastGame]) -> SeatAgent {
    let latest = recent.iter().find_map(|g| {
        let seat = (g.players.iter()).find(|p| p.account.as_deref() == Some(&user.name));
        match &seat?.played_by {
            PlayedBy::Agent(a) if a.model.is_some() => Some(a.clone()),
            _ => None,
        }
    });
    let played = latest.as_ref().map(|a| a.supplements.clone());
    let mut agent = (setups.get(&user.name.to_lowercase()).map(SeatAgent::from))
        .or(latest)
        .unwrap_or_else(|| SeatAgent {
            agent: user.name.clone(),
            ..SeatAgent::default()
        });
    // An offer names no playbook: its supplements are those it last played with.
    if agent.supplements.is_empty() {
        agent.supplements = played.unwrap_or_default();
    }
    if agent.name.is_none() || agent.name == agent.model {
        agent.name = model_name_from(&agent, setups).or(agent.name);
    }
    agent
}

/// What played a seat of account `user`'s, to keep in its record: one of the server's
/// agents as its runner `reported` it (its model's name from `setups`), else as it was last
/// offered; or a user's bot's owner.
pub(super) fn who_played(
    tx: &Transaction<'_>,
    user: &User,
    setups: &Setups,
    reported: Option<AgentRun>,
    options: dominion_protocol::lobby::LaunchOptions,
) -> Result<(Option<AgentRun>, Option<String>)> {
    Ok(match &user.login {
        Login::House => {
            let known = setups.get(&user.name.to_lowercase());
            let run = match reported {
                Some(mut run) => {
                    if run.setup.model_name.is_none() {
                        run.setup.model_name = known.and_then(|k| k.model_name.clone());
                    }
                    run
                }
                None => AgentRun {
                    setup: AgentSetup {
                        runner_strategy: options.strategy,
                        speed: options.speed.or_else(|| known.and_then(|s| s.speed)),
                        agent: user.name.clone(),
                        ..known.cloned().unwrap_or_default()
                    },
                    attempts: vec![],
                },
            };
            (Some(run), None)
        }
        Login::Bot { owner, .. } => (None, db::user_in(tx, owner)?.map(|o| o.name)),
        _ => (None, None),
    })
}

/// Fills in agent seats with missing metadata (an official account's, one recorded before
/// its runner offered it, or one recorded without a display name) from known setups.
fn complete_agents(games: &mut [PastGame], setups: &Setups) {
    for p in games.iter_mut().flat_map(|g| &mut g.players) {
        if let PlayedBy::Agent(a) = &mut p.played_by {
            complete_seat_agent(a, setups);
        }
    }
}

/// What played a seat with no account here, or one recorded before what played it was
/// kept: what its account says now.
pub(super) type Recall<'a> = &'a dyn Fn(&str) -> Option<PlayedBy>;

/// What account `name` says played its seats: one of the server's agents, or a user's bot.
pub(super) fn recall(db: &Db, name: &str) -> Option<PlayedBy> {
    let user = db.user_by_name(name).ok()??;
    match &user.login {
        Login::House => Some(PlayedBy::Agent(SeatAgent {
            agent: user.name,
            ..SeatAgent::default()
        })),
        Login::Bot { owner, .. } => Some(PlayedBy::Bot {
            owner: db.user(owner).ok().flatten().map(|o| o.name),
        }),
        _ => None,
    }
}

/// A stored record as the history shows it.
pub(super) fn past_game(record: GameRecord, venue: Venue, recall: Recall<'_>) -> PastGame {
    let official = venue == Venue::Official;
    // A game made directly has accounts only in the seats the server's agents played.
    let agents = record.players.iter().any(|p| p.kind.is_some());
    PastGame {
        flow: None,
        usage: vec![],
        venue,
        arranged: match record.source {
            Source::Automatch => Some(Arranged::Automatch),
            Source::Table => Some(Arranged::Table),
            Source::Direct if agents => Some(Arranged::Agents),
            Source::Direct => Some(Arranged::Tokens),
            Source::Series => Some(Arranged::Series),
            Source::Official => None,
        },
        series: record.series,
        match_game: record.match_game,
        official_id: None,
        open: false,
        replayable: false,
        started: record.started,
        ended: record.ended,
        rated: record.rated,
        pool: record.pool,
        voided: record.voided,
        reason: record.reason,
        kingdom: record.kingdom,
        landscapes: record.landscapes,
        others: record.others,
        featured: record.featured,
        emptied: record.emptied,
        players: (record.players.into_iter())
            .map(|p| {
                // An Arena seat's name is its account's; an official one's is the official
                // account's, whatever played it here.
                let account =
                    (p.user.clone()).or((p.kind.is_some() && !official).then(|| p.name.clone()));
                let played_by = match (&p.agent, p.kind) {
                    (Some(run), _) => PlayedBy::Agent(SeatAgent::from(&run.setup)),
                    (None, Some(UserKind::Registered)) => PlayedBy::Person,
                    (None, Some(UserKind::Guest)) => PlayedBy::Guest,
                    (None, Some(UserKind::Bot)) => match p.owner {
                        Some(owner) => PlayedBy::Bot { owner: Some(owner) },
                        None => (account.as_deref())
                            .and_then(recall)
                            .unwrap_or(PlayedBy::Bot { owner: None }),
                    },
                    (None, None) if official => PlayedBy::Official,
                    (None, None) => PlayedBy::Token,
                };
                PastPlayer {
                    account,
                    played_by,
                    seat: p.seat,
                    name: p.name,
                    vp: p.vp,
                    rank: p.rank,
                    turns: p.turns,
                    resigned: p.resigned,
                    rating: p.rating,
                    level: p.level,
                    agent: p.agent,
                    model: p.model,
                    held_by: p.held_by,
                }
            })
            .collect(),
        seed: record.seed,
        version: record.version,
        id: record.game_id,
    }
}

/// The records of Arena's own games, written when each ends.
pub(super) struct ArenaRecords {
    pub db: Arc<Db>,
    pub hub: Arc<Hub>,
}

impl GameSource for ArenaRecords {
    fn venue(&self) -> Venue {
        Venue::Arena
    }

    fn page(
        &self,
        user: Option<&str>,
        cursor: &super::history::Cursor,
        limit: usize,
    ) -> Result<Vec<PastGame>> {
        let records = self.db.games(Venue::Arena, user, cursor, limit)?;
        let games = records.into_iter().map(|r| {
            let mut game = past_game(r, Venue::Arena, &|name| recall(&self.db, name));
            game.open = self.hub.meta(&game.id).is_ok();
            game
        });
        Ok(games.collect())
    }

    fn count(&self, user: &str) -> Result<u32> {
        self.db.count_games(Venue::Arena, user)
    }
}
