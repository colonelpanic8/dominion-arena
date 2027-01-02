//! Automatch: players search for a game, and the server pairs those whose searches fit
//! each other, closest in rating first, into a game with a random kingdom.

use super::agent_cards::{leave_out, with_bringers};
use super::pool::{self, Standings};
use super::{Arena, Ident, Login, Result, State, User, bad, conflict, limited};
use crate::hub::{self, Meta, lock, now_ms};
use dominion_engine::KINGDOM_PILES;
use dominion_protocol::api::DealRequest;
use dominion_protocol::lobby::{
    MatchRequest, Opponents, Pool, QueueState, QueueStatus, Source, UserKind,
};
use rand::seq::SliceRandom;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub(super) struct Entry {
    pools: Arc<pool::Pools>,
    pub user: String,
    /// The bot's owner, or the account itself: no game pairs two of one owner's.
    owner: String,
    pub agent: bool,
    /// A connected bot matched with a search, not one searching itself.
    connected: bool,
    guest: bool,
    standings: Standings,
    request: MatchRequest,
    /// Milliseconds since the Unix epoch.
    since: u64,
    /// Never dealt to them at random: their Banned list and what their Allowed list
    /// leaves out.
    excluded: BTreeSet<String>,
}

pub(super) struct Matched {
    game: String,
    request: MatchRequest,
    since: u64,
    at: Instant,
}

/// An opponent's seat, kept while its game is set up.
enum Kept<'a> {
    House(super::house::Reservation<'a>),
    /// Held until dropped.
    Bot(#[allow(dead_code)] super::bots::Booking<'a>),
}

/// How long a found game is shown as the search's result.
const SHOWN: Duration = Duration::from_secs(120);

fn fits(a: &Entry, b: &Entry) -> bool {
    let wants = |x: &Entry, y: &Entry| match x.request.opponents {
        Opponents::Any => true,
        Opponents::Humans => !y.agent,
        Opponents::Agents => y.agent,
    };
    a.owner != b.owner && wants(a, b) && wants(b, a)
}

/// The card pool a game of `group` is dealt from and rated in: the widest that every search
/// accepts and every player plays enough of. Players no pool fits, and who ask for none,
/// can still play unrated (`Some(None)`) with the cards they share.
fn deal<'a>(group: impl IntoIterator<Item = &'a Entry>) -> Option<Option<Pool>> {
    let group: Vec<&Entry> = group.into_iter().collect();
    let out = excluded(group.iter().copied());
    let accepted = |p: Pool| (group.iter()).all(|e| e.request.pool.is_none_or(|asked| asked == p));
    let pools = &group.first()?.pools;
    if let Some(pool) = pools
        .catalog
        .active()
        .map(|p| p.id)
        .find(|&p| accepted(p) && pools.open_to(p, &out))
    {
        return Some(Some(pool));
    }
    let free = group.iter().all(|e| e.request.pool.is_none())
        && super::accounts::kingdom_left(&out) >= KINGDOM_PILES;
    free.then_some(None)
}

/// How well `b` answers `a`'s search, least first: a game in the widest pool, then the
/// closest in rating there. One who hasn't played in it is judged by their Wide rating.
fn distance(a: &Entry, b: &Entry) -> (usize, f64) {
    let pool = deal([a, b]).flatten();
    let rating = |e: &Entry| {
        let there = pool::standing(&e.standings, pool.unwrap_or_default());
        let s = match there.games {
            0 => pool::standing(&e.standings, Pool::Wide),
            _ => there,
        };
        s.rating.rating
    };
    let rank = a.pools.catalog.active().position(|p| Some(p.id) == pool);
    (
        rank.unwrap_or(a.pools.active.len()),
        (rating(a) - rating(b)).abs(),
    )
}

fn nearer(x: (usize, f64), y: (usize, f64)) -> std::cmp::Ordering {
    x.0.cmp(&y.0).then(x.1.total_cmp(&y.1))
}

/// What no player of `group` is dealt at random.
fn excluded<'a>(group: impl IntoIterator<Item = &'a Entry>) -> BTreeSet<String> {
    let lists = group.into_iter().flat_map(|e| e.excluded.iter().cloned());
    with_bringers(lists.collect())
}

impl State {
    /// A claimed game finishes on its original rules. Unrestricted searches
    /// follow the catalog, and only searches for the edited board need restarting.
    pub(super) fn update_searches(&mut self, id: Pool, next: &Arc<pool::Pools>) {
        self.queue.retain_mut(|entry| {
            if self.launching.contains(&entry.user) {
                return true;
            }
            if entry.request.pool == Some(id) {
                return false;
            }
            Arc::make_mut(entry).pools = next.clone();
            true
        });
    }

    pub(super) fn queue_status(&self, user: &str) -> Option<QueueStatus> {
        if let Some(e) = self.queue.iter().find(|e| e.user == user) {
            return Some(QueueStatus {
                state: QueueState::Searching,
                since: e.since,
                request: e.request.clone(),
                game_id: None,
            });
        }
        self.matched.get(user).map(|m| QueueStatus {
            state: QueueState::Matched,
            since: m.since,
            request: m.request.clone(),
            game_id: Some(m.game.clone()),
        })
    }

    /// Forgets the found games shown long enough. Whether any were.
    pub(super) fn forget_matches(&mut self) -> bool {
        let before = self.matched.len();
        self.matched.retain(|_, m| m.at.elapsed() < SHOWN);
        self.matched.len() != before
    }

    /// Claim the searches in place. Cancelling one while the game is being set up
    /// hides the result and a failed start never puts a cancelled entry back.
    fn claim_group(&mut self) -> Option<Vec<Arc<Entry>>> {
        let available = |i: usize| !self.launching.contains(&self.queue[i].user);
        for first in (0..self.queue.len()).filter(|&i| available(i)) {
            let mut sizes = self.queue[first].request.players.clone();
            sizes.sort_unstable();
            for size in sizes {
                let mut group = vec![first];
                let mut others: Vec<(usize, (usize, f64))> = (0..self.queue.len())
                    .filter(|&i| {
                        i != first && available(i) && self.queue[i].request.players.contains(&size)
                    })
                    .map(|i| (i, distance(&self.queue[first], &self.queue[i])))
                    .collect();
                others.sort_by(|a, b| nearer(a.1, b.1));
                for (other, _) in others {
                    if group.len() == usize::from(size) {
                        break;
                    }
                    let with = (group.iter().chain([&other])).map(|&i| self.queue[i].as_ref());
                    if group
                        .iter()
                        .all(|&g| fits(&self.queue[g], &self.queue[other]))
                        && deal(with).is_some()
                    {
                        group.push(other);
                    }
                }
                if group.len() == usize::from(size) {
                    let entries: Vec<_> = group.iter().map(|&i| self.queue[i].clone()).collect();
                    self.launching
                        .extend(entries.iter().map(|e| e.user.clone()));
                    return Some(entries);
                }
            }
        }
        None
    }

    fn claim_house_match(&mut self, entry: &Arc<Entry>) -> bool {
        self.queue.iter().any(|e| Arc::ptr_eq(e, entry))
            && self.launching.insert(entry.user.clone())
    }

    fn finish_match(&mut self, group: &[Arc<Entry>], game: Option<&str>) {
        for entry in group {
            self.launching.remove(&entry.user);
            if game.is_none() && !Arc::ptr_eq(&entry.pools, &self.pools) {
                self.queue.retain(|e| !Arc::ptr_eq(e, entry));
            }
            if let Some(game) = game
                && let Some(at) = self.queue.iter().position(|e| Arc::ptr_eq(e, entry))
            {
                self.queue.remove(at);
                self.matched.insert(
                    entry.user.clone(),
                    Matched {
                        game: game.into(),
                        request: entry.request.clone(),
                        since: entry.since,
                        at: Instant::now(),
                    },
                );
            }
        }
    }
}

impl Arena {
    /// Starts `ident`'s search, in place of any they had. They leave their table.
    pub fn search(&self, ident: &Ident, request: &MatchRequest) -> Result<QueueStatus> {
        limited(&self.limits.lobby, ident.user.clone(), "searches")?;
        let mut request = request.clone();
        request.players.sort_unstable();
        request.players.dedup();
        if request.players.is_empty() || request.players.iter().any(|n| !(2..=6).contains(n)) {
            return bad("`players` lists the player counts you accept, each 2 to 6");
        }
        let user = self.user(&ident.user)?;
        let pools = lock(&self.state).pools.clone();
        if let Some(id) = request.pool
            && !pools.catalog.active().any(|p| p.id == id)
        {
            return bad("choose an active leaderboard pool");
        }
        let covers = |out: &BTreeSet<String>, whose: &str| match request.pool {
            Some(p) if !pools.open_to(p, out) => conflict(format!(
                "{whose} leave out too many cards for the {} pool ({})",
                pools.catalog.name(p),
                pools.catalog.about(p)
            )),
            _ => Ok(()),
        };
        covers(&self.excluded(&user), "your Banned and Allowed cards lists")?;
        if request.options != Default::default() && request.agent.is_none() {
            return bad("choose an agent for the selected strategy");
        }
        if let Some(name) = &request.agent {
            if request.opponents != Opponents::Agents {
                return bad("`agent` names the server's agent for a search of agents");
            }
            let may = self.may_seat_agents(&user);
            if may {
                self.summon(name)?;
            }
            let state = lock(&self.state);
            let opponent = if let Some(agent) = state.house.agent_named(name) {
                if !may {
                    return Err(super::house::no_agents());
                }
                state.house.check_options(name, request.options)?;
                self.user(&agent.user)?
            } else if let Some(bot) = self.bot_named(&state, name, &user)? {
                if request.options != Default::default() {
                    return bad(format!("{} has no strategy or speed to choose", bot.name));
                }
                bot
            } else {
                return conflict(format!("the server has no agent called {name} now"));
            };
            let mut excluded = self.excluded(&user);
            excluded.extend(self.excluded_by(&opponent));
            let excluded = with_bringers(excluded);
            if super::accounts::kingdom_left(&excluded) < KINGDOM_PILES {
                return conflict(format!(
                    "your Banned and Allowed cards lists and the cards {} doesn't play leave \
                     fewer than {KINGDOM_PILES} Kingdom piles to deal",
                    opponent.name
                ));
            }
            covers(
                &excluded,
                &format!(
                    "your Banned and Allowed cards lists and the cards {} doesn't play",
                    opponent.name
                ),
            )?;
            request.agent = Some(opponent.name);
        }
        let mut state = lock(&self.state);
        if !Arc::ptr_eq(&state.pools, &pools) {
            return conflict("the card pools changed. Search again");
        }
        if state.launching.contains(&user.id) || self.hub.in_timed_game(&user.id) {
            return conflict("finish or resign the game you are in first");
        }
        state.may_leave(&user.id)?;
        state.leave_all(&self.db, &user.id);
        state.touch(&user.id);
        let entry = Entry {
            pools,
            owner: super::bots::owner(&user).to_string(),
            agent: ident.agent || user.kind() == UserKind::Bot,
            connected: false,
            guest: user.kind() == UserKind::Guest,
            excluded: self.excluded(&user),
            user: user.id.clone(),
            standings: user.standings,
            request,
            since: now_ms(),
        };
        state.queue.push(Arc::new(entry));
        drop(state);
        self.run_matching();
        self.bump();
        let status = lock(&self.state).queue_status(&ident.user);
        status.ok_or_else(|| super::Error::Conflict("the search ended".into()))
    }

    /// Ends `ident`'s search, or stops showing the game it found.
    pub fn cancel_search(&self, ident: &Ident) {
        let mut state = lock(&self.state);
        state.queue.retain(|e| e.user != ident.user);
        state.matched.remove(&ident.user);
        drop(state);
        self.bump();
    }

    pub fn queue_status(&self, ident: &Ident) -> Option<QueueStatus> {
        let mut state = lock(&self.state);
        state.touch(&ident.user);
        state.queue_status(&ident.user)
    }

    /// Starts a game for every group in the queue that can play together, then one
    /// against a server's agent or a connected bot for each search of agents left that may
    /// have one.
    pub(super) fn run_matching(&self) {
        loop {
            let Some(mut group) = lock(&self.state).claim_group() else {
                break;
            };
            group.shuffle(&mut rand::rng());
            let started = self.start_match(&group, None);
            lock(&self.state).finish_match(&group, started.as_deref().ok());
            if let Err(e) = started {
                eprintln!("dominion: starting a matched game: {e}");
                return;
            }
            self.bump();
        }
        self.match_house();
    }

    /// What a deal leaves out for `opponent`, one of the server's agents or a connected bot.
    /// The server's Banned list isn't its agents'.
    fn excluded_by(&self, opponent: &User) -> BTreeSet<String> {
        match opponent.login {
            Login::House => self.unplayable(opponent),
            _ => self.excluded(opponent),
        }
    }

    /// Who may answer the search `entry` of agents, the one it asks for or else every one,
    /// closest in rating first. A connected bot's owner plays it only by asking for it.
    fn answers(&self, state: &State, entry: &Entry) -> Vec<Entry> {
        let opponent = |user: User, connected: bool| Entry {
            pools: entry.pools.clone(),
            owner: super::bots::owner(&user).to_string(),
            agent: true,
            connected,
            guest: false,
            request: entry.request.clone(),
            since: now_ms(),
            excluded: self.excluded_by(&user),
            user: user.id,
            standings: user.standings,
        };
        let named = entry.request.agent.as_deref();
        let house = (state.house.agents().iter())
            .filter(|a| match named {
                Some(n) => n == a.name,
                None => a.superseded_by.is_none(),
            })
            .filter_map(|a| self.db.user(&a.user).ok().flatten())
            .map(|user| opponent(user, false));
        let bots = match (self.user(&entry.user), named) {
            (Err(_), _) => vec![],
            (Ok(asker), None) => self.bots_for(state, &asker),
            (Ok(asker), Some(name)) => {
                let bot = self.bot_named(state, name, &asker).ok().flatten();
                bot.into_iter().collect()
            }
        };
        let bots = bots.into_iter().map(|user| opponent(user, true));
        let mut found: Vec<Entry> = (house.chain(bots))
            .filter(|e| deal([entry, e]).is_some())
            .collect();
        found.sort_by_cached_key(|e| {
            let (pool, far) = distance(entry, e);
            (pool, (far * 1000.0) as u64)
        });
        found
    }

    /// Pairs the searches of agents, each with the agent it asks for, else the one closest
    /// in rating that can play it now: one of the server's agents, for an account that may
    /// seat them (a person, or an agent over MCP or a bot's key) within its day's agent
    /// seats and games at once, or a connected bot with room for a game. Searches that may
    /// not have one go on waiting for other agents.
    fn match_house(&self) {
        // The current model may still be on demand even when older accounts exist.
        let fallback = {
            let state = lock(&self.state);
            let waiting = state.queue.iter().any(|e| {
                !e.guest
                    && e.request.opponents == Opponents::Agents
                    && e.request.players.contains(&2)
                    && e.request.agent.is_none()
            });
            (waiting
                && !state
                    .house
                    .agents()
                    .iter()
                    .any(|a| a.superseded_by.is_none()))
            .then(|| state.house.default_agent(&self.settings))
            .flatten()
        };
        if let Some(name) = fallback
            && let Err(e) = self.summon(&name)
        {
            eprintln!("dominion: the agent {name}: {e}");
        }
        let mut tried: Vec<String> = vec![];
        loop {
            let found = {
                let state = lock(&self.state);
                let waiting = state.queue.iter().find(|e| {
                    !state.launching.contains(&e.user)
                        && !tried.contains(&e.user)
                        && e.request.opponents == Opponents::Agents
                        && e.request.players.contains(&2)
                });
                waiting.map(|e| (e.clone(), self.answers(&state, e)))
            };
            let Some((entry, answers)) = found else {
                return;
            };
            tried.push(entry.user.clone());
            let kept = answers.into_iter().find_map(|agent| {
                let seat = match agent.connected {
                    true => {
                        let seat = [(agent.user.clone(), entry.user.clone())];
                        Kept::Bot(self.book_bots(&seat, 2).ok()?)
                    }
                    false => Kept::House(self.reserve(&entry.user, 1).ok()?),
                };
                Some((agent, seat))
            });
            let Some((agent, seat)) = kept else {
                continue;
            };
            if !lock(&self.state).claim_house_match(&entry) {
                continue;
            }
            let user = agent.user.clone();
            let mut group = [entry.clone(), Arc::new(agent)];
            group.shuffle(&mut rand::rng());
            let house = matches!(seat, Kept::House(_)).then_some((&*entry.user, &*user));
            let started = self.start_match(&group, house);
            lock(&self.state).finish_match(std::slice::from_ref(&entry), started.as_deref().ok());
            match (started, seat) {
                (Ok(_), Kept::House(reservation)) => reservation.keep(),
                (Ok(_), Kept::Bot(_)) => {}
                (Err(e), _) => {
                    let name = self.db.user_ref(&user).map(|u| u.name).unwrap_or_default();
                    eprintln!("dominion: starting a game against {name}: {e}");
                }
            }
        }
    }

    fn start_match(&self, group: &[Arc<Entry>], house: Option<(&str, &str)>) -> Result<String> {
        let out = excluded(group.iter().map(Arc::as_ref));
        let pool = deal(group.iter().map(Arc::as_ref)).flatten();
        let sets = pool
            .and_then(|id| group[0].pools.catalog.get(id))
            .map(|p| p.sets.clone())
            .unwrap_or_default();
        let request = DealRequest {
            players: group.len() as u8,
            sets,
            banned: out.iter().cloned().collect(),
            ..DealRequest::default()
        };
        let (mut config, _) = hub::deal_config(&request)?;
        leave_out(&mut config, &out);
        self.hold_to_players(house.map(|(_, agent)| agent), &mut config)?;
        let names: Vec<String> = (group.iter())
            .map(|e| self.user(&e.user).map(|u| u.name))
            .collect::<Result<_>>()?;
        let meta = Meta {
            source: Source::Automatch,
            host: house.map(|(host, _)| host.into()),
            launch_options: house
                .map(|(_, agent)| {
                    group
                        .iter()
                        .map(|e| {
                            if e.user == agent {
                                e.request.options
                            } else {
                                Default::default()
                            }
                        })
                        .collect()
                })
                .unwrap_or_default(),
            agents: house
                .map(|(_, agent)| group.iter().map(|e| e.user == agent).collect())
                .unwrap_or_default(),
            owners: group.iter().map(|e| Some(e.user.clone())).collect(),
            remote_agents: match group.iter().any(|e| e.connected) {
                true => group.iter().map(|e| e.connected).collect(),
                false => vec![],
            },
            rated: pool.is_some()
                && group.iter().all(|e| e.request.rated && !e.guest)
                && (1..group.len()).all(|i| group[..i].iter().all(|e| e.owner != group[i].owner)),
            pool,
            watchable: true,
            timed: true,
            undo: dominion_protocol::lobby::UndoRule::Ask,
            ..Meta::default()
        };
        Ok(self.hub.host(config, names, meta)?.game_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::{Error, Settings, tests::player};

    #[test]
    fn a_claimed_search_cannot_be_matched_twice_or_revived_after_cancel() {
        let settings = Settings {
            max_games: 0,
            ..Settings::default()
        };
        let arena = Arena::open(Default::default(), settings).unwrap();
        let ada = player(&arena, "Ada");
        let bo = player(&arena, "Bo");
        for result in [None, Some("g1")] {
            arena.search(&ada, &MatchRequest::default()).unwrap();
            arena.search(&bo, &MatchRequest::default()).unwrap();
            let group = lock(&arena.state).claim_group().unwrap();
            assert!(lock(&arena.state).claim_group().is_none());
            assert!(matches!(
                arena.search(&ada, &MatchRequest::default()),
                Err(Error::Conflict(_))
            ));
            arena.cancel_search(&ada);
            lock(&arena.state).finish_match(&group, result);
            assert!(arena.queue_status(&ada).is_none());
            let other = arena.queue_status(&bo).unwrap();
            assert_eq!(other.game_id.as_deref(), result);
            arena.cancel_search(&bo);
        }
    }

    #[test]
    fn an_agent_selected_for_a_replaced_search_cannot_take_the_new_one() {
        let arena = Arena::open(Default::default(), Settings::default()).unwrap();
        let ada = player(&arena, "Ada");
        let mut request = MatchRequest {
            opponents: Opponents::Agents,
            ..MatchRequest::default()
        };
        arena.search(&ada, &request).unwrap();
        let picked = lock(&arena.state).queue[0].clone();
        request.opponents = Opponents::Humans;
        arena.search(&ada, &request).unwrap();
        assert!(!lock(&arena.state).claim_house_match(&picked));
        assert_eq!(arena.queue_status(&ada).unwrap().request, request);
    }
}
