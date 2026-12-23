//! Players' own bots, which run wherever their owners run them. A bot connects with its
//! API key (`GET /api/bot/events`); while it is connected others may seat it at a table
//! or be matched with it, and it is told the seats it holds in running games, which it
//! plays over the game routes like any token seat.

use super::{Arena, Attendance, Error, Login, Result, State, User, bad, conflict, limited};
use crate::hub::lock;
use dominion_engine::GameConfig;
use dominion_protocol::lobby::{BotClosed, BotOffer, MyGame, ReadyBot};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::oneshot;

const MAX_GAMES: u32 = 50;
const MAX_ABOUT: usize = 120;

#[derive(Default)]
pub(super) struct Bots {
    next: u64,
    /// By account id.
    connected: HashMap<String, Connected>,
    /// Seats booked for each bot in games being set up.
    booked: HashMap<String, u32>,
}

struct Connected {
    id: u64,
    offer: BotOffer,
    close: oneshot::Sender<BotClosed>,
}

impl Bots {
    pub(super) fn here(&self, bot: &str) -> bool {
        self.connected.contains_key(bot)
    }

    /// Ends `bot`'s connection, if it has one.
    pub(super) fn close(&mut self, bot: &str, why: BotClosed) {
        if let Some(c) = self.connected.remove(bot) {
            let _ = c.close.send(why);
        }
    }
}

/// A bot's connection: others may seat it until this is dropped, or closed.
pub struct BotConnection {
    arena: Weak<Arena>,
    bot: String,
    id: u64,
    _attendance: Attendance,
}

impl BotConnection {
    /// The seats the bot holds in running games.
    pub fn games(&self) -> Vec<MyGame> {
        (self.arena.upgrade()).map_or_else(Vec::new, |arena| arena.running_seats(&self.bot))
    }
}

impl Drop for BotConnection {
    fn drop(&mut self) {
        if let Some(arena) = self.arena.upgrade() {
            let mut state = lock(&arena.state);
            let connected = &mut state.bots.connected;
            if connected.get(&self.bot).is_some_and(|c| c.id == self.id) {
                connected.remove(&self.bot);
            }
        }
    }
}

/// Seats kept for bots in a game being set up, until dropped: once the game is hosted it
/// counts itself.
pub(super) struct Booking<'a> {
    arena: &'a Arena,
    bots: Vec<String>,
}

impl Drop for Booking<'_> {
    fn drop(&mut self) {
        if self.bots.is_empty() {
            return;
        }
        let mut state = lock(&self.arena.state);
        for bot in &self.bots {
            if let Some(n) = state.bots.booked.get_mut(bot) {
                *n -= 1;
                if *n == 0 {
                    state.bots.booked.remove(bot);
                }
            }
        }
        drop(state);
        self.arena.bump();
    }
}

/// Whose player `user` is: a bot's owner, or the account itself.
pub(super) fn owner(user: &User) -> &str {
    user.owner().unwrap_or(&user.id)
}

impl Arena {
    /// Offers the bot whose API key `key` is as an opponent, in place of any connection
    /// it had. The receiver hears why, if the server ends the connection.
    pub fn connect_bot(
        self: &Arc<Self>,
        key: &str,
        offer: &BotOffer,
    ) -> Result<(BotConnection, oneshot::Receiver<BotClosed>)> {
        if !(1..=MAX_GAMES).contains(&offer.games) {
            return bad(format!("`games` is 1 to {MAX_GAMES}"));
        }
        if !(2..=6).contains(&offer.players) {
            return bad("`players` is 2 to 6");
        }
        let about = offer.about.trim();
        if about.chars().count() > MAX_ABOUT || about.chars().any(char::is_control) {
            return bad(format!(
                "`about` is one line of at most {MAX_ABOUT} characters"
            ));
        }
        let offer = BotOffer {
            about: about.to_string(),
            ..offer.clone()
        };
        let (close, closed) = oneshot::channel();
        // Identified under the lock a replaced key closes connections with.
        let mut state = lock(&self.state);
        let ident = (self.identify(key))
            .ok_or_else(|| Error::Unauthorized("that is no bot's API key".into()))?;
        if !matches!(self.user(&ident.user)?.login, Login::Bot { .. }) {
            return Err(Error::Forbidden(
                "a bot connects with its API key: make one in the Account tab".into(),
            ));
        }
        limited(&self.limits.lobby, ident.user.clone(), "connections")?;
        state.bots.close(&ident.user, BotClosed::Replaced);
        state.bots.next += 1;
        let id = state.bots.next;
        let connected = Connected { id, offer, close };
        state.bots.connected.insert(ident.user.clone(), connected);
        drop(state);
        let connection = BotConnection {
            arena: Arc::downgrade(self),
            id,
            _attendance: self.attend(&ident),
            bot: ident.user,
        };
        Ok((connection, closed))
    }

    fn running_seats(&self, bot: &str) -> Vec<MyGame> {
        let mut seats = self.hub.seats_of(bot, Duration::ZERO);
        seats.retain(|s| s.running);
        seats.sort_by(|a, b| (&a.game_id, a.seat).cmp(&(&b.game_id, b.seat)));
        seats
    }

    fn offers_to(&self, state: &State, bot: &User, asker: Option<&User>) -> bool {
        (state.bots.connected.get(&bot.id))
            .is_some_and(|c| !c.offer.private || asker.is_some_and(|a| owner(a) == owner(bot)))
    }

    /// The connected bot called `name` that `asker` may play; none when `name` is no bot's.
    pub(super) fn bot_named(
        &self,
        state: &State,
        name: &str,
        asker: &User,
    ) -> Result<Option<User>> {
        let found = self.db.user_by_name(name.trim())?;
        let Some(bot) = found.filter(|u| matches!(u.login, Login::Bot { .. })) else {
            return Ok(None);
        };
        match self.offers_to(state, &bot, Some(asker)) {
            true => Ok(Some(bot)),
            false => conflict(format!("{} isn't connected now", bot.name)),
        }
    }

    /// The connected bots `asker` may be matched with unasked: any but their own.
    pub(super) fn bots_for(&self, state: &State, asker: &User) -> Vec<User> {
        (state.bots.connected.keys())
            .filter_map(|id| self.db.user(id).ok().flatten())
            .filter(|bot| owner(bot) != owner(asker) && self.offers_to(state, bot, Some(asker)))
            .collect()
    }

    /// Keeps a seat for each of `bots`, seated by the account beside it, in a game of
    /// `players`, if each is connected and has room for another.
    pub(super) fn book_bots(
        &self,
        bots: &[(String, String)],
        players: usize,
    ) -> Result<Booking<'_>> {
        let mut state = lock(&self.state);
        for (bot, by) in bots {
            let (bot, by) = (self.user(bot)?, self.user(by)?);
            let offer = (state.bots.connected.get(&bot.id))
                .filter(|_| self.offers_to(&state, &bot, Some(&by)))
                .map(|c| &c.offer);
            let Some(offer) = offer else {
                return conflict(format!("{} isn't connected now", bot.name));
            };
            if players > usize::from(offer.players) {
                return conflict(format!(
                    "{} plays games of at most {} players",
                    bot.name, offer.players
                ));
            }
            let booked = state.bots.booked.get(&bot.id).copied().unwrap_or(0);
            if self.running_seats(&bot.id).len() as u32 + booked >= offer.games {
                return conflict(format!(
                    "{} is playing as many games as it takes at once",
                    bot.name
                ));
            }
        }
        let bots: Vec<String> = bots.iter().map(|(bot, _)| bot.clone()).collect();
        for bot in &bots {
            *state.bots.booked.entry(bot.clone()).or_default() += 1;
        }
        Ok(Booking { arena: self, bots })
    }

    /// Refuses a game with cards `bot`'s Allowed list leaves out: it can't play them.
    pub(super) fn check_bot_cards(&self, bot: &str, config: &GameConfig) -> Result<()> {
        let bot = self.user(bot)?;
        let unlisted: BTreeSet<String> = super::accounts::unlisted(&bot);
        let outside: Vec<&str> = (config.kingdom.iter().chain(&config.landscapes))
            .map(|c| c.name())
            .filter(|c| unlisted.contains(*c))
            .collect();
        match outside.is_empty() {
            true => Ok(()),
            false => conflict(format!("{} doesn't play {}", bot.name, outside.join(", "))),
        }
    }

    /// The connected bots `you` may play, by name.
    pub(super) fn ready_bots(&self, state: &State, you: Option<&User>) -> Vec<ReadyBot> {
        let mut bots: Vec<ReadyBot> = (state.bots.connected.iter())
            .filter_map(|(id, c)| {
                let user = self.db.user(id).ok().flatten()?;
                self.offers_to(state, &user, you).then(|| ReadyBot {
                    user: self.user_ref(&user),
                    offer: c.offer.clone(),
                    playing: self.running_seats(id).len() as u32,
                })
            })
            .collect();
        bots.sort_by(|a, b| a.user.name.cmp(&b.user.name));
        bots
    }
}
