//! A coach scouts only the rounds that were closed when this meeting began.
//! Never pass through a spectator's series view, transcript or a report's meta.

use super::round_robin::standings;
use super::state::{Series, Side, other};
use super::{Arena, Error, Result, bad, board, coach};
use crate::hub::lock;
use dominion_protocol::round_robin::{MeetingRef, RoundRobinRound};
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

struct Field {
    names: Vec<String>,
    earlier: Vec<RoundRobinRound>,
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
                    let m = pair.series.as_ref().expect("a closed round");
                    m.games.iter().enumerate().map(move |(index, game)| Game {
                        round: r + 1,
                        series: &m.id,
                        game,
                        pair: pair.contestants,
                        index,
                    })
                })
            })
    }

    fn table(&self, meeting: &MeetingRef, side: Side) -> String {
        let mut text = format!(
            "Round robin {}, standings after {} completed event rounds. Ties go by points among tied contestants.",
            meeting.id,
            self.earlier.len()
        );
        for row in standings(self.names.len(), &self.earlier) {
            let i = row.contestant;
            let who = if i == meeting.contestants[side] {
                " (you)"
            } else if i == meeting.contestants[other(side)] {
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
    pub(super) fn scout(&self, series: &Series, side: Side, ask: ScoutArgs) -> Result<String> {
        let Some(meeting) = &series.round_robin else {
            return bad("only a round robin has earlier event rounds to scout");
        };
        let field = {
            let live = lock(&self.series);
            let Some(event) = live.events.get(&meeting.id) else {
                return bad("this round robin is over");
            };
            Field {
                names: event
                    .entrants
                    .iter()
                    .map(|c| {
                        let coach = match &c.coach {
                            Some(a) if a.user == c.player.user => "self-coached".into(),
                            Some(a) => format!("coached by {}", a.name),
                            None => "uncoached".into(),
                        };
                        format!("{} ({coach})", c.seat_name)
                    })
                    .collect(),
                earlier: event.rounds[..meeting.round - 1].to_vec(),
            }
        };
        if let Some(id) = &ask.game {
            if ask.contestant.is_some() || ask.round.is_some() || ask.offset != 0 {
                return bad("give a game id on its own or with log");
            }
            let Some(game) = field.games().find(|g| g.game == id) else {
                return bad("that game is not from a completed earlier round of this round robin");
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
        let contestant = ask
            .contestant
            .unwrap_or(meeting.contestants[other(side)] + 1);
        if contestant > field.names.len() {
            return bad("choose a contestant number from the standings, or 0 for everyone");
        }
        if ask.round.is_some_and(|r| r == 0 || r >= meeting.round) {
            return bad("choose a completed earlier event round");
        }
        let mut text = field.table(meeting, side);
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
