use super::{Feed, Kind, Show};
use dioxus::prelude::*;
use dominion_protocol::transcript::{TokenUsage, Usage};
use std::collections::BTreeMap;

// Each auxiliary reply has its own CLI total, independent of the playing session.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    Player,
    Analyst(u64),
    Aside(u64),
}

impl Source {
    fn label(self) -> &'static str {
        match self {
            Self::Player => "Player",
            Self::Analyst(_) => "Analyst",
            Self::Aside(_) => "Side question",
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Ledger(BTreeMap<(u8, String, Source), Usage>);

impl Ledger {
    pub fn add(&mut self, seat: u8, attempt: &str, kind: Kind, offset: u64, delta: Usage) {
        if !delta.is_empty() {
            let source = match kind {
                Kind::Evaluation => Source::Analyst(offset),
                Kind::Asked | Kind::Answered => Source::Aside(offset),
                _ => Source::Player,
            };
            let usage = self
                .0
                .entry((seat, attempt.to_string(), source))
                .or_default();
            usage.samples.extend(delta.samples);
            usage.reported_micros = delta.reported_micros.or(usage.reported_micros);
        }
    }

    fn samples(&self, seat: u8) -> impl Iterator<Item = (Source, &TokenUsage)> {
        self.0
            .iter()
            .filter(move |((p, _, _), _)| *p == seat)
            .flat_map(|((_, _, source), usage)| usage.samples.iter().map(move |s| (*source, s)))
    }

    fn totals(&self, selected: Option<u8>) -> Totals {
        let mut totals = Totals::default();
        for ((seat, _, _), usage) in &self.0 {
            if selected.is_some_and(|s| s != *seat) {
                continue;
            }
            if let Some(cost) = usage.reported_micros {
                totals.micros += u128::from(cost);
                totals.reported = true;
            }
            for sample in &usage.samples {
                totals.tokens += tokens(sample);
                if usage.reported_micros.is_none() {
                    if let Some(cost) = sample.estimated_micros {
                        totals.micros += u128::from(cost);
                        totals.estimated = true;
                    } else {
                        totals.unpriced = true;
                    }
                }
            }
        }
        totals
    }
}

fn tokens(s: &TokenUsage) -> u128 {
    u128::from(s.uncached) + u128::from(s.cached) + u128::from(s.written) + u128::from(s.output)
}

#[derive(Default)]
struct Totals {
    tokens: u128,
    micros: u128,
    reported: bool,
    estimated: bool,
    unpriced: bool,
}

impl Totals {
    fn label(&self) -> String {
        let source = match (self.estimated, self.reported) {
            (false, false) => return format!("{} tokens · Unpriced", number(self.tokens)),
            (false, true) => "reported",
            (true, false) => "estimated",
            (true, true) => "reported + estimated",
        };
        let partial = if self.unpriced {
            " · Some usage unpriced"
        } else {
            ""
        };
        format!(
            "{} tokens · {} {source}{partial}",
            number(self.tokens),
            dollars(self.micros)
        )
    }
}

fn number(n: impl Into<u128>) -> String {
    let mut s = n.into().to_string();
    for i in (1..s.len()).rev().skip(2).step_by(3) {
        s.insert(i, ',');
    }
    s
}

fn dollars(micros: u128) -> String {
    if (1..1000).contains(&micros) {
        return "<$0.001".into();
    }
    format!("${:.3}", micros as f64 / 1e6)
}

fn position(s: &TokenUsage) -> String {
    match (s.turn, s.player) {
        (Some(0), _) => "Opening".into(),
        (Some(n), Some(p)) => format!("P{} · Turn {n}", u16::from(p) + 1),
        (Some(n), None) => format!("Turn {n}"),
        _ => "Unsplit".into(),
    }
}

#[component]
pub(super) fn Panel(feed: Feed, show: Show) -> Element {
    let timeline = feed.timeline.read();
    let ledger = &timeline.usage;
    let selected = (show.seat)();
    let total = ledger.totals(selected);
    if total.tokens == 0 {
        return rsx! {};
    }
    let seats: Vec<_> = super::agents(&timeline)
        .into_iter()
        .filter(|(seat, _)| selected.is_none_or(|s| s == *seat))
        .map(|(seat, name)| (seat, name, ledger.totals(Some(seat))))
        .collect();
    rsx! {
        details { class:"panel transcript-usage",
            summary { "Model usage · {total.label()}" }
            p { "Usage through the last reported turn. Output includes reasoning. Turn estimates use current list prices. A provider’s reported cost takes precedence in totals." }
            for (seat, name, subtotal) in seats {
                h3 { style:"--seat: var(--seat-{seat % 6})",
                    span { class:"seat-dot" } "P{seat + 1} · {name}"
                    if subtotal.tokens > 0 { " · {subtotal.label()}" } else { " · No usage reported" }
                }
                if subtotal.tokens > 0 {
                    div { class:"usage-scroll",
                        table { "aria-label":"Model usage for {name}",
                            thead { tr {
                                for title in ["Position", "Role", "Model", "Speed", "Fresh input", "Cache read", "Cache write", "Output", "Reasoning", "Total", "Est. cost"] {
                                    th { scope:"col", "{title}" }
                                }
                            } }
                            tbody {
                                for (source, s) in ledger.samples(seat) {
                                    tr {
                                        th { scope:"row", "{position(s)}" }
                                        td { "{source.label()}" }
                                        td { "{s.model}" }
                                        td { "{s.speed.label()}" }
                                        for n in [s.uncached, s.cached, s.written, s.output, s.reasoning] {
                                            td { "{number(n)}" }
                                        }
                                        td { "{number(tokens(s))}" }
                                        td { {s.estimated_micros.map_or_else(|| "Unpriced".into(), |m| dollars(m.into()))} }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::{Page, Timeline, tests::entry};
    use dominion_protocol::lobby::InferenceSpeed;

    #[test]
    fn retries_and_shared_game_lines_keep_each_seats_usage_once() {
        let mut timeline = Timeline::default();
        let mut first = entry(1, 1, 0, Kind::Game, "game/1", "Turn", false);
        first.activity.usage.samples.push(TokenUsage {
            model: "example".into(),
            speed: InferenceSpeed::Standard,
            turn: Some(1),
            player: Some(0),
            uncached: 20,
            cached: 900,
            written: 10,
            output: 70,
            reasoning: 50,
            estimated_micros: Some(25000),
        });
        let mut second = first.clone();
        second.sequence = 2;
        second.seat = 1;
        second.activity.usage.samples[0].estimated_micros = None;
        let mut end = entry(3, 3, 0, Kind::Status, "seat/end", "Seat finished", false);
        end.activity.usage.reported_micros = Some(30000);
        let mut retry = first.clone();
        retry.sequence = 4;
        retry.activity.attempt = "new-attempt".into();
        let mut analysis = first.clone();
        analysis.activity.kind = Kind::Evaluation;
        analysis.activity.usage.reported_micros = Some(5000);
        analysis.sequence = 5;
        let page = Page {
            entries: vec![first, second, end, retry, analysis],
            next: 5,
            more: false,
        };
        timeline.merge(page.clone());
        timeline.merge(page);
        assert_eq!(
            timeline.usage.totals(Some(0)).label(),
            "3,000 tokens · $0.060 reported + estimated"
        );
        assert_eq!(
            timeline.usage.totals(Some(1)).label(),
            "1,000 tokens · Unpriced"
        );
        assert_eq!(
            timeline.usage.totals(None).label(),
            "4,000 tokens · $0.060 reported + estimated · Some usage unpriced"
        );
    }
}
