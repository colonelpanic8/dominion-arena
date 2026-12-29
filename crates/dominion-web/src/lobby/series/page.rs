//! One series' page: the score, the lead round by round, and for the round picked what
//! each coach told its player on each kingdom, beside how the game went.

use super::{Shown, names, opening, points, stage, use_series};
use crate::api;
use crate::app::Route;
use crate::card::CardHover;
use crate::lobby::history::{KingdomCards, reason};
use crate::lobby::who::SeatIcon;
use crate::lobby::{clock, day};
use dioxus::prelude::*;
use dominion_protocol::card_words::plural;
use dominion_protocol::lobby::HouseModel;
use dominion_protocol::series::{
    Coaching, SeriesBoard, SeriesResult, SeriesRound, SeriesSettings, SeriesStage, SeriesSummary,
    SeriesView,
};

/// Letters and what is said around them start folded when they have more characters.
const LONG_LETTER: usize = 900;
const LONG_ASIDE: usize = 420;

#[component]
pub(super) fn SeriesPage(id: String, models: Vec<HouseModel>) -> Element {
    let view = use_series({
        let id = id.clone();
        move || {
            let id = id.clone();
            async move { api::series(&id).await }
        }
    });
    // The round picked; none: the latest, as it moves on.
    let mut picked = use_signal(|| None::<usize>);
    let v = match view.read().clone() {
        None => return rsx! { div { class: "lb-match" } },
        Some(Err(e)) => {
            return rsx! {
                div { class: "lb-match",
                    Link { class: "lb-match-back", to: Route::SeriesList {}, "Coach’s Pick" }
                    p { class: "lb-error", "{e.message}" }
                }
            };
        }
        Some(Ok(v)) => v,
    };
    let s = &v.summary;
    let sides = Shown::sides(&models, s);
    let names = names(&sides);
    let last = v.rounds.len().saturating_sub(1);
    let at = picked().filter(|at| *at < last).unwrap_or(last);
    rsx! {
        div { class: "lb-match", "data-series": "{s.id}",
            if let Some(meeting) = &s.round_robin {
                Link { class: "lb-match-back", to: Route::RoundRobin { id: meeting.id.clone() },
                    "Round robin {meeting.id}, round {meeting.round} of {meeting.rounds}"
                }
            } else {
                Link { class: "lb-match-back", to: Route::SeriesList {}, "Head-to-head series" }
            }
            Score { summary: s.clone(), sides: sides.clone(), names: names.clone() }
            Lead {
                leads: leads(&v.rounds),
                settings: s.settings.clone(),
                names: names.clone(),
                at,
                running: s.stage.running(),
                onpick: move |round| picked.set(Some(round)),
            }
            if let Some(waiting) = &v.waiting {
                p { class: "lb-note", role: "status", "{waiting}" }
            }
            if let Some(work) = super::at_work(&names, &v.studying.iter().map(|&s| usize::from(s)).collect::<Vec<_>>()) {
                p { class: "lb-note", role: "status", "{work}" }
            }
            if let Some(round) = v.rounds.get(at) {
                Round {
                    key: "{at}",
                    number: at + 1,
                    round: round.clone(),
                    sides: sides.clone(),
                    names: names.clone(),
                    now: Now::of(&v, at),
                }
            }
            Ending { view, id }
        }
    }
}

#[component]
fn Score(summary: SeriesSummary, sides: Vec<Shown>, names: Vec<String>) -> Element {
    let s = &summary;
    let state = stage(s, &names);
    let side = |i: usize| {
        let side = &sides[i];
        rsx! {
            div { class: "lb-match-side", "data-side": "{i}",
                h1 {
                    SeatIcon { played_by: side.played_by.clone() }
                    Link { to: Route::User { name: s.contestants[i].player.clone() }, "{side.name}" }
                }
                p { "{side.coaching}" }
                if let Some((before, after)) = s.rated.get(i) {
                    p { "Rating {before.round()} to {after.round()}" }
                }
            }
        }
    };
    rsx! {
        header { class: "lb-match-score",
            {side(0)}
            div { class: "lb-match-total",
                strong { "aria-label": "{points(s.score[0])} to {points(s.score[1])}",
                    span { "data-side": "0", "{points(s.score[0])}" }
                    span { "data-side": "1", "{points(s.score[1])}" }
                }
                p { role: "status",
                    if s.stage.running() {
                        span { class: "lb-series-dot", "aria-hidden": "true" }
                    }
                    "{state}"
                }
                if s.voided.is_some() {
                    span { class: "lb-venue voided", title: "Taken off the ratings", "Voided" }
                }
            }
            {side(1)}
        }
    }
}

/// How far the first side leads after each round, the one being played included.
fn leads(rounds: &[SeriesRound]) -> Vec<f64> {
    (rounds.iter())
        .scan(0.0, |lead, round| {
            for g in round.boards.iter().filter_map(|b| b.game.as_ref()) {
                if let [a, b] = g.points[..] {
                    *lead += a - b;
                }
            }
            Some(*lead)
        })
        .collect()
}

/// The lead as a line over the rounds, whose marks pick the round shown below.
#[component]
fn Lead(
    leads: Vec<f64>,
    settings: SeriesSettings,
    names: Vec<String>,
    at: usize,
    running: bool,
    onpick: EventHandler<usize>,
) -> Element {
    let win = f64::from(settings.win_by);
    let most = leads.iter().fold(win, |most, lead| most.max(lead.abs()));
    let reach = most + 1.2;
    let width = f64::from(settings.max_games / 2) + 0.5;
    // Where a big enough lead starts to win.
    let from = f64::from(settings.min_games / 2) - 0.5;
    let points: Vec<String> = (std::iter::once(&0.0).chain(&leads).enumerate())
        .map(|(x, lead)| format!("{x},{}", reach - lead))
        .collect();
    let last = leads.len().saturating_sub(1);
    let (over, playing) = match running {
        true => (&points[..=last], &points[last..]),
        false => (&points[..], &points[..0]),
    };
    let round = settings.min_games / 2;
    let rule = match settings.min_games == settings.max_games {
        true => format!("A lead of {} after round {round} wins.", settings.win_by),
        false => format!(
            "A lead of {} wins from round {round} on. A draw after round {}.",
            settings.win_by,
            settings.max_games / 2
        ),
    };
    rsx! {
        section { class: "lb-match-lead", "aria-label": "The lead, round by round",
            div { class: "lb-match-course", role: "group", "aria-label": "Rounds",
                svg { view_box: "0 0 {width} {reach * 2.0}", preserve_aspect_ratio: "none", "aria-hidden": "true",
                    rect { "data-side": "0", x: "{from}", y: "0", width: "{width - from}", height: "{reach - win}" }
                    rect { "data-side": "1", x: "{from}", y: "{reach + win}", width: "{width - from}", height: "{reach - win}" }
                    line { x1: "0", x2: "{width}", y1: "{reach}", y2: "{reach}" }
                    polyline { points: over.join(" ") }
                    polyline { class: "live", points: playing.join(" ") }
                }
                span { class: "lb-match-ahead", "data-side": "0", "{names[0]} ahead" }
                span { class: "lb-match-ahead", "data-side": "1", "{names[1]} ahead" }
                for (i, lead) in leads.iter().enumerate() {
                    button {
                        key: "{i}",
                        class: if running && i == last { "lb-match-mark live" } else { "lb-match-mark" },
                        style: "left:{(i + 1) as f64 / width * 100.0}%;top:{(reach - lead) / reach * 50.0}%",
                        "aria-pressed": i == at,
                        "aria-label": "Round {i + 1}: {ahead(*lead, &names)}",
                        title: "{ahead(*lead, &names)}",
                        onclick: move |_| onpick.call(i),
                        "{i + 1}"
                    }
                }
            }
            p { "{rule}" }
        }
    }
}

fn ahead(lead: f64, names: &[String]) -> String {
    match lead {
        l if l > 0.0 => format!("{} ahead by {}", names[0], points(l)),
        l if l < 0.0 => format!("{} ahead by {}", names[1], points(-l)),
        _ => "Level".into(),
    }
}

/// What the coaches are at in the round shown.
#[derive(Clone, PartialEq)]
struct Now {
    stage: SeriesStage,
    coaching: Vec<Coaching>,
    /// The server's time.
    now: u64,
}

impl Now {
    fn of(v: &SeriesView, round: usize) -> Option<Now> {
        (v.summary.stage.running() && round + 1 == v.rounds.len()).then(|| Now {
            stage: v.summary.stage,
            coaching: v.coaching.clone(),
            now: v.now,
        })
    }
}

/// A coach's words to its player before a game, as far as they can be read.
#[derive(Clone, Debug, PartialEq)]
enum Brief {
    Open(String),
    /// Turned in, and kept from readers until the game is over.
    Sealed,
    Writing {
        ends_at: u64,
        warned: bool,
    },
    None(&'static str),
}

/// `side`'s brief on `board`, or on its own kingdom before the kingdoms show.
fn brief(side: usize, coached: bool, board: Option<&SeriesBoard>, now: Option<&Now>) -> Brief {
    if !coached {
        return Brief::None("No coach, so it plays without a brief.");
    }
    if let Some(b) = board {
        if let Some(text) = b.briefs.get(side).cloned().flatten()
            && !text.trim().is_empty()
        {
            return Brief::Open(text);
        }
        if b.dealt && usize::from(b.picker) == side {
            return Brief::None("Its coach ran out of time, so the kingdom was dealt.");
        }
        if b.game.as_ref().is_some_and(|g| !g.running) {
            return Brief::None("Its coach turned nothing in.");
        }
    }
    let Some(now) = now else {
        return Brief::None("The series ended before this was read.");
    };
    let writes = match now.stage {
        SeriesStage::Pick => true,
        SeriesStage::Respond => board.is_some_and(|b| usize::from(b.picker) != side),
        _ => false,
    };
    match now.coaching.get(side) {
        Some(&Coaching {
            done: false,
            warned,
            ends_at: Some(ends_at),
        }) if writes => Brief::Writing { ends_at, warned },
        _ => Brief::Sealed,
    }
}

#[component]
fn Round(
    number: usize,
    round: SeriesRound,
    sides: Vec<Shown>,
    names: Vec<String>,
    now: Option<Now>,
) -> Element {
    let boards: Vec<Option<SeriesBoard>> = match round.boards.is_empty() {
        true => vec![None],
        false => round.boards.iter().cloned().map(Some).collect(),
    };
    let kept = round.notebooks.iter().any(|n| !n.trim().is_empty());
    rsx! {
        section { class: "lb-match-round", "data-round": "{number}",
            h2 { "Round {number}" }
            for (i, board) in boards.into_iter().enumerate() {
                article { key: "{i}", class: "lb-match-game",
                    match &board {
                        Some(board) => rsx! { Board { board: board.clone(), names: names.clone() } },
                        None => rsx! {
                            div { class: "lb-match-board",
                                h3 { "Two kingdoms to come" }
                                p {
                                    if now.is_some() {
                                        "Each coach is choosing one and briefing its player on it. They show once both are in."
                                    } else {
                                        "The series ended before they were chosen."
                                    }
                                }
                            }
                        },
                    }
                    for side in 0..2usize {
                        Letter {
                            key: "{side}",
                            side,
                            player: sides[side].name.clone(),
                            coach: sides[side].coach.clone(),
                            brief: brief(side, sides[side].coach.is_some(), board.as_ref(), now.as_ref()),
                            now: now.as_ref().map(|n| n.now).unwrap_or_default(),
                            board: board.clone().unwrap_or_default(),
                        }
                    }
                }
            }
            if kept {
                div { class: "lb-match-notebooks",
                    h3 { "The coaches' notebooks after this round" }
                    for (side, text) in round.notebooks.iter().enumerate() {
                        Aside {
                            key: "{side}",
                            side,
                            title: "{names[side]}'s coach",
                            text: if text.trim().is_empty() { "Wrote nothing down." } else { text.as_str() },
                            cards: vec![],
                        }
                    }
                }
            }
        }
    }
}

/// How a series game went, told by its sides' names.
fn result(g: &SeriesResult, names: &[String]) -> String {
    let side = |i: usize| names.get(i).map_or("", String::as_str);
    match (g.points.as_slice(), g.vp.as_slice()) {
        ([a, b], [x, y]) if a > b => format!("{} won, {x} to {y}", side(0)),
        ([a, b], [x, y]) if a < b => format!("{} won, {y} to {x}", side(1)),
        (_, [x, _]) => format!("Tied at {x}"),
        _ => "Over".into(),
    }
}

/// How it ended: "Provinces gone, turn 15".
fn ending(g: &SeriesResult) -> String {
    let turns = g.turns.iter().max().filter(|t| **t > 0);
    [
        (!g.reason.is_empty()).then(|| reason(&g.reason).to_string()),
        turns.map(|t| format!("turn {t}")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

#[component]
fn Board(board: SeriesBoard, names: Vec<String>) -> Element {
    let picker = usize::from(board.picker);
    let first = &names[1 - picker];
    let winner = (board.game.as_ref()).and_then(|g| match g.points[..] {
        [a, b] if a != b => Some(usize::from(a < b)),
        _ => None,
    });
    rsx! {
        div { class: "lb-match-board",
            h3 { "{names[picker]}'s kingdom" }
            p {
                if board.dealt { "Dealt at random. " }
                "{first} goes first."
            }
            KingdomCards {
                kingdom: board.kingdom.clone(),
                landscapes: board.landscapes.clone(),
                others: board.others.clone(),
            }
            if !board.setup.is_empty() || !board.opening.is_empty() {
                dl {
                    for (card, with) in board.setup.iter() {
                        div { key: "{card}",
                            dt { "{card}" }
                            dd { "{with.join(\", \")}" }
                        }
                    }
                    for (when, cards) in opening(&board.opening) {
                        div { key: "{when}", title: "Both players draw this",
                            dt { "{when}" }
                            dd { "{cards}" }
                        }
                    }
                }
            }
            if let Some(g) = &board.game {
                div { class: "lb-match-result",
                    if g.running {
                        strong {
                            span { class: "lb-series-dot", "aria-hidden": "true" }
                            "Being played"
                        }
                    } else {
                        strong { "data-side": winner.map(|w| w.to_string()), "{result(g, &names)}" }
                        span { "{ending(g)}" }
                    }
                }
                div { class: "lb-match-links",
                    if g.running {
                        Link { class: "lb-button lb-copper", to: Route::Game { id: g.id.clone() }, "Watch" }
                    } else {
                        Link { class: "lb-button lb-copper", to: Route::GameReplay { id: g.id.clone() }, "Replay" }
                    }
                    Link { class: "lb-button lb-copper", to: Route::Transcript { id: g.id.clone() }, "Players' notes" }
                }
            }
        }
    }
}

/// What a side's coach told its player before a game, on paper, and what each said of it.
#[component]
fn Letter(
    side: usize,
    player: String,
    coach: Option<String>,
    brief: Brief,
    now: u64,
    board: SeriesBoard,
) -> Element {
    let mut whole = use_signal(|| false);
    let cards = [&board.kingdom[..], &board.landscapes, &board.others].concat();
    let said = |texts: &[Option<String>]| {
        (texts.get(side).cloned().flatten()).filter(|t| !t.trim().is_empty())
    };
    let reason = said(&board.reasons);
    let debrief = said(&board.debriefs);
    let from = coach.unwrap_or_default();
    rsx! {
        div { class: "lb-match-letter", "data-side": "{side}",
            match brief {
                Brief::Open(text) => {
                    let long = text.chars().count() > LONG_LETTER;
                    rsx! {
                        div { class: if long && !whole() { "lb-letter folded" } else { "lb-letter" },
                            p { class: "lb-letter-to", "To {player}" }
                            Prose { text, cards: cards.clone() }
                            p { class: "lb-letter-from", "{from}" }
                        }
                        if long {
                            button {
                                class: "lb-oval",
                                "aria-expanded": whole(),
                                onclick: move |_| whole.toggle(),
                                if whole() { "Fold the brief" } else { "Read the whole brief" }
                            }
                        }
                    }
                }
                Brief::Sealed => rsx! {
                    div { class: "lb-letter sealed",
                        p { class: "lb-letter-to", "To {player}" }
                        span { class: "lb-letter-seal", "aria-hidden": "true", "{from.chars().next().unwrap_or(' ')}" }
                        p { class: "lb-letter-note", "Sealed until the game is over." }
                    }
                },
                Brief::Writing { ends_at, warned } => rsx! {
                    div { class: if warned { "lb-letter writing warned" } else { "lb-letter writing" },
                        p { class: "lb-letter-to", "To {player}" }
                        Countdown { ends_at, now }
                        p { class: "lb-letter-note",
                            if warned {
                                "{from} had its last warning."
                            } else {
                                "{from} is writing."
                            }
                        }
                    }
                },
                Brief::None(why) => rsx! { p { class: "lb-letter-none", "{why}" } },
            }
            if let Some(text) = reason {
                Aside {
                    side,
                    title: if usize::from(board.picker) == side { "Why its coach chose this" } else { "How its coach read it" },
                    text,
                    cards: cards.clone(),
                }
            }
            if let Some(text) = debrief {
                Aside { side, title: "{player}, after the game", text, cards }
            }
        }
    }
}

/// Something a side said, folded when it is long.
#[component]
fn Aside(side: usize, title: String, text: String, cards: Vec<String>) -> Element {
    let mut whole = use_signal(|| false);
    let long = text.chars().count() > LONG_ASIDE;
    rsx! {
        div { class: "lb-match-aside", "data-side": "{side}",
            h4 { "{title}" }
            div { class: if long && !whole() { "lb-match-said folded" } else { "lb-match-said" },
                Prose { text, cards }
            }
            if long {
                button {
                    "aria-expanded": whole(),
                    "aria-label": if whole() { "Fold: {title}" } else { "Read the rest: {title}" },
                    onclick: move |_| whole.toggle(),
                    if whole() { "Fold" } else { "Read the rest" }
                }
            }
        }
    }
}

/// The time a coach has left, counting down.
#[component]
fn Countdown(ends_at: u64, now: u64) -> Element {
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
    let left = ends_at.saturating_sub(now + gone()) / 1000;
    rsx! {
        p { class: "lb-letter-clock", role: "timer", "{left / 60}:{left % 60:02}" }
    }
}

/// What agents write, laid out: paragraphs and lists.
#[derive(Debug, PartialEq)]
enum Block {
    Text(String),
    List(Vec<String>),
}

fn blocks(text: &str) -> Vec<Block> {
    let mut out = vec![];
    let mut open = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            open = false;
            continue;
        }
        let item = ["- ", "* ", "• "].iter().find_map(|b| line.strip_prefix(b));
        let line = match line.trim_start_matches('#') {
            rest if rest.len() < line.len() && rest.starts_with(' ') => {
                format!("**{}**", rest.trim().replace("**", ""))
            }
            _ => line.to_string(),
        };
        match (item, out.last_mut()) {
            (Some(item), Some(Block::List(items))) => items.push(item.into()),
            (Some(item), _) => out.push(Block::List(vec![item.into()])),
            (None, Some(Block::Text(text))) if open => {
                text.push('\n');
                text.push_str(&line);
            }
            (None, _) => out.push(Block::Text(line)),
        }
        open = true;
    }
    out
}

/// A run of one line: bold or not, and the card it names, the first time a text does.
#[derive(Debug, PartialEq)]
struct Run {
    text: String,
    strong: bool,
    card: Option<String>,
}

fn runs(text: &str, cards: &mut Vec<String>) -> Vec<Run> {
    let mut words: Vec<(String, String)> = (cards.iter())
        .flat_map(|c| [(plural(c), c.clone()), (c.clone(), c.clone())])
        .collect();
    words.sort_by_key(|(word, _)| std::cmp::Reverse(word.len()));
    let mut out: Vec<Run> = vec![];
    let mut strong = false;
    let mut before = None::<char>;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("**")
            && (strong || after.contains("**"))
        {
            strong = !strong;
            rest = after;
            before = None;
            continue;
        }
        let named = (!before.is_some_and(char::is_alphanumeric))
            .then(|| {
                words.iter().find(|(word, _)| {
                    (rest.strip_prefix(word.as_str()))
                        .is_some_and(|after| !after.starts_with(char::is_alphanumeric))
                })
            })
            .flatten()
            .cloned();
        if let Some((word, card)) = named {
            rest = &rest[word.len()..];
            before = word.chars().last();
            let new = cards.iter().position(|c| *c == card);
            out.push(Run {
                text: word,
                strong,
                card: new.map(|at| cards.remove(at)),
            });
            continue;
        }
        match out.last_mut() {
            Some(run) if run.card.is_none() && run.strong == strong => run.text.push(c),
            _ => out.push(Run {
                text: c.to_string(),
                strong,
                card: None,
            }),
        }
        rest = &rest[c.len_utf8()..];
        before = Some(c);
    }
    out
}

#[component]
fn Prose(text: String, cards: Vec<String>) -> Element {
    let mut unnamed = cards;
    let mut line = |text: &str| {
        let runs = runs(text, &mut unnamed);
        rsx! {
            for (i, run) in runs.into_iter().enumerate() {
                span { key: "{i}", class: if run.strong { "strong" },
                    if let Some(name) = run.card {
                        CardHover { name, "{run.text}" }
                    } else {
                        "{run.text}"
                    }
                }
            }
        }
    };
    rsx! {
        div { class: "lb-prose",
            for (i, block) in blocks(&text).iter().enumerate() {
                match block {
                    Block::Text(text) => rsx! { p { key: "{i}", {line(text)} } },
                    Block::List(items) => rsx! {
                        ul { key: "{i}",
                            for (j, item) in items.iter().enumerate() {
                                li { key: "{j}", {line(item)} }
                            }
                        }
                    },
                }
            }
        }
    }
}

/// The page's foot: how it was set up, its coaches' transcript, and ending it.
#[component]
fn Ending(view: Signal<Option<api::Result<SeriesView>>>, id: String) -> Element {
    let mut sure = use_signal(|| false);
    let mut error = use_signal(String::new);
    // Only an admin may void: the server refuses its host.
    let admin = (crate::account::use_account().me.read().as_ref()).is_some_and(|me| me.admin);
    let read = view.read();
    let Some(Ok(v)) = &*read else {
        return rsx! {};
    };
    let s = &v.summary;
    let running = s.stage.running();
    let can_end =
        v.manage && (running || (s.stage == SeriesStage::Finished && s.voided.is_none() && admin));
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
    rsx! {
        footer { class: "lb-match-foot",
            p {
                "{day(s.created)} at {clock(s.created)}"
                if let Some(host) = &s.host { ", started by {host}" }
                ". Players' clock {s.settings.clock.label()}."
            }
            Link { class: "lb-button lb-copper", to: Route::Coaches { id }, "Coaches' transcript" }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn cards(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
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
        assert_eq!(result(&g, &names), "Sol won, 34 to 21");
        assert_eq!(ending(&g), "Provinces gone, turn 15");
        g.points = vec![0.5, 0.5];
        g.vp = vec![30, 30];
        assert_eq!(result(&g, &names), "Tied at 30");
    }

    #[test]
    fn a_brief_is_sealed_until_its_game_is_over() {
        let mut board = SeriesBoard::default();
        let coach = |done| Coaching {
            done,
            warned: false,
            ends_at: (!done).then_some(9),
        };
        let mut now = Now {
            stage: SeriesStage::Pick,
            coaching: vec![coach(true), coach(false)],
            now: 0,
        };
        let writing = Brief::Writing {
            ends_at: 9,
            warned: false,
        };
        assert_eq!(brief(0, true, None, Some(&now)), Brief::Sealed);
        assert_eq!(brief(1, true, None, Some(&now)), writing);

        // Each answers the other's kingdom; its brief on its own is already in.
        now.stage = SeriesStage::Respond;
        now.coaching = vec![coach(false), coach(false)];
        assert_eq!(brief(0, true, Some(&board), Some(&now)), Brief::Sealed);
        assert_eq!(brief(1, true, Some(&board), Some(&now)), writing);

        now.stage = SeriesStage::Play;
        now.coaching.clear();
        board.game = Some(SeriesResult {
            running: true,
            ..SeriesResult::default()
        });
        assert_eq!(brief(1, true, Some(&board), Some(&now)), Brief::Sealed);
        assert!(matches!(
            brief(1, false, Some(&board), Some(&now)),
            Brief::None(_)
        ));

        board.game = Some(SeriesResult::default());
        board.briefs = vec![Some("Buy Wharf.".into()), None];
        assert_eq!(
            brief(0, true, Some(&board), Some(&now)),
            Brief::Open("Buy Wharf.".into())
        );
        assert!(matches!(
            brief(1, true, Some(&board), Some(&now)),
            Brief::None(_)
        ));
    }

    #[test]
    fn the_lead_adds_up_the_rounds_games() {
        let game = |a: f64| SeriesBoard {
            game: Some(SeriesResult {
                points: vec![a, 1.0 - a],
                ..SeriesResult::default()
            }),
            ..SeriesBoard::default()
        };
        let round = |boards| SeriesRound {
            boards,
            notebooks: vec![],
        };
        let rounds = [
            round(vec![game(1.0), game(0.5)]),
            round(vec![game(0.0), SeriesBoard::default()]),
            round(vec![]),
        ];
        assert_eq!(leads(&rounds), [1.0, 0.0, 0.0]);
    }

    #[test]
    fn a_brief_keeps_its_paragraphs_lists_bold_and_cards() {
        assert_eq!(
            blocks("## Plan\nThin first.\n\nBuy:\n- Wharf\n- Village\nThen score."),
            [
                Block::Text("**Plan**\nThin first.".into()),
                Block::Text("Buy:".into()),
                Block::List(vec!["Wharf".into(), "Village".into()]),
                Block::Text("Then score.".into()),
            ]
        );
        let mut kingdom = cards(&["Village", "Fishing Village", "Smithy"]);
        let read: Vec<_> = runs(
            "**Two Fishing Villages**, no Smithyish 2 ** 3",
            &mut kingdom,
        )
        .into_iter()
        .map(|r| (r.text, r.strong, r.card))
        .collect();
        assert_eq!(
            read,
            [
                ("Two ".into(), true, None),
                (
                    "Fishing Villages".into(),
                    true,
                    Some("Fishing Village".to_string())
                ),
                (", no Smithyish 2 ** 3".into(), false, None),
            ]
        );
        assert_eq!(kingdom, ["Village", "Smithy"], "only the first is marked");
    }
}
