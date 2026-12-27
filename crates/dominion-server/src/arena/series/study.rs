//! What coaches do while games are played: watch, take notes and plan their next kingdom.
//!
//! A coach's session ends with its work, so it is woken by a new job: when its downtime
//! begins, when one of its player's games ends and when it asked to be. What it saves is
//! kept with its side, and becomes the draft of its next pick. The wakes themselves are not
//! saved: after a restart every coach with time on its hands is woken again.

use super::super::{Arena, Error, Result, bad};
use super::coach::{self, CoachReply, args};
use super::round_robin::Event;
use super::scout::Scouting;
use super::state::{Contender, Plan, Series, Side, other};
use super::{Live, board, store};
use crate::house::CoachJob;
use crate::hub::{lock, token};
use dominion_protocol::series::{Pick, SeriesSettings, SeriesStage};
use dominion_protocol::view::{AgentView, PlayerView};
use serde::Deserialize;
use serde_json::Value;
use std::fmt::Write;

const RULES: &str = include_str!("study.md");
/// How often a coach is woken between two of its picks.
const WAKES: u32 = 6;
const MAX_WAKE_MINUTES: u32 = 60;

/// A coach with time on its hands.
#[derive(Clone, Debug, PartialEq)]
struct Idle {
    /// The round robin, or else the series, and its contestant or side there.
    of: (String, usize),
    /// The event round and the series round it follows.
    after: (usize, usize),
    agent: String,
    /// Its series, and its side in it; none on a bye.
    meeting: Option<(String, Side)>,
    /// Its next pick is against another opponent, so nothing it learns of this event round
    /// can still help it there.
    free: bool,
    /// How many of its player's games since its last pick are over.
    ended: usize,
}

pub(super) struct Study {
    token: String,
    idle: Idle,
    done: bool,
    wakes: u32,
    /// How many games were over when it last looked.
    seen: usize,
    wake_at: Option<u64>,
}

impl Study {
    fn new(idle: Idle) -> Study {
        Study {
            token: token(),
            seen: idle.ended,
            idle,
            done: false,
            wakes: 1,
            wake_at: None,
        }
    }

    fn wake_if_due(&mut self, now: u64) {
        let due = self.idle.ended > self.seen || self.wake_at.is_some_and(|at| at <= now);
        if self.done && due && self.wakes < WAKES {
            let wakes = self.wakes + 1;
            *self = Study::new(self.idle.clone());
            self.wakes = wakes;
        }
    }

    fn job(&self) -> CoachJob {
        let idle = &self.idle;
        // What it says while it plans for another opponent is the event's, not this meeting's.
        let (series, side) = match &idle.meeting {
            Some((id, side)) if !idle.free => (id.clone(), *side),
            _ => idle.of.clone(),
        };
        CoachJob {
            series,
            round_robin: idle.after.0 > 0,
            round: idle.after.0.max(idle.after.1) as u32,
            stage: SeriesStage::Play,
            side: side as u8,
            agent: idle.agent.clone(),
            token: self.token.clone(),
            warned: false,
            warning_seconds: 0,
        }
    }
}

/// Who `contestant` meets next after the event round under way: the round and the opponent.
fn next_meeting(event: &Event, contestant: usize) -> Option<(usize, usize)> {
    (event.rounds.iter().enumerate().skip(event.round)).find_map(|(i, round)| {
        round.pairings.iter().find_map(|p| match p.contestants {
            [a, b] if a == contestant => Some((i + 1, b)),
            [a, b] if b == contestant => Some((i + 1, a)),
            _ => None,
        })
    })
}

fn idle(live: &Live) -> Vec<Idle> {
    let mut out = vec![];
    let playing = |s: &Series| s.stage == SeriesStage::Play && s.settings.downtime;
    let standalone = (live.running.values().map(|e| &e.series))
        .filter(|s| s.round_robin.is_none() && playing(s) && s.may_go_on());
    for s in standalone {
        for (side, contender) in s.sides.iter().enumerate() {
            if let Some(coach) = &contender.coach {
                out.push(Idle {
                    of: (s.id.clone(), side),
                    after: (0, s.rounds.len()),
                    agent: coach.name.clone(),
                    meeting: Some((s.id.clone(), side)),
                    free: false,
                    ended: s.settled(),
                });
            }
        }
    }
    for event in live.events.values().filter(|e| e.settings.downtime) {
        let round = &event.rounds[event.round - 1];
        for (contestant, entrant) in event.entrants.iter().enumerate() {
            let Some(coach) = &entrant.coach else {
                continue;
            };
            let found = round.pairings.iter().find_map(|p| {
                let side = p.contestants.iter().position(|&c| c == contestant)?;
                Some((p.series.as_ref()?, side))
            });
            let (meeting, after, free, ended) = match found {
                None => (None, 0, true, 0),
                Some((m, side)) => {
                    let meeting = Some((m.id.clone(), side));
                    match live.running.get(&m.id).map(|e| &e.series) {
                        Some(s) if playing(s) => {
                            (meeting, s.rounds.len(), !s.may_go_on(), s.settled())
                        }
                        Some(s) if s.stage != SeriesStage::Finished => continue,
                        _ => (meeting, m.games.len() / 2, true, 2),
                    }
                }
            };
            if free && next_meeting(event, contestant).is_none() {
                continue;
            }
            out.push(Idle {
                of: (event.id.clone(), contestant),
                after: (event.round, after),
                agent: coach.name.clone(),
                meeting,
                free,
                ended,
            });
        }
    }
    out
}

impl Live {
    /// Ends the downtime that is over, starts what began, and wakes whoever is due.
    pub(super) fn refresh_studies(&mut self, now: u64) {
        let idle = idle(self);
        let same = |a: &Idle, b: &Idle| a.of == b.of && a.after == b.after;
        (self.studies).retain(|s| idle.iter().any(|i| same(i, &s.idle)));
        for i in idle {
            match self.studies.iter_mut().find(|s| same(&i, &s.idle)) {
                Some(study) => {
                    study.idle = i;
                    study.wake_if_due(now);
                }
                None => self.studies.push(Study::new(i)),
            }
        }
    }

    pub(super) fn study_jobs(&self) -> impl Iterator<Item = CoachJob> {
        self.studies.iter().filter(|s| !s.done).map(Study::job)
    }

    /// The contestants of round robin `id`, or the sides of that series, at work now.
    pub(super) fn studying(&self, id: &str) -> Vec<usize> {
        (self.studies.iter().filter(|s| !s.done))
            .filter_map(|s| match &s.idle.meeting {
                Some((series, side)) if series == id => Some(*side),
                _ => (s.idle.of.0 == id).then_some(s.idle.of.1),
            })
            .collect()
    }
}

/// All a coach at work between its picks can look at.
pub(super) struct Desk {
    token: String,
    idle: Idle,
    left: u32,
    settings: SeriesSettings,
    me: Contender,
    series: Option<Series>,
    event: Option<Event>,
    /// The games it may watch, its player's own first.
    games: Vec<String>,
}

impl Desk {
    fn next(&self) -> Option<(usize, usize)> {
        next_meeting(self.event.as_ref()?, self.idle.of.1)
    }

    fn scouting(&self) -> Option<Scouting<'_>> {
        let event = self.event.as_ref()?;
        let (me, free) = (self.idle.of.1, self.idle.free);
        let opponent = match (&self.series, &self.idle.meeting) {
            (Some(series), Some((_, side))) if !free => {
                series.round_robin.as_ref()?.contestants[other(*side)]
            }
            _ => self.next()?.1,
        };
        Some(Scouting {
            event,
            me,
            opponent,
            rounds: event.round - usize::from(!free),
        })
    }

    fn rules(&self) -> String {
        let (sets, opening) = coach::choices(&self.settings);
        let (what, goal) = match (&self.event, &self.series, &self.idle.meeting) {
            (Some(_), ..) => (
                "a round robin of Dominion series".to_string(),
                "Maximize your total game points across the tournament.",
            ),
            (_, Some(series), Some((_, side))) => (
                format!(
                    "a two-player Dominion series against {}",
                    coach::opponent(series, *side)
                ),
                "Your goal is to win the series.",
            ),
            _ => ("a Dominion series".into(), ""),
        };
        let field = match &self.event {
            None => "",
            Some(_) => {
                "\n## The field\n\n`scout` shows the standings and the games of earlier event \
                 rounds. Once your last kingdom of\na meeting is being played, your next pick is \
                 against another opponent. From then on you can\nalso `watch` and `scout` the \
                 other meetings of this event round, as can every coach. You\nnever see another \
                 side's briefs, notes or plans, and nobody sees yours.\n"
            }
        };
        RULES
            .replace("{player}", &self.me.seat_name)
            .replace("{event}", &what)
            .replace("{goal}", goal)
            .replace("{wakes}", &WAKES.to_string())
            .replace("{sets}", &sets)
            .replace("{opening}", opening)
            .replace("{field}", field)
    }

    /// Where things stand and what comes next.
    fn state(&self, arena: &Arena) -> String {
        let mut out = String::from("You have time between picks. ");
        match (&self.series, &self.idle.meeting) {
            (Some(s), Some((_, side))) => {
                let who = coach::opponent(s, *side);
                let round = s.rounds.len();
                let _ = match s.stage {
                    SeriesStage::Play => write!(
                        out,
                        "Round {round} against {who} is being played: {} of its 2 games are over.",
                        s.settled()
                    ),
                    _ => write!(out, "Your meeting with {who} is over."),
                };
            }
            _ => out.push_str("You have a bye this event round."),
        }
        out.push_str("\n\nYour next pick: ");
        match (&self.event, self.next()) {
            (Some(event), Some((round, opponent))) if self.idle.free => {
                let _ = write!(
                    out,
                    "event round {round} of {}, against #{} {}, once event round {} is over.",
                    event.rounds.len(),
                    opponent + 1,
                    event.entrants[opponent].seat_name,
                    round - 1
                );
            }
            (Some(_), _) => out.push_str("the next round of this meeting, once both games end."),
            _ => out.push_str(
                "the next round, once both games end, unless this one decides the series.",
            ),
        }
        out.push_str(&self.watchable(arena));
        if let (Some(series), Some((_, side))) = (&self.series, &self.idle.meeting) {
            let _ = write!(
                out,
                "\n\nScore against {}: {} ({}).",
                coach::opponent(series, *side),
                coach::standing(series, *side),
                series.settings.label()
            );
            let games = coach::games(series, *side);
            if !games.is_empty() {
                let _ = write!(
                    out,
                    "\n\nFinished games (`series_game` shows one in full):{games}"
                );
            }
        }
        if self.event.is_some() {
            out.push_str("\n\nCall `scout` for the standings and your next opponent's games.");
        }
        match self.me.notebook.as_str() {
            "" => out.push_str("\n\nYour notebook is empty."),
            notebook => {
                let _ = write!(out, "\n\nYour notebook:\n\n{notebook}");
            }
        }
        match &self.me.plan {
            None => out.push_str("\n\nYou have no kingdom planned for your next pick."),
            Some(plan) => {
                let plan = serde_json::to_string_pretty(&plan.pick).unwrap_or_default();
                let _ = write!(out, "\n\nThe kingdom you have planned:\n{plan}");
            }
        }
        out
    }

    /// The games being played, a line each.
    fn watchable(&self, arena: &Arena) -> String {
        let mut out = String::new();
        for game in &self.games {
            // One that ended a moment ago may be gone.
            let Ok(seen) = arena.hub.watch_view(game, usize::MAX, None) else {
                continue;
            };
            let view = &seen.view;
            let players: Vec<String> = (players(view).into_iter())
                .map(|p| {
                    format!(
                        "{} {} VP after {} turns",
                        p.name,
                        p.vp.unwrap_or_default(),
                        p.turns_taken.unwrap_or_default()
                    )
                })
                .collect();
            let over = match view.game.running {
                true => "",
                false => " (over, its players are being debriefed)",
            };
            let _ = write!(out, "\n- {game}: {}{over}", players.join(", "));
        }
        match out.is_empty() {
            true => "\n\nNo game you can watch is being played.".into(),
            false => format!("\n\nBeing played (`watch` shows one):{out}"),
        }
    }

    fn watch(&self, arena: &Arena, ask: &WatchArgs) -> Result<String> {
        let Some(game) = &ask.game else {
            return Ok(self.watchable(arena).trim_start().into());
        };
        if !self.games.contains(game) {
            return bad(format!(
                "{game:?} is not being played where you can watch it; leave `game` out for a \
                 list, or read a finished one with `series_game`{}",
                match self.event {
                    Some(_) => " or `scout`",
                    None => "",
                }
            ));
        }
        let view = arena.hub.watch_view(game, 0, None)?.view;
        let mut out = format!("{game}, seat order {}.", {
            let names: Vec<&str> = players(&view).iter().map(|p| p.name.as_str()).collect();
            names.join(" then ")
        });
        if ask.from_turn.is_none()
            && let Some(config) = arena.hub.configuration(game)
            && let Ok(shown) = board::show(&config)
        {
            let _ = write!(out, "\n{}", board::outline(&config, &shown));
        }
        for p in players(&view) {
            let deck: Vec<String> = (p.owned.known.iter())
                .map(|(card, n)| format!("{n} {card}"))
                .collect();
            let _ = write!(
                out,
                "\n{}: {} VP after {} turns. Owns {}",
                p.name,
                p.vp.unwrap_or_default(),
                p.turns_taken.unwrap_or_default(),
                deck.join(", ")
            );
        }
        out.push_str("\n\n## Log\n");
        let log = &view.since_last_decision;
        let from = match ask.from_turn {
            None => 0,
            Some(turn) => (log.iter())
                .position(|l| l.turn_number().is_some_and(|n| n >= turn))
                .unwrap_or(log.len()),
        };
        for line in &log[from..] {
            let _ = write!(out, "\n{}", line.text);
        }
        Ok(out)
    }
}

/// In seat order.
fn players(view: &AgentView) -> Vec<&PlayerView> {
    let mut players: Vec<_> = view.you.iter().chain(&view.opponents).collect();
    players.sort_by_key(|p| p.index);
    players
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct WatchArgs {
    game: Option<String>,
    from_turn: Option<u32>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FinishArgs {
    wake_in_minutes: Option<u32>,
}

fn over() -> Error {
    Error::Forbidden("this time between picks is over".into())
}

impl Arena {
    /// What the coach with `token` works at between its picks; nothing if it is no such
    /// coach's.
    pub(super) fn desk(&self, token: &str) -> Result<Option<Desk>> {
        let mut live = lock(&self.series);
        let Some(study) = live.studies.iter_mut().find(|s| s.token == token) else {
            return Ok(None);
        };
        if study.done {
            return Err(Error::Forbidden("you are done until you are woken".into()));
        }
        study.seen = study.idle.ended;
        let (idle, left) = (study.idle.clone(), WAKES - study.wakes);
        let event = live.events.get(&idle.of.0).cloned();
        let running = |id: &String| live.running.get(id).map(|e| &e.series);
        let series = match &idle.meeting {
            None => None,
            Some((id, _)) => match running(id) {
                Some(series) => Some(series.clone()),
                None => self.db.series(id)?.map(|kept| kept.series),
            },
        };
        let mut games: Vec<String> = (idle.meeting.iter())
            .filter_map(|(id, _)| running(id))
            .flat_map(Series::active_games)
            .collect();
        if let Some(event) = event.as_ref().filter(|_| idle.free) {
            let others = (event.current())
                .filter(|m| idle.meeting.as_ref().is_none_or(|(id, _)| *id != m.id))
                .filter_map(|m| running(&m.id))
                .filter(|s| s.stage == SeriesStage::Play);
            games.extend(others.flat_map(Series::active_games));
        }
        // While its series runs a coach's things are there, and afterwards with the event.
        let playing =
            (idle.meeting.as_ref()).and_then(|(id, side)| Some(running(id)?.sides[*side].clone()));
        let entrant = event.as_ref().map(|e| e.entrants[idle.of.1].clone());
        let Some(me) = playing.or(entrant) else {
            return Err(over());
        };
        let settings = match (&event, &series) {
            (Some(event), _) => event.settings.series(),
            (_, Some(series)) => series.settings.clone(),
            _ => return Err(over()),
        };
        Ok(Some(Desk {
            token: token.into(),
            idle,
            left,
            settings,
            me,
            series,
            event,
            games,
        }))
    }

    pub(super) fn study_tool(
        &self,
        desk: &Desk,
        tool: &str,
        given: Value,
        now: u64,
    ) -> Result<CoachReply> {
        let mut done = false;
        let text = match tool {
            "rules" => desk.rules(),
            "series" => desk.state(self),
            "series_game" => match (&desk.series, &desk.idle.meeting) {
                (Some(series), Some((_, side))) => self.coach_game(series, *side, &args(given)?)?,
                _ => return bad("you have a bye: your player's games are in `scout`"),
            },
            "watch" => desk.watch(self, &args(given)?)?,
            "scout" => match desk.scouting() {
                Some(scouting) => self.scout(&scouting, args(given)?)?,
                None => return bad("only a round robin has other games to scout"),
            },
            "cards" => coach::search(&desk.settings, &args(given)?)?,
            "write_notebook" => {
                let text = coach::notebook(given)?;
                self.study_change(desk, now, |me| {
                    me.notebook = text;
                    Ok("Your notebook is saved.".into())
                })?
            }
            "save_draft" => {
                let pick: Pick = args(given)?;
                self.study_change(desk, now, |me| {
                    let seed = (me.plan.as_ref()).map_or_else(rand::random, |p| p.seed);
                    let excluded = self.series_excluded(std::slice::from_ref(me));
                    let config = board::check(&pick, &desk.settings, &excluded, seed)
                        .map_err(Error::BadRequest)?;
                    let shown = board::show(&config).map_err(Error::BadRequest)?;
                    me.plan = Some(Plan { seed, pick });
                    Ok(format!(
                        "Planned. It will be your draft in your next pick. As it stands this \
                         would be played:\n{}",
                        board::outline(&config, &shown)
                    ))
                })?
            }
            "finish" => {
                let FinishArgs { wake_in_minutes } = args(given)?;
                if wake_in_minutes.is_some_and(|m| !(1..=MAX_WAKE_MINUTES).contains(&m)) {
                    return bad(format!("wake_in_minutes is from 1 to {MAX_WAKE_MINUTES}"));
                }
                let mut live = lock(&self.series);
                let study = (live.studies.iter_mut())
                    .find(|s| s.token == desk.token)
                    .ok_or_else(over)?;
                study.done = true;
                study.wake_at = wake_in_minutes.map(|m| now + u64::from(m) * 60_000);
                drop(live);
                self.series_changes.send_modify(|v| *v += 1);
                done = true;
                match desk.left {
                    0 => "You are done until your next pick.".into(),
                    left => format!(
                        "You are done for now. You can be woken {} more before your next pick.",
                        dominion_engine::amount(left, "time", "times")
                    ),
                }
            }
            _ => {
                return Err(Error::NotFound(format!(
                    "a coach has no tool {tool:?} between picks"
                )));
            }
        };
        Ok(CoachReply { text, done })
    }

    /// Changes what a coach keeps from one pick to the next, and saves it.
    fn study_change(
        &self,
        desk: &Desk,
        now: u64,
        change: impl FnOnce(&mut Contender) -> Result<String>,
    ) -> Result<String> {
        let mut guard = lock(&self.series);
        let live = &mut *guard;
        let idle = (live.studies.iter())
            .find(|s| s.token == desk.token && !s.done)
            .map(|s| s.idle.clone())
            .ok_or_else(over)?;
        if let Some((id, side)) = &idle.meeting
            && let Some(entry) = live.running.get_mut(id)
        {
            let mut series = entry.series.clone();
            let out = change(&mut series.sides[*side])?;
            series.saved = now;
            self.db.save_series(&series)?;
            entry.series = series;
            return Ok(out);
        }
        let event = live.events.get_mut(&idle.of.0).ok_or_else(over)?;
        let mut next = event.clone();
        let out = change(&mut next.entrants[idle.of.1])?;
        self.db.transaction(|tx| store::write_event(tx, &next))?;
        *event = next;
        Ok(out)
    }
}
