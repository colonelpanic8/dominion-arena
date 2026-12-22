//! Action statistics use observed own turns. Extra turns count, off-turn plays do not.
use super::{GameActivity, PastGame, PastPlayer, SeatActivity, mean, seat_outcome};
use dominion_protocol::stats::{
    ActionExample,
    ActionPattern::{self, *},
    ActionStat, GreeningTiming, PlaystyleStats, TurnActionPoint,
};
use std::collections::BTreeMap;

const HIGH: u32 = 6;
const PATTERNS: [ActionPattern; 6] = [Low, Modest, Taper, LateSurge, RepeatedHighs, BriefBurst];

fn median3(turns: &[u32]) -> u32 {
    let mut sorted = [turns[0], turns[1], turns[2]];
    sorted.sort_unstable();
    sorted[1]
}

pub(super) fn sustained(turns: &[u32]) -> bool {
    turns.iter().filter(|&&v| v >= HIGH).nth(2).is_some()
}

fn distribution(turn: &[f64]) -> [u32; 5] {
    let mut counts = [0; 5];
    for count in turn {
        counts[[3., 6., 10., 15.].partition_point(|v| v <= count)] += 1;
    }
    counts
}

pub(super) fn classify(turns: &[u32]) -> Option<ActionPattern> {
    let peak = *turns.iter().max()?;
    if peak <= 2 {
        return Some(Low);
    }
    if peak < HIGH {
        return Some(Modest);
    }
    if turns.len() >= 6 {
        let (prior, tail) = turns.split_at(turns.len() - 3);
        let prior_peak = *prior.iter().max().unwrap();
        let tail_peak = *tail.iter().max().unwrap();
        let best = prior.windows(3).map(median3).max().unwrap();
        if prior_peak > tail_peak && best >= 4 && median3(tail) <= best / 2 {
            return Some(Taper);
        }
        if tail_peak / 2 >= prior_peak {
            return Some(LateSurge);
        }
    }
    Some(if sustained(turns) {
        RepeatedHighs
    } else {
        BriefBurst
    })
}

#[derive(Default)]
struct Record {
    games: u32,
    score: Option<f64>,
}

impl Record {
    fn add(&mut self, score: Option<f64>) {
        self.games += 1;
        if let Some(score) = score {
            *self.score.get_or_insert(0.) += score;
        }
    }

    fn stat(&self, pattern: ActionPattern) -> ActionStat {
        ActionStat {
            pattern,
            games: self.games,
            win_rate: self.score.and_then(|sum| mean(sum, self.games)),
            example: None,
            roles: vec![],
        }
    }
}

// Linear interpolation at (n - 1) p, including the midpoint for even-sized samples.
fn quantile(sorted: &[f64], p: f64) -> f64 {
    let at = (sorted.len() - 1) as f64 * p;
    let lo = sorted[at.floor() as usize];
    lo + (sorted[at.ceil() as usize] - lo) * at.fract()
}

pub(super) fn points(
    bins: impl IntoIterator<Item = Vec<f64>>,
    minimum: usize,
) -> Vec<TurnActionPoint> {
    bins.into_iter()
        .enumerate()
        .filter(|(_, v)| v.len() >= minimum)
        .map(|(i, mut v)| {
            v.sort_unstable_by(f64::total_cmp);
            TurnActionPoint {
                index: i as u32 + 1,
                n: v.len() as u32,
                q1: quantile(&v, 0.25),
                median: quantile(&v, 0.5),
                q3: quantile(&v, 0.75),
            }
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Actions {
    greening: GreeningTiming,
    peaks: Vec<f64>,
    sustained: u32,
    turns: Vec<Vec<f64>>,
    progress: [Vec<f64>; 6],
    patterns: BTreeMap<ActionPattern, Record>,
    examples: BTreeMap<ActionPattern, (u64, ActionExample)>,
}

impl Actions {
    pub(super) fn add(&mut self, game: &PastGame, player: &PastPlayer, seat: &SeatActivity) {
        let turns = &seat.actions_by_turn;
        let Some(pattern) = classify(turns) else {
            return;
        };
        self.patterns
            .entry(pattern)
            .or_default()
            .add(Some(seat_outcome(&game.players, player).1));
        self.sustained += u32::from(sustained(turns));
        self.peaks.push(f64::from(*turns.iter().max().unwrap()));
        if turns.len() > self.turns.len() {
            self.turns.resize_with(turns.len(), Vec::new);
        }
        for (bin, &count) in self.turns.iter_mut().zip(turns) {
            bin.push(f64::from(count));
        }
        let intervals = self.progress.len();
        for (i, bin) in self.progress.iter_mut().enumerate() {
            let slice = &turns[i * turns.len() / intervals..(i + 1) * turns.len() / intervals];
            if !slice.is_empty() {
                bin.push(slice.iter().copied().map(f64::from).sum::<f64>() / slice.len() as f64);
            }
        }

        if let Some(green) = seat
            .first_province_turn
            .filter(|&t| t > 0 && t as usize <= turns.len())
        {
            match first_high(turns) {
                None => self.greening.never_reached_six += 1,
                Some(r) if green < r => self.greening.before += 1,
                Some(r) if green > r => self.greening.after += 1,
                _ => self.greening.same_turn += 1,
            }
        }

        let available = game.open || game.replayable;
        if self
            .examples
            .get(&pattern)
            .is_none_or(|(ended, ex)| (available, game.ended) > (ex.replay.is_some(), *ended))
        {
            self.examples.insert(
                pattern,
                (
                    game.ended,
                    ActionExample {
                        player: player.display_name(game.venue),
                        actions: turns.clone(),
                        first_province_turn: seat.first_province_turn,
                        replay: available.then(|| game.id.clone()),
                    },
                ),
            );
        }
    }

    pub(super) fn finish(mut self, out: &mut PlaystyleStats) {
        if self.peaks.is_empty() {
            return;
        }
        out.greening_timing = self.greening;
        self.peaks.sort_unstable_by(f64::total_cmp);
        out.avg_peak_actions_turn = Some(self.peaks.iter().sum::<f64>() / self.peaks.len() as f64);
        out.median_peak_actions_turn = Some(quantile(&self.peaks, 0.5));
        out.max_peak_actions_turn = self.peaks.last().map(|&v| v as u32);

        let mut all: Vec<_> = self.turns.iter().flatten().copied().collect();
        all.sort_unstable_by(f64::total_cmp);
        out.actions_played_per_turn = Some(all.iter().sum::<f64>() / all.len() as f64);
        out.median_actions_played_per_turn = Some(quantile(&all, 0.5));
        let minimum = 10.max(self.peaks.len().div_ceil(5));
        out.engine.peak_p90 = quantile(&self.peaks, 0.9);
        out.engine.sustained = self.sustained;
        out.engine.turns = self
            .turns
            .iter()
            .take_while(|v| v.len() >= minimum)
            .map(|v| distribution(v))
            .collect();
        out.action_turns = points(self.turns, minimum);
        out.action_progress = points(self.progress, 1);
        out.action_trajectories = PATTERNS
            .into_iter()
            .map(|pattern| {
                let mut stat = self.patterns.entry(pattern).or_default().stat(pattern);
                stat.example = self.examples.remove(&pattern).map(|(_, ex)| ex);
                stat
            })
            .collect();
    }
}

fn first_high(turns: &[u32]) -> Option<u32> {
    turns.iter().position(|&v| v >= HIGH).map(|i| i as u32 + 1)
}

pub(super) fn matchup(a: &[u32], b: &[u32]) -> (ActionPattern, Option<[ActionPattern; 2]>) {
    match (first_high(a), first_high(b)) {
        (None, None) => (LowActionMirror, None),
        (Some(_), None) => (Asymmetric, Some([OnlyHigh, OnlyLow])),
        (None, Some(_)) => (Asymmetric, Some([OnlyLow, OnlyHigh])),
        (Some(x), Some(y)) if x.abs_diff(y) <= 1 => (ParallelBuildup, None),
        (Some(x), Some(y)) if x < y => (StaggeredBuildup, Some([Earlier, Later])),
        _ => (StaggeredBuildup, Some([Later, Earlier])),
    }
}

#[derive(Default)]
pub(super) struct Matchups(BTreeMap<ActionPattern, Record>);

impl Matchups {
    pub(super) fn add(&mut self, game: &PastGame, act: &GameActivity, me: Option<u8>) {
        let [a, b] = game.players.as_slice() else {
            return;
        };
        let turns = |p: &PastPlayer| {
            act.seats
                .iter()
                .find(|s| s.seat == p.seat && !s.actions_by_turn.is_empty())
        };
        let (Some(sa), Some(sb)) = (turns(a), turns(b)) else {
            return;
        };
        let (pattern, roles) = matchup(&sa.actions_by_turn, &sb.actions_by_turn);
        let score = |p| seat_outcome(&game.players, p).1;
        let selected = me.map(|seat| if seat == a.seat { a } else { b });
        self.0.entry(pattern).or_default().add(selected.map(score));
        if let Some(roles) = roles {
            for (role, player) in roles.into_iter().zip([a, b]) {
                if me.is_none_or(|s| player.seat == s) {
                    self.0.entry(role).or_default().add(Some(score(player)));
                }
            }
        }
    }

    pub(super) fn finish(mut self) -> Vec<ActionStat> {
        if self.0.is_empty() {
            return vec![];
        }
        [
            LowActionMirror,
            Asymmetric,
            ParallelBuildup,
            StaggeredBuildup,
        ]
        .into_iter()
        .map(|pattern| {
            let mut stat = self.0.entry(pattern).or_default().stat(pattern);
            let roles: &[ActionPattern] = match pattern {
                Asymmetric => &[OnlyHigh, OnlyLow],
                StaggeredBuildup => &[Earlier, Later],
                _ => &[],
            };
            stat.roles = roles
                .iter()
                .map(|&role| self.0.entry(role).or_default().stat(role))
                .collect();
            stat
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_boundaries_and_precedence() {
        assert_eq!(classify(&[]), None);
        for (turns, expected) in [
            (&[2, 2, 2][..], Low),
            (&[0, 0, 0, 0, 0, 3], Modest),
            (&[5, 5, 5, 0, 0, 0], Modest),
            (&[0, 6, 6, 7, 1, 0, 0, 3, 4, 3], Taper),
            (&[6, 4, 0, 0, 2, 3], Taper),
            (&[6, 3, 0, 0, 0, 0], BriefBurst),
            (&[6, 5, 0, 3, 3, 0], BriefBurst),
            (&[6, 6, 0, 6, 0, 0], RepeatedHighs),
            (&[0, 1, 3, 6, 6, 6], LateSurge),
            (&[0, 0, 0, 0, 6, 0], LateSurge),
            (&[0, 2, 6, 6, 6], RepeatedHighs),
            (&[0, 2, 6, 1, 0], BriefBurst),
        ] {
            assert_eq!(classify(turns), Some(expected), "{turns:?}");
        }
    }

    #[test]
    fn race_uses_first_high_and_own_turn_distance() {
        assert_eq!(matchup(&[5], &[1]), (LowActionMirror, None));
        assert_eq!(matchup(&[5], &[7]), (Asymmetric, Some([OnlyLow, OnlyHigh])));
        assert_eq!(matchup(&[6, 0, 12], &[3, 6]), (ParallelBuildup, None));
        assert_eq!(
            matchup(&[6, 0, 12], &[3, 5, 6]),
            (StaggeredBuildup, Some([Earlier, Later]))
        );
    }

    #[test]
    fn buckets_partition_turns_and_sustained_includes_late_surges() {
        assert_eq!(
            distribution(&[0., 1., 2., 3., 5., 6., 9., 10., 14., 15., 64.]),
            [3, 2, 2, 2, 2]
        );
        let turns = [0, 0, 1, 6, 7, 8];
        assert_eq!(classify(&turns), Some(LateSurge));
        assert!(sustained(&turns));
        assert!(!sustained(&turns[..5]));
    }

    #[test]
    fn raw_turns_require_ten_and_twenty_percent_without_padding() {
        for (n, cutoff) in [(9, 10), (50, 10), (51, 11)] {
            let actions = Actions {
                peaks: vec![8.; n],
                turns: vec![vec![0.; n], vec![8.; n.min(cutoff)], vec![1.; cutoff - 1]],
                ..Default::default()
            };
            let mut stats = PlaystyleStats::default();
            actions.finish(&mut stats);
            assert_eq!(stats.engine.turns.len(), stats.action_turns.len());
            assert_eq!(stats.engine.peak_p90, 8.);
            if n < cutoff {
                assert!(stats.action_turns.is_empty());
            } else {
                assert_eq!(stats.action_turns.len(), 2);
                assert_eq!(stats.action_turns[1].n, cutoff as u32);
                assert_eq!(stats.action_turns[1].median, 8.);
            }
        }
    }
}
