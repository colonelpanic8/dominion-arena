//! The Series tab: coached series, the one picked beside the list of them, and the form
//! that starts one. A series' contestants are the server's agents, known by their names.

use super::agent_picker::{AgentPicker, without};
use super::history::{KingdomCards, reason};
use super::who::SeatIcon;
use super::{Fieldset, LobbyFrame, OptionRow, Oval, Switch, Tab, clock, day, use_lobby};
use crate::api;
use crate::app::Route;
use dioxus::prelude::*;
use dominion_protocol::lobby::{
    AgentSelection, Clock, House, HouseModel, PlayedBy, SeatAgent, house_choice, house_display_name,
};
use dominion_protocol::series::{
    Coaching, Contestant, NewContestant, NewSeries, SeriesBoard, SeriesResult, SeriesRound,
    SeriesSettings, SeriesStage, SeriesSummary,
};
use futures_util::StreamExt;

/// What can play in a series but not coach.
const NOT_COACHES: [&str; 2] = ["Program", "T3 Code"];

/// Runs `fetch` now and again whenever any series changes.
pub(super) fn use_series<T: 'static, F: Future<Output = api::Result<T>> + 'static>(
    fetch: impl Fn() -> F + Clone + 'static,
) -> Signal<Option<api::Result<T>>> {
    let mut found = use_signal(|| None);
    use_future(move || {
        let fetch = fetch.clone();
        async move {
            found.set(Some(fetch().await));
            let (send, mut receive) = futures_channel::mpsc::unbounded();
            let changed = async {
                while receive.next().await.is_some() {
                    crate::platform::sleep(250).await;
                    while receive.try_recv().is_ok() {}
                    let now = fetch().await;
                    // What is shown stays while the server is away.
                    if now.is_ok() || !matches!(&*found.peek(), Some(Ok(_))) {
                        found.set(Some(now));
                    }
                }
            };
            let feed = api::watch_series(move |_| {
                let _ = send.unbounded_send(());
            });
            futures_util::future::join(feed, changed).await;
        }
    });
    found
}

/// Points as a person writes them: "3", "2½", "½".
pub fn points(p: f64) -> String {
    let whole = p.trunc() as u32;
    match (whole, p.fract() > 0.25) {
        (0, true) => "½".into(),
        (n, true) => format!("{n}½"),
        (n, false) => n.to_string(),
    }
}

/// Cards in the order they are drawn, runs of one card counted: "3 Copper, 2 Estate".
fn hand(cards: &[String]) -> String {
    let mut counted: Vec<(&str, usize)> = vec![];
    for card in cards {
        match counted.iter_mut().find(|(c, _)| c == card) {
            Some((_, n)) => *n += 1,
            None => counted.push((card, 1)),
        }
    }
    (counted.iter())
        .map(|(card, n)| match n {
            1 => card.to_string(),
            n => format!("{n} {card}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The two hands a chosen opening draws, and what is left of the deck.
pub fn opening(cards: &[String]) -> Vec<(&'static str, String)> {
    let (first, rest) = cards.split_at(cards.len().min(5));
    let (second, left) = rest.split_at(rest.len().min(5));
    [("Turn 1", first), ("Turn 2", second), ("Then", left)]
        .into_iter()
        .filter(|(_, cards)| !cards.is_empty())
        .map(|(when, cards)| (when, hand(cards)))
        .collect()
}

/// Where a series stands, in a few words.
pub fn stage(s: &SeriesSummary, names: &[String]) -> String {
    let round = s.round;
    match (s.stage, s.winner) {
        (SeriesStage::Pick, _) => format!("Round {round} · choosing kingdoms"),
        (SeriesStage::Respond, _) => format!("Round {round} · briefing"),
        (SeriesStage::Play, _) => format!("Round {round} · playing"),
        (SeriesStage::Cancelled, _) => "Cancelled".into(),
        (SeriesStage::Finished, None) => "Drawn".into(),
        (SeriesStage::Finished, Some(side)) => {
            let name = names.get(usize::from(side)).map_or("", String::as_str);
            format!("{name} won")
        }
    }
}

/// How a contestant is shown: its player's name, how it is coached and its player's mark.
#[derive(Clone, PartialEq)]
pub(super) struct Shown {
    pub name: String,
    pub coaching: String,
    pub played_by: PlayedBy,
}

impl Shown {
    pub fn of(models: &[HouseModel], c: &Contestant) -> Shown {
        let coaching = match &c.coach {
            None => "No coach".into(),
            Some(coach) if *coach == c.player => "Self-coached".into(),
            Some(coach) => format!("Coached by {}", house_display_name(models, coach)),
        };
        let agent = house_choice(models, &c.player).map_or_else(
            || SeatAgent {
                agent: c.player.clone(),
                ..SeatAgent::default()
            },
            |(m, choice)| SeatAgent::from_house(m, choice),
        );
        Shown {
            name: house_display_name(models, &c.player),
            coaching,
            played_by: PlayedBy::Agent(agent),
        }
    }

    fn sides(models: &[HouseModel], s: &SeriesSummary) -> Vec<Shown> {
        (s.contestants.iter())
            .map(|c| Shown::of(models, c))
            .collect()
    }
}

/// The two sides' names, told apart by their coaching where one agent plays both.
fn names(shown: &[Shown]) -> Vec<String> {
    let same = shown.windows(2).any(|w| w[0].name == w[1].name);
    (shown.iter())
        .map(|s| match same {
            true => format!("{} ({})", s.name, s.coaching.to_lowercase()),
            false => s.name.clone(),
        })
        .collect()
}

fn use_house() -> Memo<House> {
    let ctx = use_lobby();
    use_memo(move || {
        (ctx.lobby.read().as_ref())
            .map(|l| l.house.clone())
            .unwrap_or_default()
    })
}

#[component]
pub fn SeriesTab(#[props(default)] picked: Option<String>) -> Element {
    let list = use_series(api::series_list);
    let house = use_house();
    let models = house.read().models.clone();
    let shown = picked.clone();
    rsx! {
        LobbyFrame { tab: Tab::Series,
            div { class: "lb-history lb-series",
                div { class: "lb-history-side",
                    Fieldset { title: "Coached series", class: "lb-history-games",
                        if picked.is_some() {
                            Link { class: "lb-button lb-copper lb-series-new", to: Route::SeriesList {}, "New series" }
                        }
                        div { class: "lb-list lb-history-list",
                            match &*list.read() {
                                None => rsx! {},
                                Some(Err(e)) => rsx! { p { class: "lb-error", "{e.message}" } },
                                Some(Ok(l)) if l.series.is_empty() => rsx! {
                                    p { class: "lb-note", "No series yet." }
                                },
                                Some(Ok(l)) => rsx! {
                                    for s in l.series.iter() {
                                        SeriesLine {
                                            key: "{s.id}",
                                            series: s.clone(),
                                            models: models.clone(),
                                            on: shown.as_ref() == Some(&s.id),
                                        }
                                    }
                                },
                            }
                        }
                    }
                }
                if let Some(id) = picked {
                    for id in [id] {
                        SeriesSheet { key: "{id}", id, models: models.clone() }
                    }
                } else {
                    NewSeriesForm { house: house() }
                }
            }
        }
    }
}

#[component]
fn SeriesLine(series: SeriesSummary, models: Vec<HouseModel>, on: bool) -> Element {
    let sides = Shown::sides(&models, &series);
    let running = series.stage.running();
    let state = stage(&series, &names(&sides));
    let class = if on {
        "lb-series-line on"
    } else {
        "lb-series-line"
    };
    rsx! {
        Link { class, to: Route::Series { id: series.id.clone() }, "data-series": "{series.id}",
            for (i, side) in sides.iter().enumerate() {
                span { key: "{i}", class: if series.winner == Some(i as u8) { "lb-series-side won" } else { "lb-series-side" },
                    SeatIcon { played_by: side.played_by.clone() }
                    span { class: "lb-series-name", "{side.name}" }
                    span { class: "lb-caption", "{side.coaching}" }
                    span { class: "lb-series-points", "{points(series.score[i])}" }
                }
            }
            span { class: "lb-caption",
                if running {
                    span { class: "lb-series-dot", "aria-hidden": "true" }
                }
                "{state} · {day(series.created)} {clock(series.created)}"
            }
        }
    }
}

/// A series: its score, what its coaches are at, and its rounds, the latest first.
#[component]
fn SeriesSheet(id: String, models: Vec<HouseModel>) -> Element {
    let mut view = use_series({
        let id = id.clone();
        move || {
            let id = id.clone();
            async move { api::series(&id).await }
        }
    });
    let mut sure = use_signal(|| false);
    let mut error = use_signal(String::new);
    let view_now = view.read().clone();
    let v = match view_now {
        None => return rsx! { div { class: "lb-sheet" } },
        Some(Err(e)) => {
            return rsx! { div { class: "lb-sheet", p { class: "lb-error", "{e.message}" } } };
        }
        Some(Ok(v)) => v,
    };
    let s = &v.summary;
    let sides = Shown::sides(&models, s);
    let names = names(&sides);
    let running = s.stage.running();
    let state = stage(s, &names);
    let settings = &s.settings;
    let last = v.rounds.len();
    let act = {
        let id = id.clone();
        move |_| {
            if running && !sure() {
                sure.set(true);
                return;
            }
            sure.set(false);
            let id = id.clone();
            spawn(async move {
                match api::end_series(&id, running).await {
                    Ok(v) => {
                        error.set(String::new());
                        view.set(Some(Ok(v)));
                    }
                    Err(e) => error.set(e.message),
                }
            });
        }
    };
    // Only an admin may void: the server refuses its host.
    let admin = crate::account::use_account()
        .me
        .read()
        .as_ref()
        .is_some_and(|me| me.admin);
    let can_end =
        v.manage && (running || (s.stage == SeriesStage::Finished && s.voided.is_none() && admin));
    rsx! {
        div { class: "lb-sheet lb-series-sheet", "data-series": "{s.id}",
            div { class: "lb-sheet-meta",
                if running {
                    span { class: "lb-series-dot", "aria-hidden": "true" }
                }
                strong { "{state}" }
                if s.voided.is_some() {
                    span { class: "lb-venue voided", title: "Taken off the ratings", "Voided" }
                }
                span { "{settings.label()} · {settings.clock.label()}" }
                span {
                    "{day(s.created)} {clock(s.created)}"
                    if let Some(host) = &s.host { " · started by {host}" }
                }
            }
            div { class: "lb-series-score",
                for (i, side) in sides.iter().enumerate() {
                    div { key: "{i}", class: if s.winner == Some(i as u8) { "lb-series-contestant won" } else { "lb-series-contestant" },
                        SeatIcon { played_by: side.played_by.clone() }
                        div { class: "lb-series-who",
                            Link { to: Route::User { name: s.contestants[i].player.clone() }, "{side.name}" }
                            span { class: "lb-caption",
                                "{side.coaching}"
                                if let Some((before, after)) = s.rated.get(i) {
                                    " · {before.round()} → {after.round()}"
                                }
                            }
                            if let Some(c) = v.coaching.get(i) {
                                CoachState { coaching: c.clone(), now: v.now, stage: s.stage }
                            }
                        }
                        span { class: "lb-series-total", "{points(s.score[i])}" }
                    }
                }
            }
            if let Some(waiting) = &v.waiting {
                p { class: "lb-note", role: "status", "{waiting}" }
            }
            for (i, round) in v.rounds.iter().enumerate().rev() {
                Round {
                    key: "{i}",
                    number: i + 1,
                    round: round.clone(),
                    names: names.clone(),
                    current: running && i + 1 == last,
                }
            }
            div { class: "lb-sheet-actions",
                Link { class: "lb-button lb-copper", to: Route::Coaches { id: s.id.clone() }, "Coaches' transcript" }
                if can_end {
                    button { class: "lb-button lb-copper", "data-action": "end-series", onclick: act,
                        if !running { "Void series" } else if sure() { "Really cancel?" } else { "Cancel series" }
                    }
                }
                if !error().is_empty() {
                    p { class: "lb-error", role: "alert", "{error}" }
                }
            }
        }
    }
}

/// What a coach is at, its time counting down.
#[component]
fn CoachState(coaching: Coaching, now: u64, stage: SeriesStage) -> Element {
    let mut gone = use_signal(|| 0u64);
    use_effect(use_reactive!(|now| {
        let _ = now;
        gone.set(0);
    }));
    use_future(move || async move {
        loop {
            crate::platform::sleep(1000).await;
            gone += 1000;
        }
    });
    let left = (coaching.ends_at).map(|end| end.saturating_sub(now + gone()) / 1000);
    let at = match stage {
        SeriesStage::Pick => "Choosing a kingdom",
        _ => "Briefing its player",
    };
    rsx! {
        span { class: if coaching.warned { "lb-series-coach warned" } else { "lb-series-coach" },
            match (coaching.done, left) {
                (true, _) | (_, None) => "Coach done".to_string(),
                (_, Some(left)) if coaching.warned => {
                    format!("Last warning · {}:{:02}", left / 60, left % 60)
                }
                (_, Some(left)) => format!("{at} · {}:{:02}", left / 60, left % 60),
            }
        }
    }
}

#[component]
fn Round(number: usize, round: SeriesRound, names: Vec<String>, current: bool) -> Element {
    rsx! {
        section { class: "lb-series-round", "data-round": "{number}",
            h3 { "Round {number}" }
            if round.boards.is_empty() {
                p { class: "lb-caption",
                    if current { "Kingdoms show once both are chosen." } else { "Ended before its kingdoms were chosen." }
                }
            }
            div { class: "lb-series-boards",
                for b in round.boards.iter() {
                    Board { key: "{b.picker}", board: b.clone(), names: names.clone() }
                }
            }
            if round.notebooks.iter().any(|n| !n.trim().is_empty()) {
                details { class: "lb-series-notes",
                    summary { "Coaches' notebooks" }
                    for (i, text) in round.notebooks.iter().enumerate().filter(|(_, n)| !n.trim().is_empty()) {
                        Said { key: "{i}", what: names[i].clone(), text: text.clone() }
                    }
                }
            }
        }
    }
}

/// How a series game went, told by its sides' names.
fn result(g: &SeriesResult, names: &[String]) -> String {
    let side = |i: usize| names.get(i).map_or("", String::as_str);
    let mut out = match (g.points.as_slice(), g.vp.as_slice()) {
        ([a, b], [x, y]) if a > b => format!("{} won, {x} to {y}", side(0)),
        ([a, b], [x, y]) if a < b => format!("{} won, {y} to {x}", side(1)),
        (_, [x, _]) => format!("Tied, {x}"),
        _ => "Over".into(),
    };
    if !g.reason.is_empty() {
        out.push_str(&format!(" · {}", reason(&g.reason)));
    }
    if let Some(turns) = g.turns.iter().max().filter(|t| **t > 0) {
        out.push_str(&format!(", turn {turns}"));
    }
    out
}

#[component]
fn Board(board: SeriesBoard, names: Vec<String>) -> Element {
    let picker = names
        .get(usize::from(board.picker))
        .cloned()
        .unwrap_or_default();
    let said = |texts: &[Option<String>], what: &str| -> Vec<(String, String)> {
        (texts.iter().zip(&names))
            .filter_map(|(text, name)| {
                let text = text.as_ref().filter(|t| !t.trim().is_empty())?;
                Some((format!("{name}{what}"), text.clone()))
            })
            .collect()
    };
    let reasons = said(&board.reasons, "'s coach on the kingdom");
    let mut notes = said(&board.briefs, "'s brief");
    notes.extend(said(&board.debriefs, " afterwards"));
    rsx! {
        article { class: "lb-series-board",
            h4 { "{picker}'s kingdom" }
            p { class: "lb-caption",
                if board.dealt { "Dealt at random · " }
                "{picker} goes second"
            }
            KingdomCards {
                kingdom: board.kingdom.clone(),
                landscapes: board.landscapes.clone(),
                others: board.others.clone(),
            }
            for (card, with) in board.setup.iter() {
                p { key: "{card}", class: "lb-series-fact",
                    span { class: "lb-setup-label", "{card}" }
                    " {with.join(\", \")}"
                }
            }
            for (when, cards) in opening(&board.opening) {
                p { key: "{when}", class: "lb-series-fact", title: "The opening both players draw",
                    span { class: "lb-setup-label", "{when}" }
                    " {cards}"
                }
            }
            for (who, text) in reasons {
                Said { key: "{who}", what: who, text }
            }
            if let Some(g) = &board.game {
                p { class: "lb-series-result",
                    if g.running {
                        span { class: "lb-series-dot", "aria-hidden": "true" }
                        "Being played"
                    } else {
                        "{result(g, &names)}"
                    }
                }
                div { class: "lb-series-links",
                    if g.running {
                        Link { class: "lb-button lb-copper", to: Route::Game { id: g.id.clone() }, "Watch" }
                    } else {
                        Link { class: "lb-button lb-copper", to: Route::GameReplay { id: g.id.clone() }, "Replay" }
                    }
                    Link { class: "lb-button lb-copper", to: Route::Transcript { id: g.id.clone() }, "Agents" }
                }
            }
            if !notes.is_empty() {
                details { class: "lb-series-notes",
                    summary { "Briefs and debriefs" }
                    for (what, text) in notes {
                        Said { key: "{what}", what, text }
                    }
                }
            }
        }
    }
}

#[component]
fn Said(what: String, text: String) -> Element {
    rsx! {
        div { class: "lb-series-said",
            span { class: "lb-setup-label", "{what}" }
            p { "{text}" }
        }
    }
}

/// Who coaches a contestant, as the form has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Coach {
    Itself,
    Other,
    Nobody,
}

/// One side as the form has it.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    player: Option<AgentSelection>,
    coach: Coach,
    other: Option<AgentSelection>,
}

impl Entry {
    fn contestant(&self) -> Option<NewContestant> {
        Some(NewContestant {
            player: self.player.clone()?,
            coach: match self.coach {
                Coach::Other => Some(self.other.as_ref()?.name().to_string()),
                Coach::Itself | Coach::Nobody => None,
            },
            uncoached: self.coach == Coach::Nobody,
        })
    }
}

#[component]
fn NewSeriesForm(house: House) -> Element {
    let fresh = || Entry {
        player: None,
        coach: Coach::Itself,
        other: None,
    };
    let mut entries = use_signal(move || [fresh(), fresh()]);
    let mut settings = use_signal(SeriesSettings::default);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let nav = navigator();
    let sets = use_lobby().sets;
    let models = house.models.clone();
    let coaches: Vec<HouseModel> = (models.iter())
        .filter(|m| !NOT_COACHES.contains(&m.program.as_str()))
        .cloned()
        .collect();
    let new = {
        let [a, b] = &*entries.read();
        a.contestant().zip(b.contestant()).map(|(a, b)| NewSeries {
            contestants: vec![a, b],
            settings: settings(),
        })
    };
    let wrong = settings.read().check().err();
    let start = {
        let new = new.clone();
        move |_| {
            let Some(new) = new.clone() else { return };
            busy.set(true);
            error.set(String::new());
            spawn(async move {
                match api::new_series(&new).await {
                    Ok(v) => {
                        nav.push(Route::Series { id: v.summary.id });
                    }
                    Err(e) => error.set(e.message),
                }
                busy.set(false);
            });
        }
    };
    rsx! {
        Fieldset { title: "New series", class: "lb-history-main lb-series-form",
            p { class: "lb-note",
                "Two agents meet again and again, and their coaches choose the kingdoms. Each round is two games at once, one on each side's kingdom, where whoever chose it goes second. The coaches study how the series is going and brief their players."
            }
            if house.left.is_none() {
                p { class: "lb-note", "Log in with an account that may seat the server's agents to start one." }
            } else if models.is_empty() {
                p { class: "lb-note", "No agents are connected to play one." }
            } else {
                div { class: "lb-series-entries",
                    for i in 0..2usize {
                        EntryForm {
                            key: "{i}",
                            title: if i == 0 { "First contestant" } else { "Second contestant" },
                            entry: entries.read()[i].clone(),
                            models: models.clone(),
                            coaches: coaches.clone(),
                            onchange: move |e| entries.write()[i] = e,
                        }
                    }
                }
                NumberRow { label: "Games at least", value: settings.read().min_games, step: 2, onchange: move |n| settings.write().min_games = n }
                NumberRow { label: "Games at most", value: settings.read().max_games, step: 2, onchange: move |n| settings.write().max_games = n }
                NumberRow { label: "Win by", value: settings.read().win_by, step: 1, onchange: move |n| settings.write().win_by = n }
                NumberRow { label: "Seconds to choose a kingdom", value: settings.read().pick_seconds, step: 30, onchange: move |n| settings.write().pick_seconds = n }
                NumberRow { label: "Seconds to answer the other's", value: settings.read().respond_seconds, step: 30, onchange: move |n| settings.write().respond_seconds = n }
                NumberRow { label: "Seconds after the warning", value: settings.read().warning_seconds, step: 10, onchange: move |n| settings.write().warning_seconds = n }
                OptionRow { label: "Players' clock",
                    select {
                        class: "lb-input",
                        "aria-label": "Players' clock",
                        onchange: move |e| {
                            if let Some((_, c)) = Clock::PRESETS.iter().find(|(name, _)| *name == e.value()) {
                                settings.write().clock = *c;
                            }
                        },
                        for (name, c) in Clock::PRESETS {
                            option { key: "{name}", value: "{name}", selected: settings.read().clock == c, "{c.label()}" }
                        }
                    }
                }
                OptionRow { label: "Coaches may choose the opening draw",
                    Switch { on: settings.read().choose_opening, onclick: move |_| {
                        let on = settings.peek().choose_opening;
                        settings.write().choose_opening = !on;
                    } }
                }
                details { class: "lb-series-notes",
                    summary {
                        if settings.read().sets.is_empty() { "Kingdoms from every set" } else { "Kingdoms from {settings.read().sets.join(\", \")}" }
                    }
                    div { class: "lb-history-filters",
                        for set in sets() {
                            Oval {
                                key: "{set}",
                                active: settings.read().sets.contains(&set),
                                onclick: {
                                    let set = set.clone();
                                    move |_| {
                                        let mut s = settings.write();
                                        match s.sets.iter().position(|x| *x == set) {
                                            Some(at) => { s.sets.remove(at); }
                                            None => s.sets.push(set.clone()),
                                        }
                                    }
                                },
                                "{set}"
                            }
                        }
                    }
                }
                if let Some(e) = wrong.clone().or_else(|| Some(error()).filter(|e| !e.is_empty())) {
                    p { class: "lb-error", role: "alert", "{e}" }
                }
                button {
                    class: "lb-button lb-gold",
                    "data-action": "start-series",
                    disabled: new.is_none() || wrong.is_some() || busy(),
                    onclick: start,
                    if busy() { "Starting…" } else { "Start series" }
                }
            }
        }
    }
}

#[component]
fn EntryForm(
    title: String,
    entry: Entry,
    models: Vec<HouseModel>,
    coaches: Vec<HouseModel>,
    onchange: EventHandler<Entry>,
) -> Element {
    const COACHES: [(Coach, &str); 3] = [
        (Coach::Itself, "Coaches itself"),
        (Coach::Other, "Another agent"),
        (Coach::Nobody, "No coach"),
    ];
    let player = entry.player.clone();
    let others = without(
        &coaches,
        &(player.iter())
            .map(|p| p.name().to_string())
            .collect::<Vec<_>>(),
    );
    let changed = {
        let entry = entry.clone();
        move |change: &dyn Fn(&mut Entry)| {
            let mut entry = entry.clone();
            change(&mut entry);
            onchange.call(entry);
        }
    };
    let (on_player, on_coach, on_other) = (changed.clone(), changed.clone(), changed);
    rsx! {
        div { class: "lb-series-entry",
            h4 { "{title}" }
            div { class: "lb-series-agent",
                AgentPicker {
                    models,
                    value: player,
                    class: "lb-input",
                    action: "series-player",
                    title: "Who plays",
                    onpick: move |p: Option<AgentSelection>| on_player(&|e| e.player = p.clone()),
                }
            }
            div { class: "lb-history-filters", role: "group", "aria-label": "Coach",
                for (c, label) in COACHES {
                    Oval {
                        key: "{label}",
                        active: entry.coach == c,
                        onclick: {
                            let on_coach = on_coach.clone();
                            move |_| on_coach(&|e| e.coach = c)
                        },
                        "{label}"
                    }
                }
            }
            if entry.coach == Coach::Other {
                div { class: "lb-series-agent",
                    AgentPicker {
                        models: others,
                        value: entry.other.clone(),
                        class: "lb-input",
                        action: "series-coach",
                        title: "Who coaches it",
                        onpick: move |c: Option<AgentSelection>| on_other(&|e| e.other = c.clone()),
                    }
                }
            }
            if entry.coach == Coach::Nobody {
                p { class: "lb-caption", "Its kingdoms are dealt at random." }
            }
        }
    }
}

#[component]
fn NumberRow(label: String, value: u32, step: u32, onchange: EventHandler<u32>) -> Element {
    rsx! {
        OptionRow { label: label.clone(),
            input {
                class: "lb-rule-input",
                r#type: "number",
                min: "0",
                step: "{step}",
                "aria-label": "{label}",
                value: "{value}",
                onchange: move |e| {
                    if let Ok(n) = e.value().trim().parse() {
                        onchange.call(n);
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cards(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn points_and_openings_read_as_people_write_them() {
        assert_eq!([0.0, 0.5, 3.0, 2.5].map(points), ["0", "½", "3", "2½"]);
        let deck = cards(&[
            "Copper", "Copper", "Copper", "Estate", "Copper", "Copper", "Estate", "Copper",
            "Estate", "Copper",
        ]);
        assert_eq!(
            opening(&deck),
            [
                ("Turn 1", "4 Copper, Estate".to_string()),
                ("Turn 2", "3 Copper, 2 Estate".to_string()),
            ]
        );
    }

    #[test]
    fn a_result_is_told_from_its_winners_side() {
        let names = cards(&["Ada", "Sol"]);
        let mut g = SeriesResult {
            points: vec![0.0, 1.0],
            vp: vec![21, 34],
            turns: vec![15, 14],
            reason: "provinces-gone".into(),
            ..SeriesResult::default()
        };
        assert_eq!(
            result(&g, &names),
            "Sol won, 34 to 21 · Provinces gone, turn 15"
        );
        g.points = vec![0.5, 0.5];
        g.vp = vec![30, 30];
        assert!(result(&g, &names).starts_with("Tied, 30"));
    }
}
