//! An event round opens all its meetings together. Its schedule and the new series
//! commit together. Between rounds the individual series are the source of truth.

use super::state::{Contender, Series};
use super::{Arena, Entry, Error, Ident, LISTED, Live, Result, bad, conflict, points, store};
use crate::hub::{lock, now_ms};
use dominion_protocol::round_robin::{
    MAX_CONTESTANTS, MIN_CONTESTANTS, Meeting, MeetingRef, NewRoundRobin, Pairing, RoundRobinList,
    RoundRobinRound, RoundRobinSettings, RoundRobinStage, RoundRobinStanding, RoundRobinSummary,
    RoundRobinView,
};
use dominion_protocol::series::{Contestant, SeriesStage};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Event {
    pub id: String,
    pub host: String,
    pub stage: RoundRobinStage,
    pub settings: RoundRobinSettings,
    pub entrants: Vec<Contender>,
    pub rounds: Vec<RoundRobinRound>,
    pub round: usize,
    pub created: u64,
    pub ended: Option<u64>,
}

/// Keep the first contestant fixed, rotating the others past it. An empty seat
/// gives each contestant in an odd field one bye.
fn schedule(count: usize) -> Vec<RoundRobinRound> {
    let mut ring: Vec<_> = (0..count).collect();
    if !count.is_multiple_of(2) {
        ring.push(count);
    }
    let mut rounds = Vec::new();
    for _ in 1..ring.len() {
        let mut round = RoundRobinRound::default();
        for (&a, &b) in ring.iter().zip(ring.iter().rev()).take(ring.len() / 2) {
            if a == count || b == count {
                round.bye = Some(a.min(b));
            } else {
                round.pairings.push(Pairing {
                    contestants: [a, b],
                    series: None,
                });
            }
        }
        rounds.push(round);
        ring[1..].rotate_right(1);
    }
    rounds
}

fn results(rounds: &[RoundRobinRound]) -> impl Iterator<Item = ([usize; 2], &Meeting)> {
    rounds.iter().flat_map(|r| &r.pairings).filter_map(|p| {
        let m = p.series.as_ref()?;
        (m.stage == SeriesStage::Finished).then_some((p.contestants, m))
    })
}

/// The tie break is a mini-league of everyone on equal points. Comparing tied
/// pairs individually would make a three-way cycle impossible to sort.
pub(super) fn standings(count: usize, rounds: &[RoundRobinRound]) -> Vec<RoundRobinStanding> {
    let mut rows: Vec<_> = (0..count)
        .map(|contestant| RoundRobinStanding {
            contestant,
            ..Default::default()
        })
        .collect();
    for (pair, meeting) in results(rounds) {
        for (i, score) in pair.into_iter().zip(meeting.score) {
            rows[i].points += score;
            rows[i].played += meeting.games.len() as u32;
            rows[i].meetings += 1;
        }
    }
    for ([a, b], meeting) in results(rounds) {
        if rows[a].points == rows[b].points {
            rows[a].head_to_head += meeting.score[0];
            rows[b].head_to_head += meeting.score[1];
        }
    }
    rows.sort_by(|a, b| {
        b.points
            .total_cmp(&a.points)
            .then_with(|| b.head_to_head.total_cmp(&a.head_to_head))
    });
    let mut previous = None;
    let mut rank = 0;
    for (i, row) in rows.iter_mut().enumerate() {
        let score = (row.points, row.head_to_head);
        if previous != Some(score) {
            rank = i + 1;
            previous = Some(score);
        }
        row.rank = rank;
    }
    rows
}

fn snapshot(s: &Series, waiting: Option<String>) -> Meeting {
    Meeting {
        id: s.id.clone(),
        stage: s.stage,
        score: s.half_points().map(points),
        games: s
            .rounds
            .iter()
            .filter(|r| r.over())
            .flat_map(|r| r.slots.iter().filter_map(|slot| slot.games.last().cloned()))
            .collect(),
        waiting,
    }
}

impl Event {
    pub fn current(&self) -> impl Iterator<Item = &Meeting> {
        self.rounds[self.round - 1]
            .pairings
            .iter()
            .filter_map(|p| p.series.as_ref())
    }

    fn observe(&mut self, series: &Series, waiting: Option<String>) {
        let round = &mut self.rounds[self.round - 1];
        if let Some(pair) = round
            .pairings
            .iter_mut()
            .find(|p| p.series.as_ref().is_some_and(|m| m.id == series.id))
        {
            let known = pair.series.replace(snapshot(series, waiting));
            // From then on a coach's things are kept here, and go on changing.
            let ended = series.stage == SeriesStage::Finished
                && known.is_none_or(|m| m.stage != SeriesStage::Finished);
            if ended {
                for (i, side) in pair.contestants.into_iter().zip(&series.sides) {
                    self.entrants[i].notebook.clone_from(&side.notebook);
                    self.entrants[i].plan.clone_from(&side.plan);
                }
            }
        }
    }

    fn end(&mut self, stage: RoundRobinStage, now: u64) {
        self.stage = stage;
        self.ended = Some(now);
        // Each meeting keeps its own copy. Only a live event needs one for the next round.
        for entrant in &mut self.entrants {
            entrant.notebook.clear();
            entrant.plan = None;
        }
    }

    fn advance(&mut self, tx: &Transaction<'_>, now: u64) -> Result<Vec<Series>> {
        let mut started = vec![];
        let rounds = self.rounds.len();
        if self.round == rounds {
            self.end(RoundRobinStage::Finished, now);
        } else {
            self.round += 1;
            for pair in &mut self.rounds[self.round - 1].pairings {
                let meeting = MeetingRef {
                    id: self.id.clone(),
                    contestants: pair.contestants,
                    round: self.round,
                    rounds,
                    scout_seconds: if self.round > 1 {
                        self.settings.scout_seconds
                    } else {
                        0
                    },
                };
                let sides = pair.contestants.map(|i| {
                    let side = self.entrants[i].clone();
                    self.entrants[i].plan = None;
                    side
                });
                let series = store::start(
                    tx,
                    &self.host,
                    sides,
                    self.settings.series(),
                    Some(meeting),
                    now,
                )?;
                pair.series = Some(snapshot(&series, None));
                started.push(series);
            }
        }
        store::write_event(tx, self)?;
        Ok(started)
    }

    fn summary(&self, arena: &Arena) -> RoundRobinSummary {
        RoundRobinSummary {
            id: self.id.clone(),
            contestants: self
                .entrants
                .iter()
                .map(|c| Contestant {
                    player: c.player.name.clone(),
                    coach: c.coach.as_ref().map(|c| c.name.clone()),
                    rating: None,
                })
                .collect(),
            settings: self.settings.clone(),
            stage: self.stage,
            round: self.round,
            total_rounds: self.rounds.len(),
            completed: results(&self.rounds).count(),
            host: arena.db.user_ref(&self.host).map(|u| u.name),
            created: self.created,
            ended: self.ended,
        }
    }
}

fn unknown(id: &str) -> Error {
    Error::NotFound(format!("no round robin is called {id}"))
}

impl Arena {
    pub fn create_round_robin(&self, who: &Ident, new: &NewRoundRobin) -> Result<RoundRobinView> {
        let count = new.contestants.len();
        if !(MIN_CONTESTANTS..=MAX_CONTESTANTS).contains(&count) {
            return bad(format!(
                "a round robin has {MIN_CONTESTANTS} to {MAX_CONTESTANTS} contestants"
            ));
        }
        new.settings.check().map_err(Error::BadRequest)?;
        let meetings = count * (count - 1) / 2;
        let entrants = self.contenders(
            who,
            &new.contestants,
            &new.settings.series(),
            meetings as u32 * new.settings.games_per_meeting,
        )?;
        let now = now_ms();
        let id = {
            let mut live = lock(&self.series);
            let (event, started) = self.db.transaction(|tx| {
                let mut event = Event {
                    id: format!("r{}", store::next(tx, "round_robin")?),
                    host: who.user.clone(),
                    stage: RoundRobinStage::Running,
                    settings: new.settings.clone(),
                    entrants,
                    rounds: schedule(count),
                    round: 0,
                    created: now,
                    ended: None,
                };
                store::register(tx, &mut event.entrants)?;
                let started = event.advance(tx, now)?;
                Ok((event, started))
            })?;
            let id = event.id.clone();
            live.events.insert(id.clone(), event);
            live.running.extend(
                started
                    .into_iter()
                    .map(|s| (s.id.clone(), Entry::new(s, now))),
            );
            id
        };
        self.drive_series(now);
        self.series_changes.send_modify(|v| *v += 1);
        self.round_robin(Some(who), &id)
    }

    /// Rebuild the current round, including any meetings which finished before a restart.
    pub(super) fn restore_round_robins(&self, live: &mut Live) -> Result<()> {
        for mut event in self.db.events(true, usize::MAX >> 1)? {
            let ids: Vec<_> = event.current().map(|m| m.id.clone()).collect();
            for id in ids {
                if let Some(entry) = live.running.get(&id) {
                    event.observe(&entry.series, None);
                } else {
                    let kept = self.db.series(&id)?.ok_or_else(|| super::unknown(&id))?;
                    event.observe(&kept.series, None);
                }
            }
            live.events.insert(event.id.clone(), event);
        }
        Ok(())
    }

    /// Observe durable series changes before the driver drops finished series. If a
    /// transaction fails, the last round stays current and the next tick retries it.
    pub(super) fn drive_round_robins(&self, live: &mut Live, now: u64) -> bool {
        for entry in live.running.values().filter(|e| !e.unsaved) {
            if let Some(meeting) = &entry.series.round_robin
                && let Some(event) = live.events.get_mut(&meeting.id)
            {
                event.observe(&entry.series, entry.waiting.clone());
            }
        }
        let mut changed = false;
        for event in live.events.values_mut() {
            if !event.current().all(|m| m.stage == SeriesStage::Finished) {
                continue;
            }
            let mut next = event.clone();
            match self.db.transaction(|tx| next.advance(tx, now)) {
                Ok(started) => {
                    *event = next;
                    live.running.extend(
                        started
                            .into_iter()
                            .map(|s| (s.id.clone(), Entry::new(s, now))),
                    );
                    changed = true;
                }
                Err(e) => eprintln!("dominion: advancing round robin {}: {e}", event.id),
            }
        }
        live.events
            .retain(|_, e| e.stage == RoundRobinStage::Running);
        changed
    }

    pub fn round_robin_list(&self) -> Result<RoundRobinList> {
        let live = lock(&self.series);
        let mut running: Vec<_> = live.events.values().map(|e| e.summary(self)).collect();
        running.sort_by_key(|e| std::cmp::Reverse(e.created));
        running.extend(
            self.db
                .events(false, LISTED)?
                .iter()
                .map(|e| e.summary(self)),
        );
        Ok(RoundRobinList {
            round_robins: running,
        })
    }

    pub fn round_robin(&self, who: Option<&Ident>, id: &str) -> Result<RoundRobinView> {
        let (current, studying) = {
            let live = lock(&self.series);
            (live.events.get(id).cloned(), live.studying(id))
        };
        let event = match current {
            Some(event) => event,
            None => self.db.event(id)?.ok_or_else(|| unknown(id))?,
        };
        Ok(RoundRobinView {
            summary: event.summary(self),
            manage: event.stage == RoundRobinStage::Running && self.manages(who, &event.host),
            standings: standings(event.entrants.len(), &event.rounds),
            studying,
            rounds: event.rounds,
        })
    }

    /// Stop every unfinished meeting together. Already completed meetings still count.
    pub fn cancel_round_robin(&self, who: &Ident, id: &str) -> Result<RoundRobinView> {
        let mut games = vec![];
        {
            let mut live = lock(&self.series);
            let Some(mut event) = live.events.get(id).cloned() else {
                return match self.db.event(id)? {
                    Some(_) => conflict(format!("round robin {id} is over")),
                    None => Err(unknown(id)),
                };
            };
            if !self.manages(Some(who), &event.host) {
                return Err(Error::Forbidden(
                    "only the host or an admin can cancel a round robin".into(),
                ));
            }
            let now = now_ms();
            event.end(RoundRobinStage::Cancelled, now);
            let ids: Vec<_> = event
                .current()
                .filter(|m| m.stage.running())
                .map(|m| m.id.clone())
                .collect();
            self.db.transaction(|tx| {
                for id in &ids {
                    let entry = live.running.get(id).ok_or_else(|| super::unknown(id))?;
                    let mut series = entry.series.clone();
                    series.cancel(now);
                    games.extend(series.active_games());
                    store::write(tx, &series)?;
                    event.observe(&series, None);
                }
                store::write_event(tx, &event)
            })?;
            for id in ids {
                live.running.remove(&id);
            }
            live.events.remove(id);
            self.publish_coaching(&mut live, now);
        }
        self.end_cancelled_games(&games);
        self.round_robin(Some(who), id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_pair_occurs_once_and_no_contestant_plays_twice_in_a_round() {
        for n in MIN_CONTESTANTS..=MAX_CONTESTANTS {
            let rounds = schedule(n);
            assert_eq!(rounds.len(), n - 1 + n % 2);
            let mut met = HashSet::new();
            let mut byes = vec![0; n];
            for r in rounds {
                let mut seen = HashSet::new();
                if let Some(bye) = r.bye {
                    byes[bye] += 1;
                    seen.insert(bye);
                }
                for p in r.pairings {
                    let [a, b] = p.contestants;
                    assert!(a < n && b < n && a != b);
                    assert!(seen.insert(a) && seen.insert(b));
                    assert!(met.insert((a.min(b), a.max(b))));
                }
                assert_eq!(seen.len(), n);
            }
            assert_eq!(byes, vec![n % 2; n]);
            assert_eq!(met.len(), n * (n - 1) / 2);
        }
    }

    #[test]
    fn tied_entrants_are_ranked_by_their_games_against_each_other() {
        let mut rounds = schedule(4);
        // A beats B, B beats C, C beats A. They share first after sweeping D.
        for pair in rounds.iter_mut().flat_map(|r| &mut r.pairings) {
            let [a, b] = pair.contestants;
            let won = b == 3 || (a != 3 && (a + 1) % 3 == b);
            pair.series = Some(Meeting {
                id: format!("s{a}{b}"),
                stage: SeriesStage::Finished,
                score: if won { [2., 0.] } else { [0., 2.] },
                games: vec!["a".into(), "b".into()],
                waiting: None,
            });
        }
        let ranked = |rounds: &[RoundRobinRound]| {
            standings(4, rounds)
                .into_iter()
                .map(|s| (s.contestant, s.rank, s.points, s.head_to_head))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ranked(&rounds),
            [
                (0, 1, 4., 2.),
                (1, 1, 4., 2.),
                (2, 1, 4., 2.),
                (3, 4, 0., 0.)
            ]
        );
        // A splits with D, leaving B and C tied. B won their meeting.
        let m = rounds[0].pairings[0].series.as_mut().unwrap();
        m.score = [1.0, 1.0];
        assert_eq!(
            ranked(&rounds),
            [
                (1, 1, 4., 2.),
                (2, 2, 4., 0.),
                (0, 3, 3., 0.),
                (3, 4, 1., 0.)
            ]
        );
    }
}
