use super::{Feed, Show};
use dioxus::prelude::*;
use dominion_protocol::lobby::model_id_label;
use dominion_protocol::transcript::{TokenUsage, UsageTotals, usage_totals};

fn tokens(s: &TokenUsage) -> u128 {
    u128::from(s.uncached) + u128::from(s.cached) + u128::from(s.written) + u128::from(s.output)
}

pub(crate) fn label(t: UsageTotals) -> String {
    let source = match (t.fallback_micros.is_some(), t.reported_micros.is_some()) {
        (false, false) => return format!("{} tokens · Unpriced", number(t.tokens())),
        (false, true) => "reported",
        (true, false) => "estimated",
        (true, true) => "reported + estimated",
    };
    let partial = if t.unpriced_tokens > 0 {
        " · Some usage unpriced"
    } else {
        ""
    };
    format!(
        "{} tokens · {} {source}{partial}",
        number(t.tokens()),
        dollars(t.cost().unwrap_or_default().into())
    )
}

pub(crate) fn number(n: impl Into<u128>) -> String {
    let mut s = n.into().to_string();
    for i in (1..s.len()).rev().skip(2).step_by(3) {
        s.insert(i, ',');
    }
    s
}

pub(crate) fn dollars(micros: u128) -> String {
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
    let rows = ledger.summaries();
    let total = usage_totals(&rows, selected);
    if total.tokens() == 0 && total.cost().is_none() {
        return rsx! {};
    }
    let seats: Vec<_> = super::agents(&timeline)
        .into_iter()
        .filter(|(seat, _)| selected.is_none_or(|s| s == *seat))
        .map(|(seat, name)| (seat, name, usage_totals(&rows, Some(seat))))
        .collect();
    rsx! {
        details { class:"panel transcript-usage",
            summary { "Model usage · {label(total)}" }
            p { "Usage through the last reported turn. Output includes reasoning. Turn estimates use current list prices. A provider’s reported cost takes precedence in totals." }
            for (seat, name, subtotal) in seats {
                h3 { style:"--seat: var(--seat-{seat % 6})",
                    span { class:"seat-dot" } "P{seat + 1} · {name}"
                    if subtotal.tokens() > 0 || subtotal.cost().is_some() { " · {label(subtotal)}" } else { " · No usage reported" }
                }
                if subtotal.tokens() > 0 || subtotal.cost().is_some() {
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
                                        td { title: "{s.model}", "{model_id_label(&s.model)}" }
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
    use dominion_protocol::transcript::TranscriptKind as Kind;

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
        let rows = timeline.usage.summaries();
        let totals = usage_totals(&rows, None);
        assert_eq!(totals.input(), 3720);
        assert_eq!(totals.output, 280);
        assert_eq!(totals.reasoning, 200);
        assert_eq!(totals.reported_micros, Some(35000));
        assert_eq!(totals.fallback_micros, Some(25000));
        assert_eq!(totals.list_micros, Some(75000));
        assert_eq!(totals.unpriced_tokens, 1000);
        assert_eq!(
            label(usage_totals(&rows, Some(0))),
            "3,000 tokens · $0.060 reported + estimated"
        );
        assert_eq!(
            label(usage_totals(&rows, Some(1))),
            "1,000 tokens · Unpriced"
        );
        assert_eq!(
            label(usage_totals(&rows, None)),
            "4,000 tokens · $0.060 reported + estimated · Some usage unpriced"
        );
    }
}
