//! Model usage in a finished game and across the games selected by Stats.
use crate::app::Route;
use crate::transcript::usage::{dollars, label, number};
use dioxus::prelude::*;
use dominion_protocol::lobby::{PastGame, model_id_label};
use dominion_protocol::stats::UsageStats;
use dominion_protocol::transcript::{SeatUsage, UsageRole, UsageTotals, usage_totals};
use std::collections::BTreeMap;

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

fn compact_tokens(n: u64) -> String {
    match n {
        1_000_000_000.. => format!("{:.1}B", n as f64 / 1e9),
        1_000_000.. => format!("{:.1}M", n as f64 / 1e6),
        1_000.. => format!("{:.1}k", n as f64 / 1e3),
        _ => n.to_string(),
    }
}

fn approx_prefix(t: UsageTotals) -> &'static str {
    if t.fallback_micros.is_some() {
        "≈"
    } else {
        ""
    }
}

pub(super) fn compact(t: UsageTotals) -> String {
    format!(
        "{} · {}{}",
        compact_tokens(t.tokens()),
        approx_prefix(t),
        cost(t)
    )
}

#[cfg(test)]
fn short(t: UsageTotals) -> String {
    format!(
        "{} tokens · {}{}",
        compact_tokens(t.tokens()),
        approx_prefix(t),
        cost(t)
    )
}

/// Usage for one seat in a game, grouped by model (merging roles that share a model).
pub(super) fn seat_models(usage: &[SeatUsage], seat: u8) -> Vec<(String, UsageTotals)> {
    let mut by_model: BTreeMap<&str, (bool, UsageTotals)> = BTreeMap::new();
    for row in usage.iter().filter(|r| r.seat == seat) {
        let entry = by_model.entry(row.model.as_str()).or_default();
        entry.0 |= row.role == UsageRole::Player;
        entry.1.merge(row.totals);
    }
    let mut out: Vec<_> = by_model
        .into_iter()
        .map(|(model, (player, totals))| (player, model.to_owned(), totals))
        .collect();
    out.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.2.tokens().cmp(&a.2.tokens()))
            .then_with(|| a.1.cmp(&b.1))
    });
    out.into_iter()
        .map(|(_, m, t)| (model_id_label(&m), t))
        .collect()
}

fn game_summary(game: &PastGame) -> String {
    let mut groups = Vec::new();
    for p in &game.players {
        let models = seat_models(&game.usage, p.seat);
        if !models.is_empty() {
            groups.push((p.seat, p.display_name(game.venue), models));
        }
    }
    let total_groups: usize = groups.iter().map(|(_, _, m)| m.len()).sum();
    if total_groups <= 1 {
        let totals = usage_totals(&game.usage, None);
        return format!(
            "Model usage · {} · {} cache hit",
            label(totals),
            hit(totals)
        );
    }
    let mut parts = Vec::with_capacity(total_groups);
    for (seat, name, models) in groups {
        let multi = models.len() > 1;
        for (model, totals) in models {
            if multi {
                parts.push(format!(
                    "P{} {name} ({model}): {}",
                    seat + 1,
                    compact(totals)
                ));
            } else {
                parts.push(format!("P{} {name}: {}", seat + 1, compact(totals)));
            }
        }
    }
    format!("Model usage · {}", parts.join(" · "))
}

pub(super) fn report_summary(usage: &UsageStats) -> String {
    if usage.models.len() == 1
        && let Some((model, group)) = usage.models.iter().next()
    {
        let model = model_id_label(model);
        let avg = average(group.totals, group.games);
        if avg != "—" {
            return format!(
                "Model usage · {model}: {avg}/game · {}",
                label(group.totals)
            );
        }
        return format!("Model usage · {model} · {}", label(group.totals));
    }
    let mut rows: Vec<_> = usage.models.iter().collect();
    rows.sort_by_key(|(_, g)| std::cmp::Reverse(g.totals.tokens()));
    let parts: Vec<_> = rows
        .into_iter()
        .map(|(model, g)| {
            let model = model_id_label(model);
            let avg = average(g.totals, g.games);
            if avg != "—" {
                format!("{model}: {avg}/game")
            } else {
                format!("{model}: {}", compact(g.totals))
            }
        })
        .collect();
    if parts.is_empty() {
        format!("Model usage · {}", label(usage.all.totals))
    } else {
        format!("Model usage · {}", parts.join(" · "))
    }
}

#[component]
pub(super) fn GameUsage(game: PastGame) -> Element {
    let totals = usage_totals(&game.usage, None);
    let summary_text = game_summary(&game);
    let rows = game
        .usage
        .iter()
        .map(|r| {
            let name = game
                .players
                .iter()
                .find(|p| p.seat == r.seat)
                .map_or_else(|| "Unknown".to_string(), |p| p.display_name(game.venue));
            (
                format!(
                    "P{} · {name} · {} · {}",
                    r.seat + 1,
                    r.role.label(),
                    model_id_label(&r.model)
                ),
                1,
                r.totals,
            )
        })
        .collect();
    rsx! {
        details { class: "lb-usage",
            summary { "{summary_text}" }
            div { class:"lb-usage-content",
                Breakdown { totals, rows, aggregate:false }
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
    let batching: Vec<(String, String)> = (usage.models.iter())
        .filter(|(_, g)| !g.batching.is_empty())
        .map(|(name, g)| (model_id_label(name), g.batching.summary()))
        .collect();
    let mut rows: Vec<_> = usage
        .models
        .into_iter()
        .map(|(name, g)| (model_id_label(&name), g.games, g.totals))
        .collect();
    rows.sort_by_key(|(_, _, t)| std::cmp::Reverse(t.tokens()));
    rsx! {
        section { class: "lb-usage-content",
            h3 { class:"lb-stats-heading", "Model usage "
                span { class:"lb-stats-heading-note", "Recorded in {covered} of {games} matching games" }
            }
            Breakdown { totals: usage.all.totals, rows, aggregate:true }
            if !batching.is_empty() {
                h3 { class:"lb-stats-heading", "Batched steps" }
                for (i, (model, line)) in batching.into_iter().enumerate() {
                    p { class: "lb-note", key: "{i}", strong { "{model}" } " · {line}" }
                }
            }
        }
    }
}

fn average(t: UsageTotals, games: u32) -> String {
    if games == 0 || t.unpriced_tokens > 0 {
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
    rows: Vec<(String, u32, UsageTotals)>,
    aggregate: bool,
) -> Element {
    let t = totals;
    let multi = rows.len() > 1;
    let single_games = (aggregate && rows.len() == 1)
        .then(|| rows[0].1)
        .filter(|&g| g > 0);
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
        ("Total cost", cost(t), sources(t)),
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
        div { class:"lb-usage-scroll",
            table { "aria-label": if aggregate { "Model usage by model" } else { "Model usage by seat and role" },
                thead { tr {
                    th { scope:"col", if aggregate { "Model" } else { "Seat · Role · Model" } }
                    if aggregate {
                        th { scope:"col", title: "Seats played by this model in matching games with public usage", "Games" }
                        th { scope:"col", "Cost/game" }
                        th { scope:"col", "Tokens/game" }
                    }
                    for title in ["Cost","Tokens","Cache hit","Input","Fresh","Read","Written","Output","Reasoning","Reported","Est. remainder","List estimate"] {
                        th { scope:"col", "{title}" }
                    }
                } }
                tbody {
                    for (name, count, u) in rows {
                        tr {
                            th { scope:"row", "{name}" }
                            if aggregate {
                                td { "{count}" }
                                td { "{average(u, count)}" }
                                td { "{number(u.tokens() / u64::from(count.max(1)))}" }
                            }
                            td { "{cost(u)}" }
                            td { "{number(u.tokens())}" }
                            td { "{hit(u)}" }
                            for n in [u.input(), u.uncached, u.cached, u.written, u.output, u.reasoning] {
                                td { "{number(n)}" }
                            }
                            td { "{money(u.reported_micros, 0)}" }
                            td { "{money(u.fallback_micros, u.unpriced_tokens)}" }
                            td { "{money(u.list_micros, u.unlisted_tokens)}" }
                        }
                    }
                }
            }
        }
        if multi {
            h4 { class:"lb-usage-subhead",
                if aggregate { "Combined across all models" } else { "Combined game totals" }
            }
        }
        div { class:"lb-stats-kpis",
            for (name, value, sub) in metrics {
                div { class:"lb-stats-kpi",
                    span { class:"lb-stats-kpi-label", "{name}" }
                    span { class:"lb-stats-kpi-val", "{value}" }
                    span { class:"lb-stats-kpi-sub", "{sub}" }
                }
            }
        }
        if let Some(games) = single_games {
            div { class:"lb-usage-mean",
                "Per recorded game · {number(t.tokens() / u64::from(games))} tokens"
                if t.unpriced_tokens == 0 && t.cost().is_some() {
                    " · {average(t, games)}"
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
        p { class:"lb-usage-note",
            "Cost uses provider reports where available and current list prices for the rest. The list estimate separately prices all known models. Cache hit rate is the share of input tokens read from cache."
            if t.unpriced_tokens > 0 {
                " No price was available for {number(t.unpriced_tokens)} tokens."
            }
            if aggregate {
                " Averages are per model per game (each seat a model plays counts once) across games with public usage."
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
        assert_eq!(compact(t), "1.0k · ≈$0.020 partial");
    }

    #[test]
    fn seat_models_separates_seats_and_models_but_merges_roles_on_one_model() {
        let row = |seat, role, model: &str, output, micros| SeatUsage {
            seat,
            role,
            batching: Default::default(),
            model: model.into(),
            totals: UsageTotals {
                output,
                reported_micros: Some(micros),
                ..Default::default()
            },
        };
        let usage = vec![
            row(0, UsageRole::Player, "opus", 1000, 50_000),
            row(0, UsageRole::Analyst, "opus", 200, 10_000),
            row(0, UsageRole::Aside, "haiku", 500, 1_000),
            row(1, UsageRole::Player, "gpt-5.4", 800, 20_000),
        ];
        let seat0 = seat_models(&usage, 0);
        assert_eq!(seat0.len(), 2);
        assert_eq!(seat0[0].0, "opus");
        assert_eq!(seat0[0].1.tokens(), 1200);
        assert_eq!(seat0[0].1.cost(), Some(60_000));
        assert_eq!(seat0[1].0, "haiku");
        assert_eq!(seat0[1].1.tokens(), 500);
        assert_eq!(seat0[1].1.cost(), Some(1_000));

        let seat1 = seat_models(&usage, 1);
        assert_eq!(seat1.len(), 1);
        assert_eq!(seat1[0].0, "GPT-5.4");
        assert_eq!(seat1[0].1.cost(), Some(20_000));
        assert!(seat_models(&usage, 2).is_empty());
    }
}
