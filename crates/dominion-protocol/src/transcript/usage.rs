//! Shared accounting rules for the transcript, finished games and statistics.
use super::{BatchOutcome, TokenUsage, TranscriptKind, Usage};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UsageRole {
    Player,
    Analyst,
    Aside,
}

impl UsageRole {
    pub fn label(self) -> &'static str {
        match self {
            Self::Player => "Player",
            Self::Analyst => "Analyst",
            Self::Aside => "Side question",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeatUsage {
    pub seat: u8,
    pub role: UsageRole,
    pub model: String,
    pub totals: UsageTotals,
    /// The player's batched steps, on its seat's Player row.
    #[serde(default, skip_serializing_if = "BatchTotals::is_empty")]
    pub batching: BatchTotals,
}

/// Steps that queued answers after their first, and how far they went.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BatchTotals {
    pub steps: u32,
    /// Steps queued with `then_play`.
    pub shorthand: u32,
    pub refused: u32,
    /// Answers queued after the first, by steps that were not refused.
    pub queued: u32,
    pub completed: u32,
    /// Steps that stopped before their last queued answer.
    pub stopped: u32,
    /// Why steps stopped early.
    pub stops: BTreeMap<String, u32>,
    /// Why steps were refused.
    pub refusals: BTreeMap<String, u32>,
}

impl BatchTotals {
    pub fn is_empty(&self) -> bool {
        self.steps == 0
    }

    pub fn add(&mut self, outcome: &BatchOutcome) {
        self.steps += 1;
        self.shorthand += u32::from(outcome.shorthand);
        let reason = outcome.reason.clone().unwrap_or_default();
        if outcome.refused {
            self.refused += 1;
            *self.refusals.entry(reason).or_default() += 1;
            return;
        }
        self.queued += outcome.queued;
        self.completed += outcome.completed;
        if outcome.completed < outcome.queued {
            self.stopped += 1;
            *self.stops.entry(reason).or_default() += 1;
        }
    }

    /// One line: how many steps batched, how much they queued and how far they went.
    pub fn summary(&self) -> String {
        fn reasons(counts: &BTreeMap<String, u32>) -> String {
            let mut top: Vec<_> = counts.iter().collect();
            top.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
            let mut parts: Vec<String> = (top.iter().take(3))
                .map(|(reason, n)| format!("{reason} ×{n}"))
                .collect();
            if top.len() > 3 {
                parts.push(format!("{} more", top.len() - 3));
            }
            parts.join("; ")
        }
        let accepted = self.steps - self.refused;
        let mut parts = vec![format!(
            "{} batched step{}",
            self.steps,
            if self.steps == 1 { "" } else { "s" }
        )];
        if self.shorthand > 0 {
            parts.push(format!("{} by then_play", self.shorthand));
        }
        if accepted > 0 {
            parts.push(format!(
                "{:.1} answers queued after the first",
                f64::from(self.queued) / f64::from(accepted)
            ));
        }
        if let Some(made) = (self.completed * 100).checked_div(self.queued) {
            parts.push(format!("{made}% of queued answers made"));
        }
        if self.stopped > 0 {
            parts.push(format!(
                "{} stopped early ({})",
                self.stopped,
                reasons(&self.stops)
            ));
        }
        if self.refused > 0 {
            parts.push(format!(
                "{} refused ({})",
                self.refused,
                reasons(&self.refusals)
            ));
        }
        parts.join(" · ")
    }

    pub fn merge(&mut self, other: &Self) {
        self.steps += other.steps;
        self.shorthand += other.shorthand;
        self.refused += other.refused;
        self.queued += other.queued;
        self.completed += other.completed;
        self.stopped += other.stopped;
        for (mine, theirs) in [
            (&mut self.stops, &other.stops),
            (&mut self.refusals, &other.refusals),
        ] {
            for (reason, n) in theirs {
                *mine.entry(reason.clone()).or_default() += n;
            }
        }
    }
}

/// Current list prices in millionths of a dollar. The hypothetical uncached
/// amount replaces both cache reads and writes with fresh input.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListCost {
    pub fresh: u64,
    pub read: u64,
    pub write: u64,
    pub output: u64,
    pub without_cache: u64,
}

impl ListCost {
    pub fn total(self) -> u64 {
        self.fresh
            .saturating_add(self.read)
            .saturating_add(self.write)
            .saturating_add(self.output)
    }

    fn merge(&mut self, other: Self) {
        self.fresh = self.fresh.saturating_add(other.fresh);
        self.read = self.read.saturating_add(other.read);
        self.write = self.write.saturating_add(other.write);
        self.output = self.output.saturating_add(other.output);
        self.without_cache = self.without_cache.saturating_add(other.without_cache);
    }
}

/// Reported and fallback amounts are disjoint. List price independently reprices
/// every sample, including samples already covered by a provider's report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageTotals {
    pub uncached: u64,
    pub cached: u64,
    pub written: u64,
    pub output: u64,
    pub reasoning: u64,
    pub reported_micros: Option<u64>,
    pub fallback_micros: Option<u64>,
    pub list_micros: Option<u64>,
    pub list_cost: Option<ListCost>,
    pub unpriced_tokens: u64,
    pub unlisted_tokens: u64,
}

fn plus(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        _ => a.or(b),
    }
}

impl UsageTotals {
    pub fn input(self) -> u64 {
        self.uncached
            .saturating_add(self.cached)
            .saturating_add(self.written)
    }

    pub fn tokens(self) -> u64 {
        self.input().saturating_add(self.output)
    }

    pub fn cost(self) -> Option<u64> {
        plus(self.reported_micros, self.fallback_micros)
    }

    pub fn merge(&mut self, other: Self) {
        self.uncached = self.uncached.saturating_add(other.uncached);
        self.cached = self.cached.saturating_add(other.cached);
        self.written = self.written.saturating_add(other.written);
        self.output = self.output.saturating_add(other.output);
        self.reasoning = self.reasoning.saturating_add(other.reasoning);
        self.unpriced_tokens = self.unpriced_tokens.saturating_add(other.unpriced_tokens);
        self.unlisted_tokens = self.unlisted_tokens.saturating_add(other.unlisted_tokens);
        self.reported_micros = plus(self.reported_micros, other.reported_micros);
        self.fallback_micros = plus(self.fallback_micros, other.fallback_micros);
        self.list_micros = plus(self.list_micros, other.list_micros);
        if let Some(parts) = other.list_cost {
            self.list_cost.get_or_insert_default().merge(parts);
        }
    }

    fn sample(s: &TokenUsage, covered: bool, list_cost: Option<ListCost>) -> Self {
        let mut totals = Self {
            uncached: s.uncached,
            cached: s.cached,
            written: s.written,
            output: s.output,
            reasoning: s.reasoning,
            list_micros: list_cost.map(ListCost::total).or(s.estimated_micros),
            list_cost,
            ..Self::default()
        };
        if totals.list_micros.is_none() {
            totals.unlisted_tokens = totals.tokens();
        }
        if !covered {
            totals.fallback_micros = totals.list_micros;
            totals.unpriced_tokens = totals.unlisted_tokens;
        }
        totals
    }
}

// Player reports cover an attempt. Each auxiliary reply has its own total.
#[derive(Clone, Default)]
pub struct UsageLedger {
    usage: BTreeMap<(u8, String, UsageRole, u64), Usage>,
    batches: BTreeMap<u8, BatchTotals>,
}

impl UsageLedger {
    pub fn add(
        &mut self,
        seat: u8,
        attempt: &str,
        kind: TranscriptKind,
        offset: u64,
        delta: Usage,
    ) {
        if delta.is_empty() {
            return;
        }
        let (role, reply) = match kind {
            TranscriptKind::Evaluation => (UsageRole::Analyst, offset),
            TranscriptKind::Asked | TranscriptKind::Answered => (UsageRole::Aside, offset),
            _ => (UsageRole::Player, 0),
        };
        let usage = self
            .usage
            .entry((seat, attempt.to_owned(), role, reply))
            .or_default();
        usage.samples.extend(delta.samples);
        usage.reported_micros = delta.reported_micros.or(usage.reported_micros);
    }

    pub fn add_batch(&mut self, seat: u8, outcome: &BatchOutcome) {
        self.batches.entry(seat).or_default().add(outcome);
    }

    pub fn samples(&self, seat: u8) -> impl Iterator<Item = (UsageRole, &TokenUsage)> {
        self.usage
            .iter()
            .filter(move |((p, ..), _)| *p == seat)
            .flat_map(|((_, _, role, _), usage)| usage.samples.iter().map(move |s| (*role, s)))
    }

    pub fn summaries(&self) -> Vec<SeatUsage> {
        self.summaries_with(|_| None)
    }

    pub fn summaries_with(
        &self,
        price: impl Fn(&TokenUsage) -> Option<ListCost>,
    ) -> Vec<SeatUsage> {
        let mut rows = BTreeMap::<_, UsageTotals>::new();
        for ((seat, _, role, _), usage) in &self.usage {
            let mut row = |model: &str, delta| {
                rows.entry((*seat, *role, model.to_owned()))
                    .or_default()
                    .merge(delta);
            };
            let reported = usage.reported_micros;
            let model = usage
                .samples
                .first()
                .map_or("Unknown", |s| s.model.as_str());
            // A single provider total cannot be split reliably across models.
            let mixed = reported.is_some() && usage.samples.iter().any(|s| s.model != model);
            let group = if mixed { "Multiple models" } else { model };
            if reported.is_some() && (!usage.samples.is_empty() || reported != Some(0)) {
                row(
                    group,
                    UsageTotals {
                        reported_micros: reported,
                        ..Default::default()
                    },
                );
            }
            for s in &usage.samples {
                row(
                    if mixed { group } else { &s.model },
                    UsageTotals::sample(s, reported.is_some(), price(s)),
                );
            }
        }
        let mut rows: Vec<SeatUsage> = rows
            .into_iter()
            .map(|((seat, role, model), totals)| SeatUsage {
                seat,
                role,
                model,
                totals,
                batching: BatchTotals::default(),
            })
            .collect();
        // Batches go to the model that did most of the seat's playing.
        for (seat, batching) in &self.batches {
            let player = (rows.iter_mut())
                .filter(|r| r.seat == *seat && r.role == UsageRole::Player)
                .max_by_key(|r| r.totals.tokens());
            match player {
                Some(row) => row.batching.merge(batching),
                None => rows.push(SeatUsage {
                    seat: *seat,
                    role: UsageRole::Player,
                    model: "Unknown".into(),
                    totals: UsageTotals::default(),
                    batching: batching.clone(),
                }),
            }
        }
        rows.sort_by(|a, b| (a.seat, a.role, &a.model).cmp(&(b.seat, b.role, &b.model)));
        rows
    }
}

pub fn usage_totals(rows: &[SeatUsage], selected: Option<u8>) -> UsageTotals {
    let mut total = UsageTotals::default();
    for row in rows {
        if selected.is_none_or(|s| s == row.seat) {
            total.merge(row.totals);
        }
    }
    total
}
