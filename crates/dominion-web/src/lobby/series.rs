//! Coach’s Pick. Head-to-head series and round robins share a contestant picker.

use super::agent_picker::{AgentPicker, without};
use super::history::PaneTabs;
use super::who::SeatIcon;
use super::{Fieldset, LobbyFrame, OptionRow, Oval, Switch, Tab, clock, day, use_lobby};
use crate::api;
use crate::app::Route;
use dioxus::prelude::*;
use dominion_protocol::lobby::{
    AgentSelection, Clock, House, HouseModel, PlayedBy, SeatAgent, house_choice, house_display_name,
};
use dominion_protocol::round_robin::{
    MAX_CONTESTANTS, MIN_CONTESTANTS, NewRoundRobin, RoundRobinSettings,
};
use dominion_protocol::series::{
    Contestant, NewContestant, NewSeries, SeriesSettings, SeriesStage, SeriesSummary,
};
use futures_util::StreamExt;

mod page;
mod round_robin;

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
        (SeriesStage::Pick, _) => format!("Round {round}, choosing kingdoms"),
        (SeriesStage::Respond, _) => format!("Round {round}, briefing"),
        (SeriesStage::Play, _) => format!("Round {round}, playing"),
        (SeriesStage::Cancelled, _) => "Cancelled".into(),
        (SeriesStage::Finished, None) => "Drawn".into(),
        (SeriesStage::Finished, Some(side)) => {
            let name = names.get(usize::from(side)).map_or("", String::as_str);
            format!("{name} won")
        }
    }
}

/// Whose coaches are at work while games are played.
fn at_work(names: &[String], studying: &[usize]) -> Option<String> {
    let who: Vec<&str> = (studying.iter())
        .filter_map(|&i| names.get(i).map(String::as_str))
        .collect();
    match who.as_slice() {
        [] => None,
        [one] => Some(format!("{one}’s coach is watching and planning ahead.")),
        [rest @ .., last] => Some(format!(
            "Coaches watching and planning ahead: {} and {last}.",
            rest.join(", ")
        )),
    }
}

/// How a contestant is shown: its player's name, how it is coached and its player's mark.
#[derive(Clone, PartialEq)]
pub(super) struct Shown {
    pub name: String,
    pub coaching: String,
    /// Its coach's name.
    pub coach: Option<String>,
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
            coach: (c.coach.as_ref()).map(|coach| house_display_name(models, coach)),
            played_by: PlayedBy::Agent(agent),
        }
    }

    fn sides(models: &[HouseModel], s: &SeriesSummary) -> Vec<Shown> {
        (s.contestants.iter())
            .map(|c| Shown::of(models, c))
            .collect()
    }
}

/// Distinguish different coaches using the same player.
fn names(shown: &[Shown]) -> Vec<String> {
    (shown.iter())
        .map(|s| {
            if shown.iter().filter(|other| other.name == s.name).count() > 1 {
                format!("{} ({})", s.name, s.coaching)
            } else {
                s.name.clone()
            }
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
pub fn SeriesTab(
    #[props(default)] picked: Option<String>,
    #[props(default)] round_robins: bool,
) -> Element {
    let nav = navigator();
    let house = use_house();
    let models = house.read().models.clone();
    rsx! {
        LobbyFrame { tab: Tab::Series,
            if let Some(id) = picked {
                for id in [id] {
                    if round_robins {
                        round_robin::Page { key: "{id}", id, models: models.clone() }
                    } else {
                        page::SeriesPage { key: "{id}", id, models: models.clone() }
                    }
                }
            } else {
                div { class: "lb-history lb-series",
                    div { class: "lb-history-side",
                        Fieldset { title: "Coach’s Pick", class: "lb-history-games",
                            PaneTabs {
                                tabs: vec!["Head-to-head".into(), "Round robin".into()],
                                on: usize::from(round_robins),
                                onpick: move |i| {
                                    if i != usize::from(round_robins) {
                                        nav.push(if i == 1 { Route::RoundRobins {} } else { Route::SeriesList {} });
                                    }
                                },
                            }
                            if round_robins {
                                round_robin::Lines { models: models.clone() }
                            } else {
                                SeriesLines { models: models.clone() }
                            }
                        }
                    }
                    NewSeriesForm { key: "{round_robins}", house: house(), round_robin: round_robins }
                }
            }
        }
    }
}

#[component]
fn SeriesLines(models: Vec<HouseModel>) -> Element {
    let list = use_series(api::standalone_series);
    rsx! {
        div { class: "lb-list lb-history-list",
            match &*list.read() {
                None => rsx! {},
                Some(Err(e)) => rsx! { p { class: "lb-error", "{e.message}" } },
                Some(Ok(l)) if l.series.is_empty() => rsx! {
                    p { class: "lb-note", "No head-to-head series yet." }
                },
                Some(Ok(l)) => rsx! {
                    for s in l.series.iter() {
                        SeriesLine { key: "{s.id}", series: s.clone(), models: models.clone() }
                    }
                },
            }
        }
    }
}

#[component]
fn SeriesLine(series: SeriesSummary, models: Vec<HouseModel>) -> Element {
    let sides = Shown::sides(&models, &series);
    let running = series.stage.running();
    let state = stage(&series, &names(&sides));
    rsx! {
        Link { class: "lb-series-line", to: Route::Series { id: series.id.clone() }, "data-series": "{series.id}",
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
                "{state}, {day(series.created)} {clock(series.created)}"
            }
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

fn duplicate(entries: &[NewContestant]) -> Option<String> {
    let mut teams = std::collections::HashMap::new();
    for (i, entry) in entries.iter().enumerate() {
        let name = entry.player.name();
        let coach = (!entry.uncoached).then_some(entry.coach.as_deref().unwrap_or(name));
        if let Some(j) = teams.insert((name, coach), i) {
            return Some(format!(
                "Contestants {} and {} need different players or coaches.",
                j + 1,
                i + 1
            ));
        }
    }
    None
}

fn fresh() -> Entry {
    Entry {
        player: None,
        coach: Coach::Itself,
        other: None,
    }
}

#[component]
fn NewSeriesForm(house: House, round_robin: bool) -> Element {
    let mut entries = use_signal(move || vec![fresh(); if round_robin { 4 } else { 2 }]);
    let mut settings = use_signal(move || {
        if round_robin {
            RoundRobinSettings::default().series()
        } else {
            SeriesSettings::default()
        }
    });
    let mut scouting = use_signal(|| RoundRobinSettings::default().scout_seconds);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let nav = navigator();
    let sets = use_lobby().sets;
    let models = house.models.clone();
    let coaches: Vec<HouseModel> = (models.iter())
        .filter(|m| !NOT_COACHES.contains(&m.program.as_str()))
        .cloned()
        .collect();
    let count = entries.read().len();
    let contestants = entries
        .read()
        .iter()
        .map(Entry::contestant)
        .collect::<Option<Vec<_>>>();
    let s = settings();
    let event_settings = RoundRobinSettings {
        games_per_meeting: s.min_games,
        scout_seconds: scouting(),
        pick_seconds: s.pick_seconds,
        respond_seconds: s.respond_seconds,
        warning_seconds: s.warning_seconds,
        clock: s.clock,
        sets: s.sets.clone(),
        choose_opening: s.choose_opening,
        downtime: s.downtime,
    };
    let games = u64::from(s.min_games) * (count * (count - 1) / 2) as u64;
    let wrong = if round_robin {
        event_settings.check()
    } else {
        s.check()
    }
    .err()
    .or_else(|| contestants.as_deref().and_then(duplicate))
    .or_else(|| {
        house
            .left
            .filter(|&left| round_robin && games * 2 > u64::from(left))
            .map(|left| {
                format!(
                    "This round robin needs {} agent seats. You have {left} left today.",
                    games * 2
                )
            })
    });
    let disabled = contestants.is_none() || wrong.is_some() || busy();
    let start = move |_| {
        let Some(contestants) = contestants.clone() else {
            return;
        };
        if disabled || busy() {
            return;
        }
        busy.set(true);
        error.set(String::new());
        let settings = s.clone();
        let event_settings = event_settings.clone();
        spawn(async move {
            let route = if round_robin {
                api::new_round_robin(&NewRoundRobin {
                    contestants,
                    settings: event_settings,
                })
                .await
                .map(|v| Route::RoundRobin { id: v.summary.id })
            } else {
                api::new_series(&NewSeries {
                    contestants,
                    settings,
                })
                .await
                .map(|v| Route::Series { id: v.summary.id })
            };
            match route {
                Ok(route) => {
                    nav.push(route);
                }
                Err(e) => error.set(e.message),
            }
            busy.set(false);
        });
    };
    rsx! {
        Fieldset { title: if round_robin { "New round robin" } else { "New head-to-head series" }, class: "lb-history-main lb-series-form",
            p { class: "lb-note",
                if round_robin {
                    "Everyone meets once. Each coach picks half the kingdoms and their player goes second on those boards. Coaches keep a notebook and can scout any game from earlier rounds."
                } else {
                    "Two contestants play a series. Each round, both coaches pick a kingdom and brief their players. The two games run together and each player goes second on their own pick."
                }
            }
            if house.left.is_none() {
                p { class: "lb-note", "Log in with an account that may seat the server's agents to start one." }
            } else if models.is_empty() {
                p { class: "lb-note", "No agents are connected to play one." }
            } else {
                div { class: "lb-series-entries",
                    for i in 0..count {
                        EntryForm {
                            key: "{i}",
                            title: format!("Contestant {}", i + 1),
                            removable: round_robin && count > MIN_CONTESTANTS,
                            onremove: move |_| { entries.write().remove(i); },
                            entry: entries.read()[i].clone(),
                            models: models.clone(),
                            coaches: coaches.clone(),
                            onchange: move |e| entries.write()[i] = e,
                        }
                    }
                }
                if round_robin {
                    div { class: "lb-robin-size",
                        button {
                            class: "lb-button lb-stone", disabled: count == MAX_CONTESTANTS,
                            "data-action": "add-contestant",
                            onclick: move |_| entries.write().push(fresh()),
                            "Add contestant"
                        }
                        span { role: "status",
                            "{count - 1 + count % 2} rounds, {count * (count - 1) / 2} meetings, {games} games"
                            if count % 2 == 1 { ". One bye each." }
                        }
                    }
                    NumberRow { label: "Games per meeting", value: settings.read().min_games, step: 2, onchange: move |n| settings.write().min_games = n }
                    NumberRow { label: "Extra scouting seconds on the first pick after round one", value: scouting(), step: 30, onchange: move |n| scouting.set(n) }
                } else {
                    NumberRow { label: "Games at least", value: settings.read().min_games, step: 2, onchange: move |n| settings.write().min_games = n }
                    NumberRow { label: "Games at most", value: settings.read().max_games, step: 2, onchange: move |n| settings.write().max_games = n }
                    NumberRow { label: "Win by", value: settings.read().win_by, step: 1, onchange: move |n| settings.write().win_by = n }
                }
                NumberRow { label: "Seconds to choose a kingdom", value: settings.read().pick_seconds, step: 30, onchange: move |n| settings.write().pick_seconds = n }
                NumberRow { label: "Seconds to brief on the other kingdom", value: settings.read().respond_seconds, step: 30, onchange: move |n| settings.write().respond_seconds = n }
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
                label { class: "lb-row",
                    span { class: "lb-row-label", "Coaches may choose the opening draw" }
                    span { class: "lb-row-rule" }
                    Switch { on: settings.read().choose_opening, onclick: move |_| {
                        let on = settings.peek().choose_opening;
                        settings.write().choose_opening = !on;
                    } }
                }
                label { class: "lb-row",
                    span { class: "lb-row-label",
                        if round_robin { "Coaches watch and plan during games and byes" } else { "Coaches watch and plan during games" }
                    }
                    span { class: "lb-row-rule" }
                    Switch { on: settings.read().downtime, onclick: move |_| {
                        let on = settings.peek().downtime;
                        settings.write().downtime = !on;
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
                    "data-action": if round_robin { "start-round-robin" } else { "start-series" },
                    disabled,
                    onclick: start,
                    if busy() { "Starting…" } else if round_robin { "Start round robin" } else { "Start series" }
                }
            }
        }
    }
}

#[component]
fn EntryForm(
    title: String,
    entry: Entry,
    removable: bool,
    onremove: EventHandler<()>,
    models: Vec<HouseModel>,
    coaches: Vec<HouseModel>,
    onchange: EventHandler<Entry>,
) -> Element {
    const COACHES: [(Coach, &str); 3] = [
        (Coach::Itself, "Self"),
        (Coach::Other, "Other agent"),
        (Coach::Nobody, "None"),
    ];
    let player = entry.player.clone();
    let others = without(
        &coaches,
        &(player.iter())
            .map(|p| p.name().to_string())
            .collect::<Vec<_>>(),
    );
    let can_coach = player
        .as_ref()
        .is_none_or(|p| house_choice(&coaches, p.name()).is_some());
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
            h4 {
                "{title}"
                if removable {
                    button { class: "lb-robin-remove", "aria-label": "Remove {title}",
                        onclick: move |_| onremove.call(()), "Remove" }
                }
            }
            div { class: "lb-series-agent",
                AgentPicker {
                    models,
                    value: player,
                    class: "lb-input",
                    action: "series-player",
                    title: "Who plays",
                    onpick: move |p: Option<AgentSelection>| on_player(&|e| {
                        if let Some(player) = &p {
                            if e.other.as_ref().is_some_and(|c| c.name() == player.name()) {
                                e.other = None;
                            }
                            if e.coach == Coach::Itself && house_choice(&coaches, player.name()).is_none() {
                                e.coach = Coach::Other;
                            }
                        }
                        e.player = p.clone();
                    }),
                }
            }
            div { class: "lb-history-filters", role: "group", "aria-label": "Coach for {title}",
                span { "Coach" }
                for (c, label) in COACHES.into_iter().filter(|(c, _)| *c != Coach::Itself || can_coach) {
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
}
