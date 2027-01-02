//! Coached series: two contestants, each one of the server's agents and usually a coach,
//! who choose the kingdoms they meet on.
//!
//! A round is two games at once, one on each side's kingdom, with whoever chose it going
//! second. [`Arena::drive_series`], called every second, moves each series on: its coaches
//! pick, answer each other's kingdom, both games are played, and the round is counted.
//! Each step is saved before what follows from it is done, and can be done again.
//!
//! The coaches work through [`Arena::coach_tool`], one stage at a time, with a token of
//! their own for each. No tool gives one side anything of the other's but its kingdoms.

mod board;
mod coach;
mod round_robin;
mod scout;
mod state;
mod store;
mod study;
pub(crate) mod tools;

pub use coach::CoachReply;
pub(super) use store::SCHEMA;

use super::agent_cards::with_bringers;
use super::db::{id_of, row_of};
use super::{Arena, Error, Ident, Result, bad, conflict};
use crate::house::CoachJob;
use crate::hub::{ClockState, Meta, NewGame, lock, now_ms, token};
use crate::runner::Program;
use dominion_engine::Card;
use dominion_protocol::lobby::{LaunchOptions, RatingInfo, Source, UndoRule};
use dominion_protocol::series::{
    COACHES_PREFIX, Coaching, Contestant, NewContestant, NewSeries, Response, SeriesBoard,
    SeriesGame, SeriesLeaderboard, SeriesList, SeriesResult, SeriesRound, SeriesSettings,
    SeriesStage, SeriesSummary, SeriesView,
};
use dominion_protocol::transcript::{TranscriptInput, TranscriptPage};
use rand::Rng;
use state::{Account, Board, Contender, Outcome, Series, Side, other};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use store::{Kept, SeriesFilter, Standing};

/// Which version of the coaches' instructions series are played with.
const COACH_RULES: u32 = 3;
/// How often a kingdom is played before a game its player never finished counts.
const TRIES: usize = 3;
/// How many coaches' tokens are remembered for their transcripts.
const SENT: usize = 256;
/// How many series the list has.
const LISTED: usize = 50;

const DEBRIEF: &str = "This game was part of a series, and your coach, if you have one, reads \
your answer before the next round. In a few short paragraphs: what was your plan, and did the \
game follow it? Was the brief you were given right, and where was it wrong or missing \
something? What did your opponent do that mattered? What should be done differently on this \
kingdom or one like it?";

#[derive(Default)]
pub(super) struct Live {
    running: BTreeMap<String, Entry>,
    events: BTreeMap<String, round_robin::Event>,
    /// The latest coaches sent for, newest last: what one says may arrive after its stage.
    sent: VecDeque<CoachJob>,
    /// Coaches working between their picks, or waiting to be woken.
    studies: Vec<study::Study>,
}

struct Entry {
    series: Series,
    /// Why it isn't moving on, if something holds it up.
    waiting: Option<String>,
    /// When it was last driven.
    driven: u64,
    /// It changed since it was last saved.
    unsaved: bool,
}

impl Entry {
    fn new(series: Series, driven: u64) -> Entry {
        Entry {
            series,
            waiting: None,
            driven,
            unsaved: false,
        }
    }
}

fn seeds() -> [u64; 2] {
    let mut rng = rand::rng();
    [rng.random(), rng.random()]
}

fn tokens() -> [String; 2] {
    [token(), token()]
}

fn points(half: u32) -> f64 {
    f64::from(half) / 2.0
}

/// What a series' coaches' transcript is kept under, among the games'.
fn coaches_of(id: &str) -> String {
    format!("{COACHES_PREFIX}{id}")
}

fn unknown(id: &str) -> Error {
    Error::NotFound(format!("no series is called {id}"))
}

impl Arena {
    /// The series that were under way when the server stopped go on from there.
    pub(super) fn restore_series(&self) -> Result<()> {
        let now = now_ms();
        let mut live = lock(&self.series);
        for Kept { mut series, .. } in self.db.all_series(SeriesFilter::Running, usize::MAX >> 1)? {
            // Its coaches start over, with the time they had left when it was last saved.
            let away = now.saturating_sub(series.saved);
            for turn in &mut series.turns {
                turn.ends_at += away;
            }
            live.running
                .insert(series.id.clone(), Entry::new(series, now));
        }
        self.restore_round_robins(&mut live)?;
        for (id, tag) in self.hub.series_games() {
            if !live.running.contains_key(&tag.id) {
                self.end_series_game(&id);
            }
        }
        self.publish_coaching(&mut live, now);
        Ok(())
    }

    fn end_series_game(&self, id: &str) {
        if let Err(e) = self.hub.cancel_series_game(id) {
            eprintln!("dominion: ending {id}, a cancelled series' game: {e}");
        }
    }

    /// Starts a series between two of the server's agents and their coaches.
    pub fn create_series(&self, who: &Ident, new: &NewSeries) -> Result<SeriesView> {
        if new.contestants.len() != 2 {
            return bad("a series has two contestants");
        }
        let mut sides =
            self.contenders(who, &new.contestants, &new.settings, new.settings.min_games)?;
        let now = now_ms();
        let series = self.db.transaction(|tx| {
            store::register(tx, &mut sides)?;
            let sides = sides.try_into().expect("two sides");
            store::start(tx, &who.user, sides, new.settings.clone(), None, now)
        })?;
        let id = series.id.clone();
        lock(&self.series)
            .running
            .insert(id.clone(), Entry::new(series, now));
        self.drive_series(now);
        self.series_changes.send_modify(|v| *v += 1);
        self.series(Some(who), &id)
    }

    /// Resolves names to accounts before checking for duplicate player and coach pairs.
    fn contenders(
        &self,
        who: &Ident,
        contestants: &[NewContestant],
        settings: &SeriesSettings,
        games: u32,
    ) -> Result<Vec<Contender>> {
        let host = self.user(&who.user)?;
        if !self.may_seat_agents(&host) {
            return Err(super::house::no_agents());
        }
        settings.check().map_err(Error::BadRequest)?;
        let sample = board::deal(settings, &[], 0).map_err(Error::BadRequest)?;
        if sample.kingdom.len() < dominion_engine::KINGDOM_PILES {
            return bad("these sets have fewer than 10 Kingdom piles");
        }
        let mut keys = HashSet::new();
        let mut players = HashSet::new();
        let mut repeated = HashSet::new();
        let mut sides = vec![];
        for c in contestants {
            if c.uncoached && c.coach.is_some() {
                return bad("an uncoached contestant has no coach");
            }
            let options = c.player.options();
            let player = self.series_agent(c.player.name(), Some(options))?;
            let coach = match (&c.coach, c.uncoached) {
                (_, true) => None,
                (Some(name), _) => Some(self.series_agent(name, None)?),
                (None, _) => Some(self.series_agent(&player.name, None)?),
            };
            let key = (
                row_of(&player.user),
                coach.as_ref().map_or(0, |c| row_of(&c.user)),
            );
            if !keys.insert(key) {
                return bad("two contestants are the same: give one another player or coach");
            }
            if !players.insert(key.0) {
                repeated.insert(key.0);
            }
            sides.push(Contender {
                contestant: 0,
                seat_name: player.name.clone(),
                player,
                options,
                coach,
                notebook: String::new(),
                plan: None,
            });
        }
        for (i, side) in sides.iter_mut().enumerate() {
            if repeated.contains(&row_of(&side.player.user)) {
                let suffix = format!(" ({})", i + 1);
                let name: String = side
                    .player
                    .name
                    .chars()
                    .take(crate::hub::MAX_NAME_CHARS - suffix.len())
                    .collect();
                side.seat_name = format!("{}{suffix}", name.trim_end());
            }
        }
        let excluded = self.series_excluded(&sides);
        let sample = board::deal(settings, &excluded, 0).map_err(Error::BadRequest)?;
        if sample.kingdom.len() < dominion_engine::KINGDOM_PILES {
            return conflict("the players play fewer than 10 of these sets' Kingdom piles");
        }
        self.check_series_allowance(&who.user, games)?;
        Ok(sides)
    }

    /// The cards one of `sides`' players doesn't play.
    fn series_excluded(&self, sides: &[Contender]) -> Vec<Card> {
        let cards: BTreeSet<String> = (sides.iter())
            .filter_map(|s| self.user(&s.player.user).ok())
            .flat_map(|user| self.agent_excluded_cards(&user))
            .map(|card| card.name().to_string())
            .collect();
        (with_bringers(cards).iter())
            .filter_map(|name| Card::from_name(name))
            .collect()
    }

    /// The server's agent `name`, to play with `options` or, without any, to coach.
    fn series_agent(&self, name: &str, options: Option<LaunchOptions>) -> Result<Account> {
        self.summon(name)?;
        let state = lock(&self.state);
        let agent = state.house.agent_named(name).cloned().ok_or_else(|| {
            Error::BadRequest(format!("the server's agent {name:?} is unavailable"))
        })?;
        match options {
            Some(options) => state.house.check_options(name, options)?,
            None => {
                let program = (state.house.offer_named(name))
                    .and_then(|o| Some(o.model.as_ref()?.program.as_str()));
                let cant = [Program::T3Code.label(), Program::External.label()];
                if program.is_some_and(|p| cant.contains(&p)) {
                    return bad(format!("{} can't coach, only play", agent.name));
                }
            }
        }
        Ok(Account {
            user: agent.user,
            name: agent.name,
        })
    }

    /// Whether `host` may seat the agents for at least this many games.
    fn check_series_allowance(&self, host: &str, games: u32) -> Result<()> {
        let user = self.user(host)?;
        if let Some((_, limit)) = self.agent_limit(&user)?
            && limit < 2
        {
            return Err(Error::Forbidden(
                "a series plays two games with the server's agents at once, and this account \
                 may have one"
                    .into(),
            ));
        }
        let per_day = self.settings.agent_seats_per_day;
        let mut state = lock(&self.state);
        if !state.house.connected() {
            return conflict("the server's agents aren't available now");
        }
        let left = per_day.saturating_sub(state.house.used_today(host));
        if per_day != 0 && left < 2 * games {
            return Err(Error::TooMany(
                format!(
                    "{games} games require {} agent seats, and you have {left} left for today",
                    2 * games
                ),
                std::time::Duration::from_secs(3600),
            ));
        }
        Ok(())
    }

    /// Moves every series on as far as it goes at `now`.
    pub fn drive_series(&self, now: u64) {
        let mut live = lock(&self.series);
        if live.running.is_empty() && live.events.is_empty() {
            return;
        }
        let offered: HashSet<String> = {
            let state = lock(&self.state);
            let agents = state.house.agents().iter();
            agents.map(|a| a.user.clone()).collect()
        };
        let mut changed = false;
        for entry in live.running.values_mut() {
            let waited = entry.waiting.take();
            match self.drive_one(entry, now, &offered) {
                Ok(moved) => changed |= moved,
                Err(e) => entry.waiting = Some(e.to_string()),
            }
            changed |= waited != entry.waiting;
            entry.driven = now;
        }
        changed |= self.drive_round_robins(&mut live, now);
        live.running
            .retain(|_, e| e.unsaved || e.series.stage.running());
        let told = self.publish_coaching(&mut live, now);
        drop(live);
        if told {
            self.dispatch();
        }
        if changed || told {
            self.series_changes.send_modify(|v| *v += 1);
        }
    }

    /// Lists the coaches' work for the runner. Whether it changed.
    fn publish_coaching(&self, live: &mut Live, now: u64) -> bool {
        live.refresh_studies(now);
        let mut jobs: Vec<CoachJob> = live.study_jobs().collect();
        for Entry { series, .. } in live.running.values().filter(|e| e.series.coaching()) {
            for (side, turn) in series.turns.iter().enumerate().filter(|(_, t)| !t.done) {
                if let Some(coach) = &series.sides[side].coach {
                    jobs.push(CoachJob {
                        series: series.id.clone(),
                        round_robin: series.round_robin.is_some(),
                        round: series.rounds.len() as u32,
                        stage: series.stage,
                        side: side as u8,
                        agent: coach.name.clone(),
                        token: turn.token.clone(),
                        warned: turn.warned,
                        warning_seconds: series.settings.warning_seconds,
                    });
                }
            }
        }
        for job in &jobs {
            if !live.sent.iter().any(|sent| sent.token == job.token) {
                live.sent.push_back(job.clone());
            }
        }
        while live.sent.len() > SENT {
            live.sent.pop_front();
        }
        let mut coaching = lock(&self.coaching);
        let changed = *coaching != jobs;
        *coaching = jobs;
        changed
    }

    fn save_entry(&self, entry: &mut Entry, now: u64) -> Result<()> {
        entry.unsaved = true;
        entry.series.saved = now;
        self.db.save_series(&entry.series)?;
        entry.unsaved = false;
        Ok(())
    }

    fn drive_one(&self, entry: &mut Entry, now: u64, offered: &HashSet<String>) -> Result<bool> {
        if entry.unsaved {
            self.save_entry(entry, now)?;
        }
        let mut changed = false;
        while entry.series.stage.running() {
            let moved = match entry.series.stage {
                SeriesStage::Pick | SeriesStage::Respond => self.coach(entry, now, offered)?,
                _ => self.play(entry, now)?,
            };
            if !moved {
                break;
            }
            changed = true;
            self.save_entry(entry, now)?;
        }
        Ok(changed)
    }

    /// The coaches' stages: whether anything came of them now.
    fn coach(&self, entry: &mut Entry, now: u64, offered: &HashSet<String>) -> Result<bool> {
        let since = now.saturating_sub(entry.driven);
        let series = &mut entry.series;
        let mut changed = false;
        for side in 0..2 {
            if series.turns[side].done {
                continue;
            }
            if let Some(coach) = &series.sides[side].coach
                && !offered.contains(&coach.user)
            {
                series.turns[side].ends_at += since;
                entry.waiting = Some(format!("{} is unavailable", coach.name));
                continue;
            }
            let warned = series.turns[side].warned;
            if series.out_of_time(side, now) {
                let settings = series.settings.clone();
                let excluded = self.series_excluded(&series.sides);
                let stage = series.stage;
                let slots = &mut series.round_mut().slots;
                if stage == SeriesStage::Pick {
                    let slot = &mut slots[side];
                    slot.board = slot.draft.clone().and_then(|pick| {
                        let config = board::check(&pick, &settings, &excluded, slot.seed).ok()?;
                        Some(Board {
                            config,
                            dealt: false,
                            brief: Some(pick.brief),
                            reason: Some(pick.reason),
                        })
                    });
                } else {
                    let slot = &mut slots[other(side)];
                    slot.response = slot.response_draft.clone();
                }
                series.turns[side].done = true;
                changed = true;
            }
            changed |= warned != series.turns[side].warned;
        }
        // Set above, so that both sides' times are kept.
        entry.driven = now;
        if !series.turns.iter().all(|t| t.done) {
            return Ok(changed);
        }
        entry.waiting = None;
        if series.stage == SeriesStage::Pick {
            let settings = series.settings.clone();
            let excluded = self.series_excluded(&series.sides);
            for slot in &mut series.round_mut().slots {
                if slot.board.is_none() {
                    slot.board = Some(Board {
                        config: board::deal(&settings, &excluded, slot.seed)
                            .map_err(Error::Conflict)?,
                        dealt: true,
                        brief: None,
                        reason: None,
                    });
                }
            }
            series.begin_responses(tokens(), now);
        } else {
            let notebooks = [0, 1].map(|s: Side| series.sides[s].notebook.clone());
            series.round_mut().notebooks = Some(notebooks);
            series.round_mut().played = now;
            series.stage = SeriesStage::Play;
        }
        Ok(true)
    }

    /// The round's games: starts those that aren't, and counts the round once both are
    /// over.
    fn play(&self, entry: &mut Entry, now: u64) -> Result<bool> {
        let unstarted: Vec<Side> = (0..2)
            .filter(|&p| !entry.series.round().slots[p].playing)
            .collect();
        if !unstarted.is_empty() {
            return self
                .host_series_games(entry, &unstarted, now)
                .map(|()| true);
        }
        let series = &mut entry.series;
        let name = series.id.clone();
        let mut changed = false;
        for picker in 0..2 {
            let slot = &mut series.round_mut().slots[picker];
            if slot.settled {
                continue;
            }
            let id = slot.games.last().expect("a started game").clone();
            if self.hub.holds_table(&id) {
                continue;
            }
            if slot.outcome.is_none() {
                match self.series_outcome(&id, picker, slot.games.len() < TRIES)? {
                    Some(outcome) => slot.outcome = Some(outcome),
                    None => {
                        eprintln!("dominion: {id} of series {name} is played again");
                        slot.playing = false;
                    }
                }
                changed = true;
                continue;
            }
            if (0..2).any(|seat| self.hub.debrief_pending(&id, seat)) {
                continue;
            }
            if let Ok(meta) = self.hub.meta(&id) {
                let said = |seat: usize| meta.debriefs.get(seat).cloned().flatten();
                slot.debriefs[picker] = said(1);
                slot.debriefs[other(picker)] = said(0);
            }
            slot.settled = true;
            changed = true;
        }
        if !series.round().over() {
            return Ok(changed);
        }
        match series.verdict() {
            Some(winner) => {
                series.stage = SeriesStage::Finished;
                series.winner = winner;
                series.ended = Some(now);
            }
            None => series.begin_round(seeds(), tokens(), now),
        }
        Ok(true)
    }

    /// How finished game `id` on `picker`'s kingdom went; nothing if it is to be played
    /// again: it is gone, or one of the agents never came to finish it and `again` says so.
    fn series_outcome(&self, id: &str, picker: Side, again: bool) -> Result<Option<Outcome>> {
        let Ok(report) = self.hub.report(id) else {
            return Ok(None);
        };
        if again && report.meta.ended.as_deref() == Some("abandoned") {
            return Ok(None);
        }
        let Some(result) = report.result.filter(|r| r.players.len() == 2) else {
            return Err(Error::Conflict(format!("{id} is over without a result")));
        };
        let mut outcome = Outcome {
            points: [0; 2],
            vp: [0; 2],
            turns: [0; 2],
            reason: (report.meta.ended.clone())
                .or(result.reason)
                .unwrap_or_default(),
        };
        let tied = result.players[0].rank == result.players[1].rank;
        for p in &result.players {
            let side = if p.index == 1 { picker } else { other(picker) };
            outcome.vp[side] = p.vp;
            outcome.turns[side] = p.turns;
            outcome.points[side] = match (tied, p.rank) {
                (true, _) => 1,
                (false, 1) => 2,
                (false, _) => 0,
            };
        }
        Ok(Some(outcome))
    }

    fn host_series_games(&self, entry: &mut Entry, pickers: &[Side], now: u64) -> Result<()> {
        let id = entry.series.id.clone();
        let round = entry.series.rounds.len() as u32;
        let tag = |picker: Side| SeriesGame {
            id: id.clone(),
            round,
            picker: picker as u8,
        };
        // One made just before the server stopped is already there.
        let made: HashMap<String, SeriesGame> = self.hub.series_games().into_iter().collect();
        let mut unmade = vec![];
        for &picker in pickers {
            let slot = &mut entry.series.round_mut().slots[picker];
            let found = (made.iter())
                .find(|(game, t)| **t == tag(picker) && !slot.games.contains(game))
                .map(|(game, _)| game.clone());
            match found {
                Some(game) => {
                    slot.games.push(game);
                    slot.playing = true;
                }
                None => unmade.push(picker),
            }
        }
        if unmade.is_empty() {
            return Ok(());
        }
        {
            let state = lock(&self.state);
            for side in &entry.series.sides {
                if !state.house.offers(&side.player.user) {
                    return conflict(format!("{} is unavailable", side.player.name));
                }
            }
        }
        let mut games = vec![];
        for picker in unmade {
            games.push((picker, self.series_game_setup(&entry.series, picker)?));
        }
        for (picker, (config, names, mut meta)) in games {
            // A capacity limit can admit one kingdom and delay the other.
            let reservation = self.reserve(&entry.series.host, 2)?;
            meta.series = Some(tag(picker));
            let game = self.hub.host(config, names, meta)?.game_id;
            let slot = &mut entry.series.round_mut().slots[picker];
            slot.games.push(game);
            slot.playing = true;
            let saved = self.save_entry(entry, now);
            reservation.keep();
            saved?;
        }
        Ok(())
    }

    fn series_game_setup(
        &self,
        series: &Series,
        picker: Side,
    ) -> Result<(dominion_engine::GameConfig, Vec<String>, Meta)> {
        let slot = &series.round().slots[picker];
        let board = slot.board.as_ref().expect("a kingdom to play");
        // Whoever chose the kingdom goes second.
        let seats = [other(picker), picker];
        let coached = series.sides.iter().any(|s| s.coach.is_some());
        let mut meta = Meta {
            source: Source::Series,
            host: Some(series.host.clone()),
            owners: seats
                .map(|s| Some(series.sides[s].player.user.clone()))
                .to_vec(),
            watchable: true,
            timed: true,
            clock: Some(ClockState::new(series.settings.clock)),
            undo: UndoRule::Off,
            agents: vec![true; 2],
            launch_options: seats.map(|s| series.sides[s].options).to_vec(),
            ..Meta::default()
        };
        crate::hub::brief(
            &NewGame {
                players: 2,
                briefs: seats
                    .map(|side| Some(coach::player_brief(series, picker, side)))
                    .to_vec(),
                debrief: coached.then(|| DEBRIEF.into()),
                ..NewGame::default()
            },
            &mut meta,
        )?;
        let names = seats.map(|s| series.sides[s].seat_name.clone()).to_vec();
        Ok((board.config.clone(), names, meta))
    }

    /// Whether `who` may cancel or void a series `host` created.
    fn manages(&self, who: Option<&Ident>, host: &str) -> bool {
        who.is_some_and(|w| w.user == host || self.user(&w.user).is_ok_and(|u| self.is_admin(&u)))
    }

    /// Stops a series where it stands: its games end, and it rates nobody.
    pub fn cancel_series(&self, who: &Ident, id: &str) -> Result<SeriesView> {
        let games = {
            let mut live = lock(&self.series);
            let Some(entry) = live.running.get_mut(id) else {
                return match self.db.series(id)? {
                    Some(_) => conflict(format!("series {id} is over")),
                    None => Err(unknown(id)),
                };
            };
            if !self.manages(Some(who), &entry.series.host) {
                return Err(Error::Forbidden(
                    "only whoever created a series cancels it".into(),
                ));
            }
            if let Some(meeting) = &entry.series.round_robin {
                return conflict(format!(
                    "cancel round robin {} to end its meetings",
                    meeting.id
                ));
            }
            let mut series = entry.series.clone();
            series.cancel(now_ms());
            self.db.save_series(&series)?;
            live.running.remove(id);
            self.publish_coaching(&mut live, now_ms());
            series.active_games().collect::<Vec<_>>()
        };
        self.end_cancelled_games(&games);
        self.series(Some(who), id)
    }

    fn end_cancelled_games(&self, games: &[String]) {
        for game in games {
            self.end_series_game(game);
        }
        self.dispatch();
        self.series_changes.send_modify(|v| *v += 1);
    }

    /// Takes a finished series out of the ratings, which become what the others make them.
    pub fn void_series(&self, who: &Ident, id: &str) -> Result<SeriesView> {
        if who.agent || !self.is_admin(&self.user(&who.user)?) {
            return Err(Error::Forbidden(
                "only the server's admins void series".into(),
            ));
        }
        if !self.db.void_series(id, now_ms())? {
            return match self.db.series(id)? {
                Some(_) => conflict(format!("series {id} isn't rated")),
                None => Err(unknown(id)),
            };
        }
        self.series_changes.send_modify(|v| *v += 1);
        self.series(Some(who), id)
    }

    /// Adds to the transcript of the coach sent for with `token`.
    pub fn append_coaching(&self, token: &str, inputs: &[TranscriptInput]) -> Result<()> {
        let job = {
            let live = lock(&self.series);
            let found = live.sent.iter().find(|job| job.token == token);
            found.cloned()
        }
        .ok_or_else(|| Error::Forbidden("no coach was sent with this token".into()))?;
        inputs.iter().try_for_each(super::transcripts::check)?;
        (self.db).append_transcript(&coaches_of(&job.series), job.side, &job.agent, inputs)?;
        self.series_changes.send_modify(|v| *v += 1);
        Ok(())
    }

    /// A page of what series `id`'s coaches were shown and said, a coach's seat being its
    /// side. A round's shows once it is over, and what they plan for the next one with that
    /// one. A round robin's own is what its coaches do between meetings, a coach's seat being
    /// its contestant, and shows once the event is over.
    pub fn series_transcript(&self, id: &str, after: u64) -> Result<TranscriptPage> {
        let shown_until = {
            let live = lock(&self.series);
            if live.events.contains_key(id) {
                return Ok(TranscriptPage {
                    next: after,
                    ..TranscriptPage::default()
                });
            }
            (live.running.get(id)).map_or(u64::MAX, |entry| entry.series.hidden_from())
        };
        if shown_until == u64::MAX && self.db.series(id)?.is_none() && self.db.event(id)?.is_none()
        {
            return Err(unknown(id));
        }
        let mut page = self.db.transcript(&coaches_of(id), after, false)?;
        if let Some(hidden) = (page.entries.iter()).position(|e| e.activity.time >= shown_until) {
            page.entries.truncate(hidden);
            page.next = page.entries.last().map_or(after, |e| e.sequence);
            page.more = false;
        }
        Ok(page)
    }

    /// Bumped whenever a series changes.
    pub fn subscribe_series(&self) -> tokio::sync::watch::Receiver<u64> {
        self.series_changes.subscribe()
    }

    fn series_ratings(&self) -> Result<HashMap<i64, RatingInfo>> {
        let standings = self.db.series_standings()?;
        Ok(standings.iter().map(|s| (s.id, rating_info(s))).collect())
    }

    /// The last series, newest first.
    pub fn series_list(&self) -> Result<SeriesList> {
        self.list_series(SeriesFilter::All)
    }

    pub(crate) fn standalone_series(&self) -> Result<SeriesList> {
        self.list_series(SeriesFilter::Standalone)
    }

    fn list_series(&self, filter: SeriesFilter) -> Result<SeriesList> {
        let ratings = self.series_ratings()?;
        let kept = self.db.all_series(filter, LISTED)?;
        Ok(SeriesList {
            series: (kept.iter())
                .map(|k| self.series_summary(k, &ratings))
                .collect(),
        })
    }

    /// Every contestant, best first.
    pub fn series_leaderboard(&self) -> Result<SeriesLeaderboard> {
        let name = |row: i64| self.db.user_ref(&id_of(row)).map(|u| u.name);
        let standings = self.db.series_standings()?;
        Ok(SeriesLeaderboard {
            contestants: (standings.iter())
                .filter_map(|s| {
                    Some(Contestant {
                        player: name(s.player)?,
                        coach: match s.coach {
                            0 => None,
                            coach => Some(name(coach)?),
                        },
                        rating: Some(rating_info(s)),
                    })
                })
                .collect(),
        })
    }

    fn series_summary(&self, kept: &Kept, ratings: &HashMap<i64, RatingInfo>) -> SeriesSummary {
        let s = &kept.series;
        SeriesSummary {
            id: s.id.clone(),
            round_robin: s.round_robin.clone(),
            contestants: (s.sides.iter())
                .map(|side| Contestant {
                    player: side.player.name.clone(),
                    coach: side.coach.as_ref().map(|c| c.name.clone()),
                    rating: ratings.get(&side.contestant).cloned(),
                })
                .collect(),
            settings: s.settings.clone(),
            stage: s.stage,
            round: s.rounds.len() as u32,
            played: s.played(),
            score: s.half_points().map(points).to_vec(),
            winner: s.winner,
            host: self.db.user_ref(&s.host).map(|u| u.name),
            created: s.created,
            ended: s.ended,
            voided: kept.voided,
            rated: kept.rated.clone(),
        }
    }

    /// Series `id` as anyone following it sees it.
    pub fn series(&self, who: Option<&Ident>, id: &str) -> Result<SeriesView> {
        let (live, studying) = {
            let live = lock(&self.series);
            let found = (live.running.get(id)).map(|e| (e.series.clone(), e.waiting.clone()));
            (found, live.studying(id))
        };
        let (kept, waiting) = match live {
            Some((series, waiting)) => (
                Kept {
                    series,
                    voided: None,
                    rated: vec![],
                },
                waiting,
            ),
            None => (self.db.series(id)?.ok_or_else(|| unknown(id))?, None),
        };
        let series = &kept.series;
        let last = series.rounds.len() - 1;
        let rounds = (series.rounds.iter().enumerate())
            .map(|(i, round)| {
                let over = round.over() || (i == last && series.stage == SeriesStage::Cancelled);
                let picking = i == last && series.stage == SeriesStage::Pick;
                SeriesRound {
                    boards: (round.slots.iter().enumerate())
                        .filter(|_| !picking)
                        .filter_map(|(picker, slot)| self.series_board(picker, slot, over))
                        .collect(),
                    notebooks: match &round.notebooks {
                        Some(notebooks) if over => notebooks.to_vec(),
                        _ => vec![],
                    },
                }
            })
            .collect();
        let coaching = (series.turns.iter())
            .filter(|_| series.coaching())
            .map(|t| Coaching {
                done: t.done,
                warned: t.warned && !t.done,
                ends_at: (!t.done).then_some(t.ends_at),
            })
            .collect();
        Ok(SeriesView {
            summary: self.series_summary(&kept, &self.series_ratings()?),
            coaching,
            studying: studying.into_iter().map(|side| side as u8).collect(),
            waiting,
            rounds,
            usage: match self.db.has_usage() {
                true => (self.db).game_usage(&coaches_of(id), &self.prices.snapshot())?,
                false => vec![],
            },
            now: now_ms(),
            manage: if series.round_robin.is_some() && series.stage.running() {
                false
            } else {
                self.manages(who, &series.host)
            },
        })
    }

    fn series_board(&self, picker: Side, slot: &state::Slot, over: bool) -> Option<SeriesBoard> {
        let board = slot.board.as_ref()?;
        let shown = board::show(&board.config).ok();
        let names = |cards: &[dominion_engine::Card]| -> Vec<String> {
            cards.iter().map(|c| c.name().to_string()).collect()
        };
        let played = slot.outcome.is_some();
        let own = |text: Option<&str>| text.map(String::from);
        Some(SeriesBoard {
            picker: picker as u8,
            dealt: board.dealt,
            kingdom: names(&board.config.kingdom),
            landscapes: names(&board.config.landscapes),
            others: shown.as_ref().map(|s| s.others.clone()).unwrap_or_default(),
            setup: shown.map(|s| s.setup).unwrap_or_default(),
            opening: names(board.config.opening.as_deref().unwrap_or_default()),
            game: slot.games.last().map(|id| match &slot.outcome {
                None => SeriesResult {
                    id: id.clone(),
                    running: !over,
                    reason: if over {
                        "cancelled".into()
                    } else {
                        String::new()
                    },
                    ..SeriesResult::default()
                },
                Some(o) => SeriesResult {
                    id: id.clone(),
                    running: false,
                    points: o.points.map(points).to_vec(),
                    vp: o.vp.to_vec(),
                    turns: o.turns.to_vec(),
                    reason: o.reason.clone(),
                },
            }),
            reasons: match over {
                true => [0, 1].map(|s| own(slot.reason(picker, s))).to_vec(),
                false => vec![],
            },
            briefs: match played {
                true => [0, 1].map(|s| own(slot.brief(picker, s))).to_vec(),
                false => vec![],
            },
            debriefs: match slot.settled {
                true => slot.debriefs.to_vec(),
                false => vec![],
            },
        })
    }
}

fn rating_info(s: &Standing) -> RatingInfo {
    RatingInfo {
        rating: s.rating.rating,
        deviation: s.rating.deviation_at(now_ms() / 1000),
        games: s.series,
        wins: s.wins,
        ties: s.ties,
        volatility: Some(s.rating.volatility),
        official: None,
    }
}
