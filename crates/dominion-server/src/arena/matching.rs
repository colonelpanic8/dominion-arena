//! Automatch: players search for a game, and the server pairs those whose searches fit
//! each other, closest in rating first, into a game with a random kingdom.

use super::{Arena, Ident, Result, State, bad, conflict, limited};
use crate::hub::{self, Meta, lock, now_ms};
use dominion_engine::KINGDOM_PILES;
use dominion_protocol::api::DealRequest;
use dominion_protocol::lobby::{
    MatchRequest, Opponents, QueueState, QueueStatus, Source, UserKind,
};
use rand::seq::SliceRandom;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

pub(super) struct Entry {
    pub user: String,
    /// The bot's owner, or the account itself: no game pairs two of one owner's.
    owner: String,
    pub agent: bool,
    guest: bool,
    rating: f64,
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

/// What no player of `group` is dealt at random.
fn excluded<'a>(group: impl IntoIterator<Item = &'a Entry>) -> BTreeSet<String> {
    group
        .into_iter()
        .flat_map(|e| e.excluded.iter().cloned())
        .collect()
}

impl State {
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

    /// Takes a group that can play together out of the queue, the longest waiting first.
    fn take_group(&mut self) -> Option<Vec<Entry>> {
        for first in 0..self.queue.len() {
            let mut sizes = self.queue[first].request.players.clone();
            sizes.sort_unstable();
            for size in sizes {
                let mut group = vec![first];
                let mut others: Vec<usize> = (0..self.queue.len())
                    .filter(|&i| i != first && self.queue[i].request.players.contains(&size))
                    .collect();
                let rating = self.queue[first].rating;
                others.sort_by(|&a, &b| {
                    let far = |i: usize| (self.queue[i].rating - rating).abs();
                    far(a).total_cmp(&far(b))
                });
                for other in others {
                    if group.len() == usize::from(size) {
                        break;
                    }
                    let with = group.iter().chain([&other]).map(|&i| &self.queue[i]);
                    if group
                        .iter()
                        .all(|&g| fits(&self.queue[g], &self.queue[other]))
                        && super::accounts::kingdom_left(&excluded(with)) >= KINGDOM_PILES
                    {
                        group.push(other);
                    }
                }
                if group.len() == usize::from(size) {
                    group.sort_unstable();
                    return Some(group.iter().rev().map(|&i| self.queue.remove(i)).collect());
                }
            }
        }
        None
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
        if self.hub.in_timed_game(&ident.user) {
            return conflict("finish or resign the game you are in first");
        }
        let user = self.user(&ident.user)?;
        if request.options != Default::default() && request.agent.is_none() {
            return bad("choose an agent for the selected strategy");
        }
        if let Some(name) = &request.agent {
            if request.opponents != Opponents::Agents {
                return bad("`agent` names the server's agent for a search of agents");
            }
            if self.may_seat_agents(&user) {
                self.summon(name)?;
            }
            let state = lock(&self.state);
            let Some(agent) = state.house.agent_named(name) else {
                return conflict(format!("the server has no agent called {name} now"));
            };
            state.house.check_options(name, request.options)?;
            request.agent = Some(agent.name.clone());
        }
        let mut state = lock(&self.state);
        state.leave_all(&self.db, &user.id);
        state.touch(&user.id);
        let entry = Entry {
            owner: user.owner().unwrap_or(&user.id).to_string(),
            agent: ident.agent || user.kind() == UserKind::Bot,
            guest: user.kind() == UserKind::Guest,
            rating: user.rating.rating,
            excluded: self.excluded(&user),
            user: user.id.clone(),
            request,
            since: now_ms(),
        };
        state.queue.push(entry);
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
    /// against the server's agents for each search of agents left that may have one.
    pub(super) fn run_matching(&self) {
        loop {
            let Some(mut group) = lock(&self.state).take_group() else {
                break;
            };
            group.shuffle(&mut rand::rng());
            match self.start_match(&group, None) {
                Ok(game) => {
                    let mut state = lock(&self.state);
                    for e in group {
                        let matched = Matched {
                            game: game.clone(),
                            request: e.request,
                            since: e.since,
                            at: Instant::now(),
                        };
                        state.matched.insert(e.user, matched);
                    }
                    drop(state);
                    self.bump();
                }
                Err(e) => {
                    eprintln!("dominion: starting a matched game: {e}");
                    lock(&self.state).queue.extend(group);
                    return;
                }
            }
        }
        self.match_house();
    }

    /// Pairs the searches of agents that the server's agents may answer, each with the
    /// agent it asks for, else the one closest in rating: two players, by an account that
    /// may seat them (a person, or an agent over MCP or a bot's key) within its day's agent
    /// seats and games at once, while the runner has room. Searches that may not have one
    /// go on waiting for other agents.
    fn match_house(&self) {
        // With no agent's account made yet, a search for any of them gets the default one.
        let fallback = {
            let state = lock(&self.state);
            let waiting = state.queue.iter().any(|e| {
                !e.guest
                    && e.request.opponents == Opponents::Agents
                    && e.request.players.contains(&2)
                    && e.request.agent.is_none()
            });
            (waiting && state.house.agents().is_empty())
                .then(|| state.house.default_agent())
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
                let agents = state.house.agents().to_vec();
                state.queue.iter().find_map(|e| {
                    if tried.contains(&e.user)
                        || e.guest
                        || e.request.opponents != Opponents::Agents
                        || !e.request.players.contains(&2)
                    {
                        return None;
                    }
                    let rated = |a: &super::house::Agent| {
                        let user = self.db.user(&a.user).ok().flatten()?;
                        Some((a.clone(), user.rating.rating))
                    };
                    let candidates: Vec<(super::house::Agent, f64)> =
                        agents.iter().filter_map(rated).collect();
                    let pick = match &e.request.agent {
                        Some(name) => candidates.into_iter().find(|(a, _)| a.name == *name),
                        None => candidates.into_iter().min_by(|(_, x), (_, y)| {
                            (x - e.rating).abs().total_cmp(&(y - e.rating).abs())
                        }),
                    };
                    pick.map(|(agent, rating)| (e.user.clone(), agent, rating))
                })
            };
            let Some((user, agent, rating)) = found else {
                return;
            };
            tried.push(user.clone());
            let Ok(reservation) = self.reserve(&user, 1) else {
                continue;
            };
            let entry = {
                let mut state = lock(&self.state);
                let Some(at) = state.queue.iter().position(|e| e.user == user) else {
                    continue;
                };
                state.queue.remove(at)
            };
            let house = Entry {
                user: agent.user.clone(),
                owner: agent.user.clone(),
                agent: true,
                guest: false,
                rating,
                request: entry.request.clone(),
                since: now_ms(),
                excluded: BTreeSet::new(),
            };
            let mut group = vec![entry, house];
            group.shuffle(&mut rand::rng());
            match self.start_match(&group, Some((&user, &agent.user))) {
                Ok(game) => {
                    reservation.keep();
                    let mut state = lock(&self.state);
                    for e in group.into_iter().filter(|e| e.user == user) {
                        let matched = Matched {
                            game: game.clone(),
                            request: e.request,
                            since: e.since,
                            at: Instant::now(),
                        };
                        state.matched.insert(e.user, matched);
                    }
                    drop(state);
                    self.bump();
                }
                Err(e) => {
                    eprintln!("dominion: starting a game against {}: {e}", agent.name);
                    let mut state = lock(&self.state);
                    state
                        .queue
                        .extend(group.into_iter().filter(|e| e.user == user));
                }
            }
        }
    }

    fn start_match(&self, group: &[Entry], house: Option<(&str, &str)>) -> Result<String> {
        let request = DealRequest {
            players: group.len() as u8,
            banned: excluded(group).into_iter().collect(),
            ..DealRequest::default()
        };
        let (config, _) = hub::deal_config(&request)?;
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
            rated: group.iter().all(|e| e.request.rated && !e.guest),
            watchable: true,
            timed: true,
            undo: dominion_protocol::lobby::UndoRule::Ask,
            ..Meta::default()
        };
        Ok(self.hub.host(config, names, meta)?.game_id)
    }
}
