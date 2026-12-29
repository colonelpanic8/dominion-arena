//! Compare filtered player histories, keeping an individual game visible beside the aggregates.
use super::{GlobalStats, Oval, PlayerComparisonRow as Row, Route, actions, fmt_num, fmt_pct_val};
use dioxus::prelude::*;
use dominion_protocol::stats::{
    ActionPattern::{self, *},
    ActionStat, StatsQuery, TurnActionPoint,
};
use std::rc::Rc;

const ORDER: [ActionPattern; 6] = [Low, Modest, BriefBurst, LateSurge, RepeatedHighs, Taper];
const MIN: u32 = 10;
const COLORS: [&str; 3] = ["var(--gold)", "var(--seat-0)", "var(--seat-2)"];

fn total(rows: &[ActionStat]) -> u32 {
    rows.iter().map(|r| r.games).sum()
}

fn count(rows: &[ActionStat], pattern: ActionPattern) -> u32 {
    rows.iter()
        .find(|r| r.pattern == pattern)
        .map_or(0, |r| r.games)
}

fn profile(rows: &[ActionStat]) -> (&'static str, String) {
    let n = total(rows);
    if n < MIN {
        return (
            "Unclassified",
            format!("Profile needs {MIN} recorded seats · {n} available"),
        );
    }
    let high = n - count(rows, Low) - count(rows, Modest);
    let reach = fmt_pct_val(f64::from(high) / f64::from(n));
    if high * 3 <= n {
        return (
            "Pragmatist",
            format!("Stays below six Actions in {} of {n} games.", n - high),
        );
    }
    if let Some(row) = rows
        .iter()
        .filter(|r| !matches!(r.pattern, Low | Modest))
        .max_by_key(|r| r.games)
        .filter(|r| r.games * 4 >= n)
    {
        let name = match row.pattern {
            LateSurge => "Closer",
            BriefBurst => "Opportunist",
            Taper => "Sprinter",
            _ => "Architect",
        };
        return (
            name,
            format!(
                "{} in {} of {n} games. Reaches six Actions in {reach}.",
                row.pattern.label(),
                row.games
            ),
        );
    }
    if high * 3 >= n * 2 {
        (
            "Architect",
            format!("Reaches six Actions in {high} of {n} games across several patterns."),
        )
    } else {
        (
            "All-rounder",
            format!(
                "Reaches six Actions in {high} of {n} games, with no single high-Action pattern in a quarter of games."
            ),
        )
    }
}

pub(super) fn identity(rows: &[ActionStat]) -> Element {
    let (name, why) = profile(rows);
    rsx! {
        div { class: "lb-style-id",
            strong { "{name}" }
            " {why}"
        }
    }
}

pub(super) fn strip(p: &Row) -> Element {
    if p.action_progress.is_empty() {
        return rsx! {
            span { "—" }
        };
    }
    let (name, why) = profile(&p.action_trajectories);
    let values = (1..=6)
        .map(|i| {
            p.action_progress
                .iter()
                .find(|v| v.index == i)
                .map(|v| v.median)
        })
        .collect::<Vec<_>>();
    let label = values
        .iter()
        .map(|v| fmt_num(*v, 1))
        .collect::<Vec<_>>()
        .join(" · ");
    rsx! {
        span {
            class: "lb-style-strip",
            title: "{why} Median Actions by sixth · {label}",
            "{name}"
            span {
                role: "img",
                "aria-label": "Median Actions by sixth · {label}",
                for v in values {
                    if let Some(x) = v {
                        i { style: "--heat: {8. + x.min(6.) * 15.}%" }
                    } else {
                        i {}
                    }
                }
            }
        }
    }
}

const BUCKETS: [&str; 5] = ["0–2", "3–5", "6–9", "10–14", "15+"];
fn chance(row: &[u32; 5], threshold: usize) -> f64 {
    f64::from(row[threshold..].iter().sum::<u32>()) / f64::from(row.iter().sum::<u32>().max(1))
}

#[component]
pub(super) fn Frequency(turns: Vec<[u32; 5]>, baseline: Vec<[u32; 5]>) -> Element {
    let mut threshold = use_signal(|| 2usize);
    let mut cursor = use_signal(|| None::<usize>);
    let Some(last) = turns.len().checked_sub(1) else {
        return rsx! {};
    };
    let at = cursor().unwrap_or(last.min(11)).min(last);
    let k = threshold();
    let labels = ["All", "3+", "6+", "10+", "15+"];
    let n = turns[at].iter().sum::<u32>();
    let step = turns.len().div_ceil(10);
    rsx! {
        div { class: "lb-curve",
            div { class: "lb-actions-head",
                h4 { "How often does the engine fire?" }
                div { class: "lb-multibutton",
                    for (i, label) in labels.iter().enumerate() {
                        Oval {
                            active: k == i,
                            onclick: move |_| threshold.set(i),
                            "{label}"
                        }
                    }
                }
            }
            p { class: "lb-actions-note",
                "Action counts on each own turn. Only seats still playing count. Brighter bands meet the selected threshold."
            }
            div { class: "lb-curve-plot lb-frequency",
                for tick in [0, 25, 50, 75, 100] {
                    div { class: "lb-curve-grid", style: "bottom: {tick}%",
                        span { "{tick}%" }
                    }
                }
                div { class: "lb-frequency-bars",
                    for (i, row) in turns.iter().enumerate() {
                        {
                            let all = row.iter().sum::<u32>();
                            let parts = BUCKETS
                                .iter()
                                .zip(row)
                                .map(|(l, v)| format!("{l} · {v}"))
                                .collect::<Vec<_>>()
                                .join(", ");
                            let hint = format!("Turn {} · {all} seats · {parts}", i + 1);
                            rsx! {
                                button {
                                    r#type: "button",
                                    title: "{hint}",
                                    "aria-label": "{hint}",
                                    "aria-pressed": at == i,
                                    onmouseenter: move |_| cursor.set(Some(i)),
                                    onfocus: move |_| cursor.set(Some(i)),
                                    onclick: move |_| cursor.set(Some(i)),
                                    for j in 0..5 {
                                        i {
                                            class: "lb-freq-{j}",
                                            class: if j < k { "outside" },
                                            style: "height: {100. * f64::from(row[j]) / f64::from(all.max(1))}%",
                                        }
                                    }
                                    if k > 0 {
                                        if let Some(other) = baseline.get(i) {
                                            b { style: "bottom:{100.*chance(other,k)}%" }
                                        }
                                    }
                                    if i % step == 0 {
                                        span { class: "lb-curve-tick", "{i+1}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "lb-curve-readout",
                strong { "Turn {at+1} · {n} seats" }
                if k > 0 {
                    strong { "{fmt_pct_val(chance(&turns[at],k))} at {labels[k]}" }
                    if let Some(other) = baseline.get(at) {
                        span { class: "lb-curve-field",
                            "Blue tick · field {fmt_pct_val(chance(other,k))}"
                        }
                    }
                }
            }
            div { class: "lb-freq-key",
                for (i, label) in BUCKETS.iter().enumerate() {
                    span { class: if i < k { "outside" },
                        i { class: "lb-freq-{i}" }
                        "{label} · {fmt_pct_val(f64::from(turns[at][i])/f64::from(n.max(1)))}"
                    }
                }
            }
        }
    }
}

fn id(row: &Row) -> String {
    format!(
        "{}/{}",
        row.user.name,
        row.agent
            .as_ref()
            .and_then(|a| a.model_key())
            .unwrap_or_default()
    )
}

fn label(row: &Row) -> String {
    match &row.agent {
        Some(a) => a.display_name(&row.user.name),
        None => row.user.name.clone(),
    }
}

fn defaults(rows: &[&Row]) -> Vec<String> {
    let mut picked = vec![];
    for group in [2, 1, 0] {
        if let Some(p) = rows
            .iter()
            .find(|p| (p.high_action_rate.unwrap_or_default() * 3.).min(2.) as i32 == group)
        {
            picked.push(id(p));
        }
    }
    for p in rows {
        if picked.len() == 3 {
            break;
        }
        let key = id(p);
        if !picked.contains(&key) {
            picked.push(key);
        }
    }
    picked
}

fn choose(mut selected: Vec<String>, slot: usize, key: String) -> Vec<String> {
    if let Some(old) = selected.iter().position(|v| *v == key) {
        if slot < selected.len() {
            selected.swap(slot, old);
        }
    } else if key.is_empty() {
        if slot < selected.len() {
            selected.remove(slot);
        }
    } else if slot >= selected.len() {
        selected.push(key);
    } else {
        selected[slot] = key;
    }
    selected
}

#[component]
pub(super) fn Playstyles(stats: Rc<GlobalStats>, query: StatsQuery) -> Element {
    let mut metric = use_signal(|| Measure::Actions);
    let mut picks = use_signal(|| None::<Vec<String>>);
    let mut upper = use_signal(|| false);
    let active = use_signal(|| (0usize, RepeatedHighs));
    let mut rows = stats
        .players
        .iter()
        .filter(|p| total(&p.action_trajectories) >= MIN)
        .collect::<Vec<_>>();
    rows.sort_by_key(|p| std::cmp::Reverse(total(&p.action_trajectories)));
    if rows.is_empty() {
        return rsx! {
            p { class: "lb-note",
                "Playstyle comparisons need 10 recorded seats for at least one player. Try broader filters."
            }
        };
    }
    let mut selected = picks().unwrap_or_default();
    selected.retain(|k| rows.iter().any(|p| id(p) == *k));
    if selected.is_empty() {
        selected = defaults(&rows);
    }
    let visible = selected
        .iter()
        .filter_map(|k| rows.iter().copied().find(|p| id(p) == *k))
        .collect::<Vec<_>>();
    let first = visible[0];
    let keys = selected.clone();
    let onpick = move |k: String| picks.set(Some(choose(keys.clone(), 0, k)));
    rsx! {
        div { class: "lb-stats-scroll",
            section { class: "lb-actions lb-styles",
                div { class: "lb-actions-head",
                    h4 { "Playstyle map" }
                    span { class: "lb-actions-note",
                        "{rows.len()} players & models · 10+ recorded seats"
                    }
                }
                {map(&rows, first, EventHandler::new(onpick))}
                div { class: "lb-style-selects",
                    for i in 0..(visible.len() + 1).min(rows.len()).min(3) {
                        {
                            let current = selected.clone();
                            let key = current.get(i).cloned().unwrap_or_default();
                            rsx! {
                                label { style: "--tone:{COLORS[i]}",
                                    span {
                                        if i == 0 {
                                            "Focus"
                                        } else {
                                            "Compare {i}"
                                        }
                                    }
                                    select {
                                        class: "lb-input",
                                        "aria-label": "Player {i+1}",
                                        onchange: move |e| picks.set(Some(choose(current.clone(), i, e.value()))),
                                        if i > 0 {
                                            option { value: "", selected: key.is_empty(), "None" }
                                        }
                                        for r in &rows {
                                            option {
                                                value: "{id(r)}",
                                                selected: id(r) == key,
                                                disabled: key.is_empty() && selected.contains(&id(r)),
                                                "{label(r)} ({total(&r.action_trajectories)})"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                {identity(&first.action_trajectories)}
                div { class: "lb-curve",
                    div { class: "lb-actions-head",
                        div { class: "lb-multibutton",
                            for mode in [Measure::Actions, Measure::Coins, Measure::Gains] {
                                Oval {
                                    active: metric() == mode,
                                    onclick: move |_| metric.set(mode),
                                    "{mode.label()}"
                                }
                            }
                        }
                        div { class: "lb-multibutton",
                            Oval {
                                active: !upper(),
                                onclick: move |_| upper.set(false),
                                "Median"
                            }
                            Oval {
                                active: upper(),
                                onclick: move |_| upper.set(true),
                                "75th percentile"
                            }
                        }
                    }
                    {curves(&visible, upper(), metric())}
                }
                h4 { "Game patterns" }
                p { class: "lb-actions-note",
                    "Choose a share to inspect one recorded game. Each row adds up to 100% before rounding."
                }
                {matrix(&visible, active, &query)}
                {fingerprint(&rows, &visible)}
                h4 { "{label(first)}" }
                Frequency {
                    turns: first.engine.turns.clone(),
                    baseline: stats.playstyle.engine.turns.clone(),
                }
                details { class: "lb-actions-note",
                    summary { "How profiles are assigned" }
                    "Filters apply throughout. A Pragmatist reaches six Actions in at most a third of games. Otherwise, if the most frequent high-Action pattern covers at least a quarter of all games, it sets the name. Repeated highs give Architect, late surge gives Closer, brief burst gives Opportunist and taper gives Sprinter. The remaining players are Architects if they reach six in at least two thirds of games, and All-rounders otherwise."
                }
                Link {
                    class: "lb-style-link",
                    to: Route::Stats {
                        vs: None,
                        vs_model: None,
                        player: Some(first.user.name.clone()),
                    },
                    "Full stats for {label(first)} →"
                }
            }
        }
    }
}

const STYLES: [(&str, &str); 6] = [
    ("Pragmatist", "var(--seat-0)"),
    ("All-rounder", "var(--seat-2)"),
    ("Architect", "var(--gold)"),
    ("Closer", "var(--seat-4)"),
    ("Opportunist", "var(--seat-1)"),
    ("Sprinter", "var(--seat-5)"),
];

fn map(rows: &[&Row], first: &Row, onpick: EventHandler<String>) -> Element {
    let points = rows
        .iter()
        .filter_map(|&p| Some((p, p.avg_first_province_turn?, p.median_peak_actions_turn?)))
        .collect::<Vec<_>>();
    if points.is_empty() {
        return rsx! {
            p { class: "lb-note", "No Province or Colony gains in this sample." }
        };
    }
    let low = points
        .iter()
        .map(|x| x.1)
        .fold(f64::INFINITY, f64::min)
        .floor();
    let high = points.iter().map(|x| x.1).fold(low + 1., f64::max).ceil();
    let top = actions::axis_max(points.iter().map(|p| p.2).fold(1., f64::max));
    let position = |turn: f64, peak: f64| (100. * (turn - low) / (high - low), 100. * peak / top);
    // Give the focus label first choice, then leave room around large samples.
    let mut labels = Vec::<(f64, f64)>::new();
    let mut named = Vec::new();
    for &(p, turn, peak) in points
        .iter()
        .filter(|r| std::ptr::eq(r.0, first))
        .chain(points.iter().filter(|r| !std::ptr::eq(r.0, first)))
    {
        let (x, y) = position(turn, peak);
        if labels
            .iter()
            .all(|(a, b)| (a - x).abs() > 21. || (b - y).abs() > 21.)
        {
            labels.push((x, y));
            named.push(id(p));
        }
    }
    let most = rows
        .iter()
        .map(|p| total(&p.action_trajectories))
        .max()
        .unwrap_or(1);
    rsx! {
        div { class: "lb-curve",
            div { class: "lb-actions-head",
                strong { "Median peak Actions" }
                span { class: "lb-actions-note", "Select a bubble to focus · size shows recorded seats" }
            }
            div { class: "lb-curve-plot lb-style-map",
                for i in 0..=4 {
                    div { class: "lb-curve-grid", style: "bottom:{i*25}%",
                        span { "{fmt_num(Some(top * f64::from(i)/4.),1)}" }
                    }
                    span { class: "lb-curve-tick", style: "left:{i*25}%",
                        "{fmt_num(Some(low+(high-low)*f64::from(i)/4.),1)}"
                    }
                }
                for &(p, turn, peak) in &points {
                    {
                        let key = id(p);
                        let show = named.contains(&key);
                        let (x, y) = position(turn, peak);
                        let offset = if x < 20. { 0 } else if x > 80. { 100 } else { 50 };
                        let focus = std::ptr::eq(p, first);
                        let n = total(&p.action_trajectories);
                        let name = profile(&p.action_trajectories).0;
                        let tone = STYLES.iter().find(|v| v.0 == name).unwrap().1;
                        let title = format!(
                            "{} · {name} · first gain T{turn:.1} · peak {peak:.1} · {n} seats",
                            label(p),
                        );
                        let size = 12. + 24. * (f64::from(n) / f64::from(most)).sqrt();
                        rsx! {
                            button {
                                r#type: "button",
                                class: "lb-style-dot",
                                title: "{title}",
                                "aria-label": "{title}",
                                "aria-pressed": focus,
                                style: "--tone:{tone};width:{size}px;left:{x}%;bottom:{y}%;--offset:-{offset}%",
                                onclick: move |_| onpick.call(key.clone()),
                                span { class: if show { "visible" }, "{label(p)}" }
                            }
                        }
                    }
                }
            }
            div { class: "lb-style-axis", "Average turn of first Province or Colony →" }
            div { class: "lb-freq-key",
                for (name, color) in STYLES {
                    if points.iter().any(|(p, _, _)| profile(&p.action_trajectories).0 == name) {
                        span {
                            i { style: "background:{color}" }
                            "{name}"
                        }
                    }
                }
            }
            p { class: "lb-actions-note",
                "{label(first)} · median peak {fmt_num(first.median_peak_actions_turn,1)} · average first gain {fmt_num(first.avg_first_province_turn,1)}. Only games gaining either card contribute to timing."
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Measure {
    Actions,
    Coins,
    Gains,
}
impl Measure {
    fn label(self) -> &'static str {
        match self {
            Self::Actions => "Actions per turn",
            Self::Coins => "Buy coins",
            Self::Gains => "Gains per turn",
        }
    }
    fn points(self, row: &Row) -> &[TurnActionPoint] {
        match self {
            Self::Actions => &row.action_progress,
            Self::Coins => &row.economy.coins,
            Self::Gains => &row.economy.gains,
        }
    }
}

fn curves(rows: &[&Row], upper: bool, metric: Measure) -> Element {
    if rows.iter().all(|r| metric.points(r).is_empty()) {
        return rsx! {
            p { class: "lb-actions-note", "No recorded turns for this measure." }
        };
    }
    let value = |p: &dominion_protocol::stats::TurnActionPoint| if upper { p.q3 } else { p.median };
    let top = actions::axis_max(
        rows.iter()
            .flat_map(|r| metric.points(r))
            .map(value)
            .fold(1., f64::max),
    );
    rsx! {
        div { class: "lb-curve-plot lb-style-curves",
            for i in 0..=4 {
                div { class: "lb-curve-grid", style: "bottom:{i*25}%",
                    span { "{fmt_num(Some(top*f64::from(i)/4.),1)}" }
                }
            }
            for i in 0..6 {
                span { class: "lb-curve-tick", style: "left:{i*20}%",
                    if i == 0 {
                        "Start"
                    } else if i == 5 {
                        "Finish"
                    } else {
                        "{i+1}"
                    }
                }
            }
            for (i, r) in rows.iter().enumerate() {
                div { class: "lb-style-line", style: "--tone:{COLORS[i]}",
                    svg {
                        view_box: "0 0 100 100",
                        preserve_aspect_ratio: "none",
                        "aria-hidden": "true",
                        for run in metric.points(r).chunk_by(|a, b| a.index + 1 == b.index) {
                            polyline {
                                class: "lb-curve-line",
                                points: run.iter()
                                    .map(|p| format!("{},{}", (p.index - 1) * 20, 100. - value(p) * 100. / top))
                                    .collect::<Vec<_>>()
                                    .join(" "),
                            }
                        }
                    }
                    for p in metric.points(r) {
                        i {
                            style: "left:{(p.index-1)*20}%;bottom:{value(p)*100./top}%",
                            title: "{label(r)} · stage {p.index} · {value(p):.2} · Q1 {p.q1:.2} · Q3 {p.q3:.2} · n={p.n}",
                        }
                    }
                }
            }
        }
        div { class: "lb-style-endpoints",
            for (i, r) in rows.iter().enumerate() {
                div { style: "--tone:{COLORS[i]}",
                    strong { "{label(r)}" }
                    span {
                        {
                            metric
                                .points(r)
                                .iter()
                                .map(|p| format!("{:.1}", value(p)))
                                .collect::<Vec<_>>()
                                .join(" · ")
                        }
                    }
                }
            }
        }
        p { class: "lb-actions-note",
            if metric == Measure::Coins {
                "Peak balance at Buy decisions. Missing decisions are skipped. "
            }
            "Each game contributes one average for each nonempty sixth, from start to finish."
        }
    }
}

fn matrix(
    rows: &[&Row],
    mut active: Signal<(usize, ActionPattern)>,
    query: &StatsQuery,
) -> Element {
    let (slot, pattern) = active();
    let current = rows.get(slot).copied().unwrap_or(rows[0]);
    let selected = current
        .action_trajectories
        .iter()
        .filter(|r| r.example.is_some())
        .max_by_key(|r| (r.pattern == pattern, r.games));
    rsx! {
        div { class: "lb-style-matrix",
            span { class: "lb-style-spacer" }
            for pat in ORDER {
                span { title: "{actions::description(pat)}", "{pat.label()}" }
            }
            for (i, p) in rows.iter().enumerate() {
                {
                    let n = total(&p.action_trajectories);
                    let name = profile(&p.action_trajectories).0;
                    rsx! {
                        div { class: "lb-style-who",
                            strong { "{label(p)}" }
                            small { "{name} · {n} games" }
                        }
                        for pat in ORDER {
                            {
                                let games = count(&p.action_trajectories, pat);
                                let pct = 100. * f64::from(games) / f64::from(n);
                                let hint = format!(
                                    "{} · {} · {games} of {n} · {}",
                                    label(p),
                                    pat.label(),
                                    actions::description(pat),
                                );
                                rsx! {
                                    button {
                                        r#type: "button",
                                        disabled: games == 0,
                                        "aria-pressed": std::ptr::eq(*p, current) && selected.is_some_and(|r| r.pattern == pat),
                                        title: "{hint}",
                                        "aria-label": "{hint}",
                                        style: "--tone:{COLORS[i]};--heat:{(pct*1.25+4.).min(65.)}%",
                                        onclick: move |_| active.set((i, pat)),
                                        if games == 0 {
                                            "—"
                                        } else if pct < 0.5 {
                                            "<1%"
                                        } else {
                                            "{pct:.0}%"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(row) = selected {
            if let Some(ex) = &row.example {
                {
                    let peak = ex.actions.iter().copied().max().unwrap_or_default();
                    let scale = peak.max(6);
                    let step = ex.actions.len().div_ceil(12).max(1);
                    rsx! {
                        div { class: "lb-curve",
                            div { class: "lb-actions-head",
                                h4 { "{label(current)} · {row.pattern.label()}" }
                                Link {
                                    class: "lb-style-link",
                                    to: Route::PatternHistory {
                                        pattern: row.pattern.key().into(),
                                        focus: Some(current.user.name.clone()),
                                        model: Some(
                                            current.agent.as_ref().and_then(|a| a.model_key()).unwrap_or_default(),
                                        ),
                                        boards: serde_json::to_string(query).ok(),
                                    },
                                    "Browse in History →"
                                }
                                if let Some(game) = &ex.replay {
                                    Link {
                                        class: "lb-style-link",
                                        to: Route::GameReplay {
                                            id: game.clone(),
                                        },
                                        "Watch replay →"
                                    }
                                }
                            }
                            p { class: "lb-actions-note",
                                "One of {row.games} games · peak {peak} Actions"
                                if let Some(t) = ex.first_province_turn {
                                    span { class: "lb-style-green", " ◆ First Province or Colony T{t}" }
                                }
                            }
                            div {
                                class: "lb-curve-plot lb-style-example",
                                role: "img",
                                "aria-label": "Actions by turn {ex.actions:?}",
                                div {
                                    class: "lb-curve-grid",
                                    style: "bottom:{600. / f64::from(scale)}%",
                                    span { "6" }
                                }
                                div { class: "lb-frequency-bars",
                                    for (i, &v) in ex.actions.iter().enumerate() {
                                        div { title: "Turn {i+1} · {v} Actions",
                                            i {
                                                class: if v >= 6 { "high" },
                                                style: "height:{100.*f64::from(v)/f64::from(scale)}%",
                                            }
                                            if ex.first_province_turn == Some(i as u32 + 1) {
                                                b {}
                                            }
                                            if i % step == 0 {
                                                span { class: "lb-curve-tick", "{i+1}" }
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
    }
}

const METRICS: [&str; 7] = [
    "Reaches 6+",
    "Peak · P90",
    "Sustained",
    "Trashed / game",
    "Early greening",
    "Silver + Gold / game",
    "Pattern diversity",
];

fn values(p: &Row) -> [Option<f64>; 7] {
    let rows = &p.action_trajectories;
    let n = f64::from(total(rows));
    // Probability that two independently drawn patterns differ.
    let diversity = 1.
        - rows
            .iter()
            .map(|r| (f64::from(r.games) / n).powi(2))
            .sum::<f64>();
    [
        p.high_action_rate,
        Some(p.engine.peak_p90),
        Some(f64::from(p.engine.sustained) / n),
        p.trashed_per_game,
        p.avg_first_province_turn.map(|v| -v),
        p.silver_gold_per_game,
        Some(diversity),
    ]
}

fn percentile(v: f64, peers: impl Iterator<Item = f64>) -> f64 {
    let mut below = 0.;
    let mut n = 0.;
    for x in peers {
        n += 1.;
        below += if x < v {
            1.
        } else if x == v {
            0.5
        } else {
            0.
        };
    }
    below / n
}

fn fingerprint(rows: &[&Row], visible: &[&Row]) -> Element {
    let peers = rows.iter().map(|p| values(p)).collect::<Vec<_>>();
    rsx! {
        h4 { "Playstyle fingerprint" }
        p { class: "lb-actions-note",
            "Bar length shows percentile among {rows.len()} players and models. The center tick marks the 50th percentile. Numbers show actual values."
        }
        div { class: "lb-style-fingerprint", style: "--columns:{visible.len()}",
            span {}
            for (i, r) in visible.iter().enumerate() {
                strong { style: "color:{COLORS[i]}", "{label(r)}" }
            }
            for (m, name) in METRICS.iter().enumerate() {
                span { "{name}" }
                for (i, p) in visible.iter().enumerate() {
                    if let Some(v) = values(p)[m] {
                        {
                            let rank = percentile(v, peers.iter().filter_map(|r| r[m])) * 100.;
                            let value = match m {
                                0 | 2 | 6 => fmt_pct_val(v),
                                4 => format!("T{:.1}", -v),
                                _ => format!("{v:.1}"),
                            };
                            let title = format!("{} · {name} · {value} · percentile {rank:.0}", label(p));
                            rsx! {
                                div { title: "{title}", role: "img", "aria-label": "{title}",
                                    "{value}"
                                    span { class: "lb-action-bar",
                                        i { style: "width:{rank}%;background:{COLORS[i]}" }
                                        b { style: "left:50%" }
                                    }
                                }
                            }
                        }
                    } else {
                        span { "—" }
                    }
                }
            }
        }
        p { class: "lb-actions-note",
            "Peak P90 is the 90th percentile of game peaks. Sustained means at least three 6+ turns, including surges and tapers. Earlier first Province or Colony ranks higher. Diversity is the chance that two independent draws from the pattern mix differ."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_requires_evidence_and_uses_the_dominant_high_pattern() {
        let cases = |low, repeat, surge, burst| {
            [
                (Low, low),
                (RepeatedHighs, repeat),
                (LateSurge, surge),
                (BriefBurst, burst),
            ]
            .map(|(pattern, games)| ActionStat {
                pattern,
                games,
                example: None,
                roles: vec![],
                win_rate: None,
            })
        };
        assert_eq!(profile(&cases(0, 9, 0, 0)).0, "Unclassified");
        assert_eq!(profile(&cases(20, 10, 0, 0)).0, "Pragmatist");
        assert_eq!(profile(&cases(10, 7, 2, 1)).0, "Architect");
        assert_eq!(profile(&cases(10, 2, 6, 2)).0, "Closer");
        assert_eq!(profile(&cases(10, 3, 4, 3)).0, "All-rounder");
    }

    #[test]
    fn focusing_a_comparison_swaps_slots_and_removing_it_keeps_the_focus() {
        let picks = vec!["a".to_string(), "b".into(), "c".into()];
        let swapped = choose(picks, 0, "c".into());
        assert_eq!(swapped, ["c", "b", "a"]);
        assert_eq!(choose(swapped, 1, String::new()), ["c", "a"]);
    }

    #[test]
    fn percentile_splits_ties_and_thresholds_are_cumulative() {
        assert_eq!(percentile(3., [1., 3., 3., 4.].into_iter()), 0.5);
        assert_eq!(chance(&[1, 3, 2, 3, 1], 2), 0.6);
        assert_eq!(chance(&[1, 3, 2, 3, 1], 4), 0.1);
    }

    #[test]
    fn playstyle_map_displays_versioned_model_names_on_dots() {
        use dioxus::dioxus_core::Mutation;
        use dominion_protocol::lobby::{SeatAgent, UserKind, UserRef};

        let make_row = |account: &str,
                        program: &str,
                        model: &str,
                        name: Option<&str>,
                        effort: Option<&str>,
                        turn: f64,
                        peak: f64| Row {
            user: UserRef {
                name: account.into(),
                kind: UserKind::Bot,
                rating: None,
                pools: vec![],
                owner: None,
                avatar: None,
            },
            agent: Some(SeatAgent {
                agent: account.into(),
                program: Some(program.into()),
                model: Some(model.into()),
                name: name.map(Into::into),
                effort: effort.map(Into::into),
                ..Default::default()
            }),
            rating: None,
            games: 12,
            wins: 6,
            losses: 6,
            ties: 0,
            win_rate: 0.5,
            three_pile_rate: None,
            avg_turns: None,
            avg_vp_diff: None,
            detailed_games: 12,
            kingdom_bought_per_game: None,
            silver_gold_per_game: None,
            actions_bought_per_game: None,
            trashed_per_game: None,
            actions_played_per_turn: None,
            median_actions_played_per_turn: None,
            high_action_rate: Some(0.8),
            action_progress: vec![],
            engine: Default::default(),
            economy: Default::default(),
            action_trajectories: vec![ActionStat {
                pattern: RepeatedHighs,
                games: 12,
                example: None,
                roles: vec![],
                win_rate: None,
            }],
            avg_peak_actions_turn: Some(peak),
            median_peak_actions_turn: Some(peak),
            max_peak_actions_turn: Some(peak as u32),
            avg_first_province_turn: Some(turn),
        };

        let rows = vec![
            make_row(
                "Astra High",
                "OpenAI",
                "gpt-6.2-astra",
                Some("GPT-6.2-Astra"),
                Some("high"),
                10.0,
                8.0,
            ),
            make_row(
                "Opus High",
                "Claude Code",
                "claude-opus-5-5",
                Some("Opus 5.5"),
                Some("high"),
                12.0,
                10.0,
            ),
            make_row(
                "Gemini Helium High",
                "Antigravity",
                "gemini-helium-high",
                Some("Gemini Helium"),
                None,
                14.0,
                6.0,
            ),
            make_row(
                "Opus Coached High",
                "Claude Code",
                "claude-opus-5-5",
                None,
                Some("high"),
                16.0,
                11.0,
            ),
        ];

        assert_eq!(label(&rows[0]), "GPT-6.2-Astra High");
        assert_eq!(label(&rows[1]), "Opus 5.5 High");
        assert_eq!(label(&rows[2]), "Helium High");
        assert_eq!(label(&rows[3]), "Opus 5.5 High · Coached");

        let mut dom = VirtualDom::new_with_props(
            |rows: Vec<Row>| {
                let refs: Vec<&Row> = rows.iter().collect();
                map(&refs, refs[0], EventHandler::new(|_| {}))
            },
            rows,
        );
        let text = dom
            .rebuild_to_vec()
            .edits
            .into_iter()
            .filter_map(|m| match m {
                Mutation::CreateTextNode { value, .. } => Some(value),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(text.contains("GPT-6.2-Astra High"), "{text}");
        assert!(text.contains("Opus 5.5 High"), "{text}");
        assert!(text.contains("Helium High"), "{text}");
        assert!(text.contains("Opus 5.5 High · Coached"), "{text}");
        assert!(!text.contains("| Astra High |"), "{text}");
        assert!(!text.contains("| Opus High |"), "{text}");
        assert!(!text.contains("Gemini Helium"), "{text}");
    }
}
