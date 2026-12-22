//! Output per own turn. Only observed Buy decisions contribute to the coin series.
use super::{SeatActivity, actions::points, ratio};
use dominion_protocol::stats::{Economy, TurnActionPoint};

#[derive(Default)]
struct Sample {
    sum: f64,
    n: u32,
}
impl Sample {
    fn add(&mut self, x: f64) {
        self.sum += x;
        self.n += 1;
    }
    fn mean(&self) -> Option<f64> {
        (self.n > 0).then(|| self.sum / f64::from(self.n))
    }
}

#[derive(Default)]
struct Curve {
    raw: Vec<Vec<f64>>,
    progress: [Vec<f64>; 6],
    seats: usize,
}

impl Curve {
    fn add(&mut self, values: &[Option<u32>]) {
        if values.iter().all(Option::is_none) {
            return;
        }
        self.seats += 1;
        self.raw
            .resize_with(self.raw.len().max(values.len()), Vec::new);
        for (row, v) in self.raw.iter_mut().zip(values) {
            if let Some(v) = v {
                row.push(f64::from(*v));
            }
        }
        for (i, row) in self.progress.iter_mut().enumerate() {
            let mut bin = Sample::default();
            for &v in values[i * values.len() / 6..(i + 1) * values.len() / 6]
                .iter()
                .flatten()
            {
                bin.add(f64::from(v));
            }
            if let Some(avg) = bin.mean() {
                row.push(avg);
            }
        }
    }
    fn finish(self) -> (Vec<TurnActionPoint>, Vec<TurnActionPoint>, u32) {
        let cutoff = 10.max(self.seats.div_ceil(5));
        (
            points(self.progress, 1),
            points(
                self.raw.into_iter().take_while(|row| row.len() >= cutoff),
                cutoff,
            ),
            cutoff as u32,
        )
    }
}

#[derive(Default)]
pub(super) struct Accumulator {
    coins: Curve,
    gains: Curve,
    first: [Sample; 3],
    delay: Sample,
    coin_turns: u32,
    eight: u32,
    gained: Sample,
    counts: [u32; 3],
    tracked: u32,
    other: u32,
    supply: Sample,
    net: Sample,
}

impl Accumulator {
    pub(super) fn add(&mut self, seat: &SeatActivity) {
        let coins: Vec<_> = seat.output.iter().map(|t| t.coins).collect();
        self.coins.add(&coins);
        self.gains.add(
            &seat
                .output
                .iter()
                .map(|t| Some(t.gained.len() as u32))
                .collect::<Vec<_>>(),
        );
        for (threshold, sample) in [5, 8, 16].into_iter().zip(&mut self.first) {
            if let Some(i) = coins
                .iter()
                .position(|&v| v.is_some_and(|c| c >= threshold))
            {
                sample.add((i + 1) as f64);
                if threshold == 8
                    && let Some(green) = seat.first_province_turn
                {
                    self.delay.add(f64::from(green) - (i + 1) as f64);
                }
            }
        }
        for turn in &seat.output {
            if let Some(coins) = turn.coins {
                self.coin_turns += 1;
                self.eight += u32::from(coins >= 8);
            }
            let n = turn.gained.len() as u32;
            self.gained.add(f64::from(n));
            for (at, count) in [3, 5, 8].into_iter().zip(&mut self.counts) {
                *count += u32::from(n >= at);
            }
            if let Some(bought) = turn.purchased {
                self.tracked += n;
                self.other += n.saturating_sub(bought);
            }
            if let Some(v) = turn.supply_gains {
                self.supply.add(f64::from(v));
            }
            if let Some(v) = turn.net {
                self.net.add(f64::from(v));
            }
        }
    }
    pub(super) fn finish(self) -> Economy {
        let (coins, coins_by_turn, coin_cutoff) = self.coins.finish();
        let (gains, gains_by_turn, gain_cutoff) = self.gains.finish();
        Economy {
            coin_cutoff,
            gain_cutoff,
            coins,
            coins_by_turn,
            gains,
            gains_by_turn,
            coin_turns: self.coin_turns,
            observed_turns: self.gained.n,
            first_money: self.first.map(|v| v.mean()),
            green_delay: self.delay.mean(),
            eight_rate: ratio(self.eight, self.coin_turns),
            gains_per_turn: self.gained.mean(),
            gain_rates: self.counts.map(|c| ratio(c, self.gained.n)),
            non_buy_share: ratio(self.other, self.tracked),
            supply_per_turn: self.supply.mean(),
            net_per_turn: self.net.mean(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dominion_protocol::stats::TurnOutput;

    #[test]
    fn missing_buy_decisions_and_short_games_are_not_zeroes() {
        let mut acc = Accumulator::default();
        for i in 0..12 {
            let mut seat = SeatActivity::default();
            seat.output.push(TurnOutput {
                coins: Some(0),
                ..Default::default()
            });
            if i < 10 {
                seat.output.push(TurnOutput {
                    coins: Some(8),
                    gained: vec!["Silver".into(); 3],
                    purchased: Some(1),
                    ..Default::default()
                });
                seat.output.push(TurnOutput {
                    coins: None,
                    ..Default::default()
                });
            }
            acc.add(&seat);
        }
        let e = acc.finish();
        assert_eq!(e.observed_turns, 32);
        assert_eq!(e.coin_turns, 22);
        assert_eq!(e.first_money, [Some(2.), Some(2.), None]);
        assert_eq!(e.coins_by_turn.len(), 2);
        assert_eq!(e.coins_by_turn[1].n, 10);
        assert_eq!(e.coins_by_turn[1].median, 8.);
        assert_eq!(e.gains_by_turn[2].median, 0.);
        assert_eq!(e.non_buy_share, Some(2. / 3.));
        assert_eq!(e.gain_rates[0], Some(10. / 32.));
    }
}
