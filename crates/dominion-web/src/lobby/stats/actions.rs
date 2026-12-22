//! Own-turn Action curves, seat patterns and two-player races.
use super::{Oval, Route, fmt_num, fmt_pct, ratio};
use dioxus::prelude::*;
use dominion_protocol::stats::{
    ActionExample,
    ActionPattern::{self, *},
    ActionStat, Economy, GreeningTiming, PlaystyleStats, TurnActionPoint as Point,
};
use std::fmt::Write;

fn sample(rows: &[ActionStat]) -> u32 {
    rows.iter().map(|r| r.games).sum()
}

pub(super) fn overview(style: &PlaystyleStats, field: Option<&PlaystyleStats>) -> Element {
    let n = sample(&style.action_trajectories);
    let Some(max) = style.max_peak_actions_turn else {
        return rsx! {};
    };
    let stats = [
        (
            "Median / turn",
            fmt_num(style.median_actions_played_per_turn, 1),
        ),
        ("Mean / turn", fmt_num(style.actions_played_per_turn, 2)),
        ("Median peak", fmt_num(style.median_peak_actions_turn, 1)),
        ("Mean peak", fmt_num(style.avg_peak_actions_turn, 1)),
        ("Highest turn", max.to_string()),
        ("Reached 6+", fmt_pct(style.high_action_rate())),
    ];
    let matchups = &style.action_matchups;
    rsx! {
        section { class: "lb-actions",
            div { class: "lb-actions-head",
                h4 { "Actions over the game" }
                span { class: "lb-actions-note", "{n} recorded seats · own turns, including replays" }
            }
            dl { class: "lb-actions-stats",
                for (label, value) in stats {
                    div { dt { "{label}" } dd { "{value}" } }
                }
            }
            if field.is_some() {
                {super::profiles::identity(&style.action_trajectories)}
            }
            Curve {
                progress: style.action_progress.clone(), turns: style.action_turns.clone(),
                field_progress: field.map(|f| f.action_progress.clone()).unwrap_or_default(),
                field_turns: field.map(|f| f.action_turns.clone()).unwrap_or_default(),
                minimum: 10.max(n.div_ceil(5)),
            }
            if style.economy.observed_turns > 0 {
                Output {
                    economy: style.economy.clone(),
                    field: field.map(|p| p.economy.clone()).unwrap_or_default(),
                }
            }
            if !style.engine.turns.is_empty() {
                super::profiles::Frequency { turns: style.engine.turns.clone(), baseline: field.map(|p| p.engine.turns.clone()).unwrap_or_default() }
            }
            {greening(style.greening_timing, field.map(|f| f.greening_timing))}
            h4 { "Action patterns" }
            p { class: "lb-actions-note",
                "Each seat gets the first pattern it matches. A peak is the most Actions played in one turn."
            }
            {breakdown(&style.action_trajectories, field.map(|f| f.action_trajectories.as_slice()), false)}
            if !matchups.is_empty() {
                div { class: "lb-actions-head",
                    h4 { "Race to six Actions" }
                    span { class: "lb-actions-note", "{sample(matchups)} two-player games" }
                }
                p { class: "lb-actions-note",
                    "Compare the first turn each player plays six or more Actions. Indented rows split results by seat."
                }
                {breakdown(matchups, None, true)}
            }
            p { class: "lb-actions-note", "Tied winners split credit. Win rates with fewer than 10 observations are muted." }
        }
    }
}

fn greening(sample: GreeningTiming, field: Option<GreeningTiming>) -> Element {
    let n = sample.total();
    if n == 0 {
        return rsx! {};
    }
    let other = field.unwrap_or_default();
    let bins = [
        ("Before six", sample.before, other.before),
        ("Same turn", sample.same_turn, other.same_turn),
        ("After six", sample.after, other.after),
        (
            "Never reached six",
            sample.never_reached_six,
            other.never_reached_six,
        ),
    ];
    rsx! {
        h4 { "First Province or Colony" }
        p { class: "lb-actions-note",
            "When did the first gain come relative to the first six-Action turn? Includes the {n} seats that gained either card."
        }
        div { class: "lb-green-timing",
            for (label, count, base) in bins {
                div {
                    span { "{label}" }
                    strong { "{fmt_pct(ratio(count,n))}" }
                    {bar(f64::from(count)/f64::from(n), ratio(base,other.total()))}
                    small {
                        "{count} of {n}"
                        if other.total() > 0 { " · field {fmt_pct(ratio(base,other.total()))}" }
                    }
                }
            }
        }
    }
}

fn y(value: f64, max: f64) -> f64 {
    100. * (1. - value / max)
}

fn x(index: u32, count: u32) -> f64 {
    (f64::from(index) - 0.5) * 100. / f64::from(count)
}

// Leave gaps for empty sixths in very short games.
fn lines(points: &[Point], count: u32, max: f64, field: bool) -> Element {
    let mut band = String::new();
    let mut line = String::new();
    for run in points.chunk_by(|a, b| a.index + 1 == b.index) {
        for (i, pt) in run.iter().enumerate() {
            let cmd = if i == 0 { "M" } else { "L" };
            let x = x(pt.index, count);
            let _ = write!(line, "{cmd}{x:.3} {:.3}", y(pt.median, max));
            let _ = write!(band, "{cmd}{x:.3} {:.3}", y(pt.q3, max));
        }
        for pt in run.iter().rev() {
            let _ = write!(band, "L{:.3} {:.3}", x(pt.index, count), y(pt.q1, max));
        }
        band.push('Z');
        if let [pt] = run {
            let center = x(pt.index, count);
            let _ = write!(line, "M{} {}h2", center - 1., y(pt.median, max));
            let _ = write!(
                band,
                "M{} {}h2V{}h-2Z",
                center - 1.,
                y(pt.q3, max),
                y(pt.q1, max)
            );
        }
    }
    rsx! {
        if !field { path { class: "lb-curve-band", d: band } }
        path { class: if field { "lb-curve-line lb-curve-field" } else { "lb-curve-line" }, d: line }
    }
}

fn readout(p: &Point) -> String {
    format!(
        "{:.2} · Q1 {:.2} · Q3 {:.2} · n={}",
        p.median, p.q1, p.q3, p.n
    )
}

pub(super) fn axis_max(value: f64) -> f64 {
    let value = value.max(1.);
    let unit = 10f64.powf((value / 4.).log10().floor());
    let step = [1., 2., 2.5, 5., 10.]
        .into_iter()
        .map(|s| s * unit)
        .find(|s| s * 4. >= value)
        .unwrap_or(10. * unit);
    4. * step
}

#[component]
fn Output(economy: Economy, field: Economy) -> Element {
    let mut money = use_signal(|| false);
    let coins = money() && !economy.coins.is_empty();
    let e = &economy;
    let (progress, turns, base, base_turns, minimum) = if coins {
        (
            &e.coins,
            &e.coins_by_turn,
            &field.coins,
            &field.coins_by_turn,
            e.coin_cutoff,
        )
    } else {
        (
            &e.gains,
            &e.gains_by_turn,
            &field.gains,
            &field.gains_by_turn,
            e.gain_cutoff,
        )
    };
    let stats = if coins {
        [
            ("First $5+", fmt_num(e.first_money[0], 1)),
            ("First $8+", fmt_num(e.first_money[1], 1)),
            ("First $16+", fmt_num(e.first_money[2], 1)),
            ("$8+ turns", fmt_pct(e.eight_rate)),
            ("Green − $8", fmt_num(e.green_delay, 1)),
            ("Buy turns", e.coin_turns.to_string()),
        ]
    } else {
        [
            ("Gains / turn", fmt_num(e.gains_per_turn, 2)),
            ("3+ gains", fmt_pct(e.gain_rates[0])),
            ("5+ gains", fmt_pct(e.gain_rates[1])),
            ("8+ gains", fmt_pct(e.gain_rates[2])),
            ("Non-buy share", fmt_pct(e.non_buy_share)),
            ("Net / turn", fmt_num(e.net_per_turn, 2)),
        ]
    };
    rsx! {
        div { class: "lb-actions-head",
            h4 { "Turn output" }
            div { class: "lb-multibutton",
                Oval { active: !coins, onclick: move |_| money.set(false), "Cards gained" }
                if e.coin_turns > 0 {
                    Oval { active: coins, onclick: move |_| money.set(true), "Buy coins" }
                }
            }
        }
        dl { class: "lb-actions-stats",
            for (label, value) in stats {
                div {
                    dt { "{label}" }
                    dd { "{value}" }
                }
            }
        }
        p { class: "lb-actions-note",
            if coins {
                "Peak balance at a Buy decision on {e.coin_turns} of {e.observed_turns} turns. Firsts show the mean turn of each seat’s first crossing, among seats that reached it. Green − $8 is the average gap to the first Province or Colony for seats reaching both."
            } else {
                "All gains on {e.observed_turns} own turns. Thresholds show shares of turns. Where recorded, {fmt_num(e.supply_per_turn,2)} gains per turn came from the Supply. Net includes trashing and returns."
            }
        }
        Curve {
            measure: if coins { "Coins" } else { "Gains" },
            progress: progress.clone(),
            turns: turns.clone(),
            field_progress: base.clone(),
            field_turns: base_turns.clone(),
            minimum,
        }
    }
}

#[component]
fn Curve(
    #[props(default = "Actions".into())] measure: String,
    progress: Vec<Point>,
    turns: Vec<Point>,
    field_progress: Vec<Point>,
    field_turns: Vec<Point>,
    minimum: u32,
) -> Element {
    let mut raw = use_signal(|| false);
    let mut selected = use_signal(|| None::<u32>);
    let by_turn = raw() && !turns.is_empty();
    let (series, baseline) = if by_turn {
        (&turns, &field_turns)
    } else {
        (&progress, &field_progress)
    };
    let Some(last) = series.last() else {
        return rsx! {};
    };
    let count = if by_turn { last.index } else { 6 };
    let baseline = &baseline[..baseline.partition_point(|p| p.index <= count)];
    let max = axis_max(
        series
            .iter()
            .map(|p| p.q3)
            .chain(baseline.iter().map(|p| p.median))
            .fold(0., f64::max),
    );
    let label = |index| {
        if by_turn {
            format!("Turn {index}")
        } else {
            format!("Interval {index} of 6")
        }
    };
    let active = series
        .iter()
        .find(|p| Some(p.index) == selected())
        .unwrap_or(last);
    let width = 100. / f64::from(count);
    let step = count.div_ceil(6);
    rsx! {
        div { class: "lb-curve",
            div { class: "lb-actions-head",
                div { class: "lb-curve-key",
                    span { class: "median", "Median" }
                    span { class: "band", "Middle 50%" }
                    if !baseline.is_empty() { span { class: "lb-curve-field", "Field median" } }
                }
                div { class: "lb-multibutton",
                    Oval { active: !by_turn, onclick: move |_| { raw.set(false); selected.set(None); }, "Game progress" }
                    if !turns.is_empty() {
                        Oval { active: by_turn, onclick: move |_| { raw.set(true); selected.set(None); }, "Turn number" }
                    }
                }
            }
            div { class: "lb-curve-plot", role: "group", "aria-label": "{measure} per own turn",
                for i in 0..=4 {
                    div { class: "lb-curve-grid", style: "bottom: {i * 25}%",
                        span { "{max * f64::from(i) / 4.}" }
                    }
                }
                svg { view_box: "0 0 100 100", preserve_aspect_ratio: "none", "aria-hidden": "true",
                    {lines(series, count, max, false)}
                    {lines(baseline, count, max, true)}
                }
                for p in series {
                    {
                        let index = p.index;
                        let base = baseline.iter().find(|b| b.index == index);
                        let mut hint = format!("{} · median {}", label(index), readout(p));
                        if let Some(b) = base { let _ = write!(hint, " · field {}", readout(b)); }
                        rsx! {
                            button { key: "{index}", r#type: "button",
                                class: "lb-curve-hit", class: if index == active.index { "active" },
                                style: "left: {x(index,count) - width/2.}%; width: {width}%; --point: {y(p.median,max)}%",
                                title: "{hint}", "aria-label": "{hint}", "aria-pressed": "{index == active.index}",
                                onmouseenter: move |_| selected.set(Some(index)),
                                onfocus: move |_| selected.set(Some(index)),
                                onclick: move |_| selected.set(Some(index)),
                            }
                        }
                    }
                }
                for i in 1..=count {
                    if (i - 1) % step == 0 {
                        span { class: "lb-curve-tick", style: "left: {x(i,count)}%",
                            if by_turn { "T{i}" } else { "{i}/6" }
                        }
                    }
                }
            }
            div { class: "lb-curve-readout",
                strong { "{label(active.index)}" }
                span { "Median {readout(active)}" }
                if let Some(b) = baseline.iter().find(|p| p.index == active.index) {
                    span { class: "lb-curve-field", "Field {readout(b)}" }
                }
            }
            p { class: "lb-actions-note",
                if by_turn {
                    "Only seats still playing count. The curve stops below {minimum} seats (at least 10 and 20% of the sample)."
                } else {
                    "Each point uses one average per seat for that sixth of the game. Empty intervals are skipped."
                    if turns.is_empty() { " Turn numbers need at least 10 seats." }
                }
            }
        }
    }
}

pub(super) fn description(pattern: ActionPattern) -> &'static str {
    match pattern {
        Low => "Peak of 0–2",
        Modest => "Peak of 3–5",
        Taper => "Earlier peak, then a drop in the final three turns",
        LateSurge => "Final three turns peak at twice the earlier peak or more",
        RepeatedHighs => "At least three turns of 6+",
        BriefBurst => "One or two turns of 6+",
        LowActionMirror => "Neither reaches six",
        Asymmetric => "Only one reaches six",
        ParallelBuildup => "Same turn or one turn apart",
        StaggeredBuildup => "Two or more turns apart",
        _ => "",
    }
}

fn example(ex: &ActionExample) -> Element {
    let peak = ex.actions.iter().copied().max().unwrap_or(0);
    let n = ex.actions.len();
    let mut path = String::new();
    let scale = f64::from(peak.max(1));
    for (i, &v) in ex.actions.iter().enumerate() {
        let h = y(f64::from(v), scale);
        if i == 0 {
            let _ = write!(path, "M0 {h}");
        }
        let _ = write!(path, "V{h}h1");
    }
    let green = ex.first_province_turn.filter(|&t| t > 0 && t as usize <= n);
    let timing = green
        .map(|t| format!(" · first Province/Colony T{t}"))
        .unwrap_or_default();
    let title = format!(
        "{} · {n} turns · peak {peak}{timing} · Actions {:?}",
        ex.player, ex.actions
    );
    let spark = rsx! {
        span { class: "lb-action-example", title: "{title}", role: "img", "aria-label": "{title}",
            svg { view_box: "0 0 {n} 100", preserve_aspect_ratio: "none", "aria-hidden": "true",
                path { class: "lb-curve-line", d: path }
            }
            if let Some(t) = green {
                i { style: "left: {x(t,n as u32)}%; top: {y(f64::from(ex.actions[t as usize - 1]),scale)}%" }
            }
        }
    };
    if let Some(id) = &ex.replay {
        rsx! { Link { class: "lb-example-link", to: Route::GameReplay { id: id.clone() }, "aria-label": "Replay {title}", {spark} } }
    } else {
        spark
    }
}

fn bar(value: f64, marker: Option<f64>) -> Element {
    rsx! {
        span { class: "lb-action-bar", "aria-hidden": "true",
            i { style: "width: {100. * value}%" }
            if let Some(v) = marker { b { style: "left: {100. * v}%" } }
        }
    }
}

pub(super) fn comparison(player: Option<f64>, field: Option<f64>) -> Element {
    let (Some(p), Some(f)) = (player, field) else {
        return rsx! {};
    };
    let max = p.max(f);
    if max == 0. {
        return rsx! {};
    }
    bar(p / max, Some(f / max))
}

fn breakdown(rows: &[ActionStat], field: Option<&[ActionStat]>, matchup: bool) -> Element {
    let total = sample(rows);
    let baseline = field.unwrap_or_default();
    let field_total = sample(baseline);
    let global = matchup && rows.iter().all(|r| r.win_rate.is_none());
    rsx! {
        div { class: "lb-action-table", class: if matchup { "matchups" },
            div { class: "lb-action-row headings",
                span { if matchup { "Matchup" } else { "Pattern" } }
                if !matchup { span { "Example" } }
                span { if matchup { "Games" } else { "Seats" } }
                span { "Share" }
                span { "Win rate" }
            }
            for row in rows.iter().flat_map(|r| std::iter::once(r).chain(&r.roles)) {
                {
                    let role = matches!(row.pattern, OnlyHigh | OnlyLow | Earlier | Later);
                    let share = ratio(row.games, total);
                    let reference = baseline.iter().find(|b| b.pattern == row.pattern).and_then(|b| ratio(b.games, field_total));
                    let hint = reference.map(|s| format!("Field share {}", fmt_pct(Some(s)))).unwrap_or_default();
                    rsx! {
                        div { class: "lb-action-row", class: if role { "role" },
                            span { class: "lb-pattern",
                                "{row.pattern.label()}"
                                if !role { small { "{description(row.pattern)}" } }
                            }
                            if !matchup { span { if let Some(ex) = &row.example { {example(ex)} } } }
                            span { "{row.games}" }
                            span { class: "lb-action-value", title: "{hint}",
                                if role && global { "—" } else {
                                    {bar(share.unwrap_or_default(), reference)}
                                    "{fmt_pct(share)}"
                                }
                            }
                            span { class: "lb-action-value wins", class: if row.games < 10 { "sparse" },
                                if let Some(rate) = row.win_rate { {bar(rate, None)} }
                                "{fmt_pct(row.win_rate)}"
                            }
                        }
                    }
                }
            }
        }
        if !matchup {
            p { class: "lb-actions-note",
                "Each example shows one game scaled to its own peak. A green diamond marks the first Province or Colony."
                if rows.iter().any(|r| r.example.as_ref().is_some_and(|ex| ex.replay.is_some())) { " Select a linked example to replay it." }
                if field_total > 0 { " Blue ticks show field share." }
            }
            details { class: "lb-actions-note",
                summary { "How the patterns are assigned" }
                "Above five Actions, Taper and Late surge require at least six turns. For Taper, the earlier peak must beat the final three turns’ peak. The best earlier three-turn median must be at least four, and the final three-turn median at most half of it. Late surge compares the same two peaks. Remaining seats split by how often they reach six."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::dioxus_core::Mutation;

    #[test]
    fn sparse_progress_aligns_field_by_interval_not_position() {
        let mut dom = VirtualDom::new(|| {
            let point = |index, n, median| Point {
                index,
                n,
                median,
                q1: 0.,
                q3: median,
            };
            rsx! {
                Curve {
                    progress: vec![point(6, 1, 2.)],
                    turns: vec![],
                    field_progress: vec![point(1, 20, 0.), point(6, 18, 4.)],
                    field_turns: vec![],
                    minimum: 10,
                }
            }
        });
        let text = dom
            .rebuild_to_vec()
            .edits
            .into_iter()
            .filter_map(|m| match m {
                Mutation::CreateTextNode { value, .. } => Some(value),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("Interval 6 of 6"), "{text}");
        assert!(
            text.contains("Median 2.00 · Q1 0.00 · Q3 2.00 · n=1"),
            "{text}"
        );
        assert!(
            text.contains("Field 4.00 · Q1 0.00 · Q3 4.00 · n=18"),
            "{text}"
        );
    }
}
