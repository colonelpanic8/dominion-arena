//! A coach scouts the rounds that were closed when its meeting began. Between meetings it also
//! sees what has finished of the round under way, which can no longer help it there.
//! Never pass through a spectator's series view, transcript or a report's meta.

use super::round_robin::{Event, standings};
use super::state::{Series, Side, other};
use super::{Arena, Error, Result, bad, board, coach};
use crate::hub::lock;
use dominion_protocol::round_robin::{Meeting, RoundRobinRound};
use dominion_protocol::series::SeriesStage;
use serde::Deserialize;
use std::fmt::Write;

const PAGE: usize = 12;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct ScoutArgs {
    contestant: Option<usize>,
    round: Option<usize>,
    offset: usize,
    game: Option<String>,
    log: Option<bool>,
}

/// What a coach may scout.
pub(super) struct Scouting<'a> {
    pub event: &'a Event,
    /// Its own contestant, and the one it plays or prepares for.
    pub me: usize,
    pub opponent: usize,
    /// How many event rounds it may look at. The last may still be going on: only its
    /// finished meetings show.
    pub rounds: usize,
}

struct Field {
    names: Vec<String>,
    earlier: Vec<RoundRobinRound>,
    /// How many of them are over.
    closed: usize,
}

struct Game<'a> {
    round: usize,
    series: &'a str,
    game: &'a str,
    pair: [usize; 2],
    index: usize,
}

impl Field {
    fn games(&self) -> impl Iterator<Item = Game<'_>> {
        self.earlier
            .iter()
            .enumerate()
            .rev()
            .flat_map(|(r, round)| {
                round.pairings.iter().flat_map(move |pair| {
                    let finished = |m: &&Meeting| m.stage == SeriesStage::Finished;
                    let m = pair.series.as_ref().filter(finished);
                    m.into_iter().flat_map(move |m| {
                        m.games.iter().enumerate().map(move |(index, game)| Game {
                            round: r + 1,
                            series: &m.id,
                            game,
                            pair: pair.contestants,
                            index,
                        })
                    })
                })
            })
    }

    fn table(&self, at: &Scouting<'_>) -> String {
        let mut text = format!(
            "Round robin {}, standings after {} completed event rounds{}. Ties go by points among tied contestants.",
            at.event.id,
            self.closed,
            match self.earlier.len() > self.closed {
                true => " and the meetings finished in the round under way",
                false => "",
            }
        );
        for row in standings(self.names.len(), &self.earlier) {
            let i = row.contestant;
            let who = if i == at.me {
                " (you)"
            } else if i == at.opponent {
                " (your opponent)"
            } else {
                ""
            };
            let _ = write!(
                text,
                "\nRank {}: #{} {}{who}, {} points in {} games, {} head-to-head.",
                row.rank,
                i + 1,
                self.names[i],
                row.points,
                row.played,
                row.head_to_head
            );
        }
        text
    }
}

impl Arena {
    /// [`Self::scout`] for the coach of a meeting under way: the rounds before it.
    pub(super) fn scout_meeting(
        &self,
        series: &Series,
        side: Side,
        ask: ScoutArgs,
    ) -> Result<String> {
        let Some(meeting) = &series.round_robin else {
            return bad("only a round robin has earlier event rounds to scout");
        };
        let Some(event) = lock(&self.series).events.get(&meeting.id).cloned() else {
            return bad("this round robin is over");
        };
        let at = Scouting {
            event: &event,
            me: meeting.contestants[side],
            opponent: meeting.contestants[other(side)],
            rounds: meeting.round - 1,
        };
        self.scout(&at, ask)
    }

    pub(super) fn scout(&self, at: &Scouting<'_>, ask: ScoutArgs) -> Result<String> {
        let names = (at.event.entrants.iter())
            .map(|c| {
                let coach = match &c.coach {
                    Some(a) if a.user == c.player.user => "self-coached".into(),
                    Some(a) => format!("coached by {}", a.name),
                    None => "uncoached".into(),
                };
                format!("{} ({coach})", c.seat_name)
            })
            .collect();
        let field = Field {
            names,
            earlier: at.event.rounds[..at.rounds].to_vec(),
            closed: at.rounds.min(at.event.round - 1),
        };
        if let Some(id) = &ask.game {
            if ask.contestant.is_some() || ask.round.is_some() || ask.offset != 0 {
                return bad("give a game id on its own or with log");
            }
            let Some(game) = field.games().find(|g| g.game == id) else {
                return bad("that game is not one of this round robin you can scout");
            };
            let prior = self.scouted_series(game.series)?;
            let mut text = game.describe(&prior, true)?;
            let report = self.hub.report(id)?;
            coach::decks(&mut text, &report);
            if ask.log.unwrap_or(true) {
                coach::log(&mut text, &report);
            }
            return Ok(text);
        }
        let contestant = ask.contestant.unwrap_or(at.opponent + 1);
        if contestant > field.names.len() {
            return bad("choose a contestant number from the standings, or 0 for everyone");
        }
        if ask.round.is_some_and(|r| r == 0 || r > at.rounds) {
            return bad("choose an event round you can scout");
        }
        let mut text = field.table(at);
        let games: Vec<_> = field
            .games()
            .filter(|g| {
                (contestant == 0 || g.pair.contains(&(contestant - 1)))
                    && ask.round.is_none_or(|r| r == g.round)
            })
            .collect();
        let whose = if contestant == 0 {
            "the whole field".into()
        } else {
            format!("contestant #{contestant}")
        };
        let _ = write!(
            text,
            "\n\n{} games for {whose}. Use contestant 0 for everyone, or game for the full record.",
            games.len()
        );
        let mut reading: Option<Series> = None;
        for game in games.iter().skip(ask.offset).take(PAGE) {
            if reading.as_ref().is_none_or(|s| s.id != game.series) {
                reading = Some(self.scouted_series(game.series)?);
            }
            let _ = write!(
                text,
                "\n- {}",
                game.describe(reading.as_ref().expect("loaded series"), false)?
            );
        }
        if ask.offset.saturating_add(PAGE) < games.len() {
            let _ = write!(
                text,
                "\nMore games: use the same filters with offset {}.",
                ask.offset + PAGE
            );
        }
        Ok(text)
    }

    fn scouted_series(&self, id: &str) -> Result<Series> {
        let kept = self.db.series(id)?.ok_or_else(|| super::unknown(id))?;
        if kept.series.stage != SeriesStage::Finished {
            return bad("that meeting has not finished");
        }
        Ok(kept.series)
    }
}

impl Game<'_> {
    fn describe(&self, series: &Series, detail: bool) -> Result<String> {
        let picker = self.index % 2;
        let first = other(picker);
        let slot = &series.rounds[self.index / 2].slots[picker];
        let (Some(b), Some(o)) = (&slot.board, &slot.outcome) else {
            return Err(Error::Storage("missing game in a finished meeting".into()));
        };
        let name = |s: Side| format!("#{} {}", self.pair[s] + 1, series.sides[s].seat_name);
        let result = match o.points[first] {
            2 => format!("{} won", name(first)),
            1 => "tied".into(),
            _ => format!("{} won", name(picker)),
        };
        let picked = if b.dealt {
            "random kingdom"
        } else {
            "picked this kingdom"
        };
        let mut text = format!(
            "{} (event round {}, {}): {} first, {} second ({picked}). {result}. In seat order, VP {}-{}, turns {}-{} ({}).",
            self.game,
            self.round,
            self.series,
            name(first),
            name(picker),
            o.vp[first],
            o.vp[picker],
            o.turns[first],
            o.turns[picker],
            o.reason
        );
        if detail {
            let shown = board::show(&b.config).map_err(Error::Storage)?;
            let _ = write!(text, "\n{}", board::outline(&b.config, &shown));
        } else {
            let cards = b
                .config
                .kingdom
                .iter()
                .chain(&b.config.landscapes)
                .map(|c| c.name())
                .collect::<Vec<_>>();
            let opening = board::opening(&b.config).unwrap_or_else(|| "shuffled".into());
            let _ = write!(text, " {}. Opening: {opening}.", cards.join(", "));
        }
        Ok(text)
    }
}
