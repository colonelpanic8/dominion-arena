//! Model usage in a finished game and across the games selected by Stats.
use crate::app::Route;
use crate::transcript::usage::{dollars, label, number};
use dioxus::prelude::*;
use dominion_protocol::lobby::PastGame;
use dominion_protocol::stats::UsageStats;
use dominion_protocol::transcript::{UsageTotals, usage_totals};

fn money(micros: Option<u64>, missing: u64) -> String {
    match micros {
        None => "—".into(),
        Some(m) if missing > 0 => format!("{} partial", dollars(m.into())),
        Some(m) => dollars(m.into()),
    }
}

fn cost(t: UsageTotals) -> String {
    t.cost()
        .map_or_else(|| "Unpriced".into(), |_| money(t.cost(), t.unpriced_tokens))
}

fn sources(t: UsageTotals) -> String {
    match (t.reported_micros, t.fallback_micros) {
        (Some(r), Some(f)) => format!(
            "{} reported · {} estimated",
            dollars(r.into()),
            dollars(f.into())
        ),
        (Some(_), None) => "Provider reports".into(),
        (None, Some(_)) => "Estimated at list prices".into(),
        (None, None) => "No matching prices".into(),
    }
}

fn hit(t: UsageTotals) -> String {
    if t.input() == 0 {
        return "—".into();
    }
    format!("{:.1}%", 100.0 * t.cached as f64 / t.input() as f64)
}

pub(super) fn short(t: UsageTotals) -> String {
    let n = t.tokens();
    let tokens = match n {
        1_000_000_000.. => format!("{:.1}B", n as f64 / 1e9),
        1_000_000.. => format!("{:.1}M", n as f64 / 1e6),
        1_000.. => format!("{:.1}k", n as f64 / 1e3),
        _ => n.to_string(),
    };
    let approx = if t.fallback_micros.is_some() {
        "≈"
    } else {
        ""
    };
    format!("{tokens} tokens · {approx}{}", cost(t))
}

#[component]
pub(super) fn GameUsage(game: PastGame) -> Element {
    let totals = usage_totals(&game.usage, None);
    let rows = game
        .usage
        .iter()
        .map(|r| {
            let name = game
                .players
                .iter()
                .find(|p| p.seat == r.seat)
                .map_or("Unknown", |p| &p.name);
            (
                format!(
                    "P{} · {name} · {} · {}",
                    r.seat + 1,
                    r.role.label(),
                    r.model
                ),
                1,
                r.totals,
            )
        })
        .collect();
    rsx! {
        details { class: "lb-usage",
            summary { "Model usage · {label(totals)} · {hit(totals)} cache hit" }
            div { class:"lb-usage-content",
                Breakdown { totals, games: 1, rows, aggregate:false }
                Link { to: Route::Transcript { id: game.id }, "View usage by turn in the full transcript" }
            }
        }
    }
}

#[component]
pub(super) fn UsageReport(usage: UsageStats, games: u32) -> Element {
    let covered = usage.all.games;
    if covered == 0 {
        return rsx! { p { class: "lb-note", "No public model usage was recorded for these games." } };
    }
    let mut rows: Vec<_> = usage
        .models
        .into_iter()
        .map(|(name, g)| (name, g.games, g.totals))
        .collect();
    rows.sort_by_key(|(_, _, t)| std::cmp::Reverse(t.tokens()));
    rsx! {
        section { class: "lb-usage-content",
            h3 { class:"lb-stats-heading", "Model usage "
                span { class:"lb-stats-heading-note", "Recorded in {covered} of {games} matching games" }
            }
            Breakdown { totals: usage.all.totals, games: covered, rows, aggregate:true }
        }
    }
}

fn average(t: UsageTotals, games: u32) -> String {
    if t.unpriced_tokens > 0 {
        return "—".into();
    }
    money(
        t.cost()
            .map(|m| m.saturating_add(u64::from(games) / 2) / u64::from(games)),
        0,
    )
}

#[component]
fn Breakdown(
    totals: UsageTotals,
    games: u32,
    rows: Vec<(String, u32, UsageTotals)>,
    aggregate: bool,
) -> Element {
    let t = totals;
    let categories = [
        ("Fresh input", t.uncached, "fresh"),
        ("Cache reads", t.cached, "read"),
        ("Cache writes", t.written, "write"),
        ("Output", t.output, "out"),
    ];
    let metrics = [
        (
            "Total tokens",
            number(t.tokens()),
            format!("{} in · {} out", number(t.input()), number(t.output)),
        ),
        (
            "Cache hit rate",
            hit(t),
            format!("{} of {} input tokens", number(t.cached), number(t.input())),
        ),
        ("Cost", cost(t), sources(t)),
        (
            "List price estimate",
            money(t.list_micros, t.unlisted_tokens),
            if t.unlisted_tokens > 0 {
                format!("{} tokens without rates", number(t.unlisted_tokens))
            } else {
                "All tokens with known rates".into()
            },
        ),
    ];
    rsx! {
        div { class:"lb-stats-kpis",
            for (name, value, sub) in metrics {
                div { class:"lb-stats-kpi",
                    span { class:"lb-stats-kpi-label", "{name}" }
                    span { class:"lb-stats-kpi-val", "{value}" }
                    span { class:"lb-stats-kpi-sub", "{sub}" }
                }
            }
        }
        if aggregate {
            div { class:"lb-usage-mean",
                "Per recorded game · {number(t.tokens() / u64::from(games))} tokens"
                if t.unpriced_tokens == 0 && t.cost().is_some() {
                    " · {average(t,games)}"
                }
            }
        }
        if t.tokens() > 0 {
            div { class:"lb-usage-mix", "aria-hidden":"true",
                for (_, n, kind) in categories {
                    span { class:"lb-usage-{kind}", style:"flex:{n} 1 0%" }
                }
            }
            div { class:"lb-usage-key",
                for (name, n, kind) in categories {
                    span { i { class:"lb-usage-{kind}" } "{name} · {number(n)}" }
                }
                span { "Reasoning · {number(t.reasoning)} of {number(t.output)} output" }
            }
        }
        if let Some(parts) = t.list_cost {
            div { class:"lb-usage-key",
                strong { "Estimated at list prices" }
                span { "Fresh {dollars(parts.fresh.into())}" }
                span { "Reads {dollars(parts.read.into())}" }
                span { "Writes {dollars(parts.write.into())}" }
                span { "Output {dollars(parts.output.into())}" }
            }
            p { class:"lb-usage-note",
                "Pricing all input as fresh would cost {dollars(parts.without_cache.into())} including output. "
                if parts.without_cache >= parts.total() {
                    "Estimated cache savings · {dollars((parts.without_cache - parts.total()).into())}"
                } else {
                    "Estimated extra cache cost · {dollars((parts.total() - parts.without_cache).into())}"
                }
                if t.unlisted_tokens > 0 { " (priced tokens only)" }
            }
        }
        div { class:"lb-usage-scroll",
            table { "aria-label": if aggregate { "Model usage by model" } else { "Model usage by seat and role" },
                thead { tr {
                    th { scope:"col", if aggregate { "Model" } else { "Seat · Role · Model" } }
                    if aggregate { th { scope:"col", "Games" } }
                    for title in ["Cost","Tokens","Cache hit","Input","Fresh","Read","Written","Output","Reasoning","Reported","Est. remainder","List estimate"] {
                        th { scope:"col", "{title}" }
                    }
                    if aggregate { th { scope:"col", "Tokens/game" } th { scope:"col", "Cost/game" } }
                } }
                tbody {
                    for (name, count, u) in rows {
                        tr {
                            th { scope:"row", "{name}" }
                            if aggregate { td { "{count}" } }
                            td { "{cost(u)}" }
                            td { "{number(u.tokens())}" }
                            td { "{hit(u)}" }
                            for n in [u.input(), u.uncached, u.cached, u.written, u.output, u.reasoning] {
                                td { "{number(n)}" }
                            }
                            td { "{money(u.reported_micros, 0)}" }
                            td { "{money(u.fallback_micros, u.unpriced_tokens)}" }
                            td { "{money(u.list_micros, u.unlisted_tokens)}" }
                            if aggregate {
                                td { "{number(u.tokens() / u64::from(count))}" }
                                td { "{average(u,count)}" }
                            }
                        }
                    }
                }
            }
        }
        p { class:"lb-usage-note",
            "Cost uses provider reports where available and current list prices for the rest. The list estimate separately prices all known models. Cache hit rate is the share of input tokens read from cache."
            if t.unpriced_tokens > 0 {
                " No price was available for {number(t.unpriced_tokens)} tokens."
            }
            if aggregate {
                " Averages include only games with public usage. A game can include several models."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_rate_counts_writes_as_input_and_partial_costs_have_no_average() {
        let mut t = UsageTotals {
            uncached: 10,
            cached: 60,
            written: 30,
            output: 900,
            fallback_micros: Some(20000),
            ..Default::default()
        };
        assert_eq!(hit(t), "60.0%");
        assert_eq!(hit(UsageTotals::default()), "—");
        assert_eq!(average(t, 2), "$0.010");
        t.unpriced_tokens = 10;
        assert_eq!(average(t, 2), "—");
        assert_eq!(short(t), "1.0k tokens · ≈$0.020 partial");
    }
}
