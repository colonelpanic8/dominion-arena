//! The right-hand column: a strip of tabs and, under it at the column's whole height, the
//! pane of the one picked (the log, the chat, the seats shared with models, the agents'
//! transcript, the game itself), each doing one thing. And the end of the game: the "The
//! game has ended." notice, then the score screen.

use super::layout::Geometry;
use super::pieces::{CardName, TableCard, seat_class};
use super::{TableCtx, players, sound};
use crate::app::{Route, use_cards};
use crate::card::CardSize;
use crate::game::board::Board;
use crate::game::logfmt::{LogLine, LogTurn, Span, initials, log_turns, tally_spans};
use crate::game::score::{self, Source};
use crate::game::{chat, menu, model, use_game};
use crate::notes::{Note, Notes};
use dioxus::prelude::*;
use std::collections::HashMap;
use std::rc::Rc;

fn spans(spans: &[Span], short: &[String]) -> Element {
    let name = |p: u8| {
        short
            .get(usize::from(p))
            .cloned()
            .unwrap_or_else(|| format!("P{}", p + 1))
    };
    rsx! {
        for (i, s) in spans.iter().enumerate() {
            match s {
                Span::Text(t) => rsx! { span { key: "{i}", "{t}" } },
                Span::Card(c) => rsx! { CardName { key: "{i}", name: c.clone() } },
                Span::Cards(c, label) => rsx! { CardName { key: "{i}", name: c.clone(), label: label.clone() } },
                Span::Player(p) => rsx! { span { key: "{i}", class: "dt-lp {seat_class(*p)}", "{name(*p)}" } },
                Span::FullPlayer(p, n) => rsx! { span { key: "{i}", class: "dt-lp-full", "data-seat": "{p}", "{n}" } },
            }
        }
    }
}

/// A log line, marked when the agent that made it said why, or said its plan or its
/// read of the game with it: the mark opens what it said under the line. When `undo_to`
/// is set, offers a button to rewind to before this move.
#[component]
fn LogRow(
    line: LogLine,
    short: Rc<Vec<String>>,
    notes: Vec<Note>,
    #[props(default)] undo_to: Option<&'static str>,
    #[props(default)] busy: bool,
) -> Element {
    let ctx = use_context::<TableCtx>();
    let l = &line;
    let seq = l.seq;
    let pad = f64::from(l.depth) / (f64::from(l.depth) + 10.0) * 50.0;
    let mut open = use_signal(|| false);
    let hint = (notes.iter())
        .map(|n| format!("{}: {}", n.kind.label(), n.text))
        .collect::<Vec<_>>()
        .join("\n");
    rsx! {
        li {
            class: "dt-log-line dt-log-{l.kind}",
            style: if l.depth > 0 { format!("padding-left:{pad:.1}%;") } else { String::new() },
            "data-seq": "{seq}",
            {spans(&l.spans, &short)}
            if !notes.is_empty() {
                button {
                    class: if open() { "dt-log-note-mark on" } else { "dt-log-note-mark" },
                    "data-notes": "{notes.len()}",
                    "aria-expanded": "{open()}",
                    "aria-label": "What the agent said with this move",
                    title: "{hint}",
                    onclick: move |e| { e.stop_propagation(); open.toggle(); },
                    "✎"
                }
            }
            if let Some(label) = undo_to {
                button {
                    class: "dt-log-undo",
                    "data-action": "undo-to",
                    "data-undo-seq": "{seq}",
                    "aria-label": "{label}",
                    title: "{label}",
                    disabled: busy,
                    onclick: move |e| {
                        e.stop_propagation();
                        ctx.undo_to(seq);
                    },
                    "↶"
                }
            }
            if open() {
                for (i, n) in notes.iter().enumerate() {
                    div { key: "{i}", class: "dt-log-note {seat_class(n.seat)}", "data-note": "{n.kind.label()}",
                        span { class: "dt-log-note-kind",
                            "{n.kind.label()}"
                            if let Some(standing) = n.standing { " · {standing.word()}" }
                        }
                        " {n.text}"
                    }
                }
            }
        }
    }
}

/// The notes each of `lines` carries: a note belongs to the line its log entry is in,
/// the last one starting at or before it.
fn line_notes(lines: &[LogLine], until: usize, notes: &Notes) -> Vec<Vec<Note>> {
    (lines.iter().enumerate())
        .map(|(i, l)| {
            let next = lines.get(i + 1).map_or(until, |n| n.seq);
            notes.within(l.seq, next.max(l.seq + 1))
        })
        .collect()
}

/// A turn's header, which opens and closes it, with what each player gained (+) and
/// trashed (−) in it.
#[component]
fn TurnHead(
    turn: Rc<LogTurn>,
    short: Rc<Vec<String>>,
    open: bool,
    key_seq: usize,
    mut toggled: Signal<HashMap<usize, bool>>,
) -> Element {
    let ctx = use_context::<TableCtx>();
    let head = turn.head.as_ref().expect("a turn's header");
    let owner = head.player;
    let mut players = turn.changed_players();
    players.sort_by_key(|p| Some(*p) != owner);
    let of = |list: &[(u8, Vec<(String, u32)>)], p: u8| {
        list.iter()
            .find(|(q, _)| *q == p)
            .map(|(_, items)| items.clone())
            .unwrap_or_default()
    };
    rsx! {
        div {
            class: "dt-log-line dt-log-turn dt-log-head",
            "data-seq": "{head.seq}",
            onclick: move |_| {
                ctx.hover_clear();
                toggled.write().insert(key_seq, !open);
            },
            span { class: "dt-log-caret", if open { "▾" } else { "▸" } }
            {spans(&head.spans, &short)}
        }
        if !players.is_empty() {
            div { class: "dt-log-gains",
                for p in players {
                    {
                        let gained = of(&turn.gains, p);
                        let trashed = of(&turn.trashes, p);
                        rsx! {
                            span { key: "{p}", class: "dt-log-gain",
                                if Some(p) != owner {
                                    {spans(&[Span::Player(p), Span::Text(": ".into())], &short)}
                                }
                                if !gained.is_empty() {
                                    span { class: "dt-log-plus", {spans(&tally_spans("+", &gained), &short)} }
                                }
                                if !gained.is_empty() && !trashed.is_empty() {
                                    " "
                                }
                                if !trashed.is_empty() {
                                    span { class: "dt-log-minus", {spans(&tally_spans("−", &trashed), &short)} }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// One turn in the log, isolated so unchanged past turns skip re-rendering when new
/// entries arrive in later turns.
#[component]
fn TurnGroup(
    turn: Rc<LogTurn>,
    end: usize,
    short: Rc<Vec<String>>,
    open: bool,
    key_seq: usize,
    toggled: Signal<HashMap<usize, bool>>,
    undo_to: Option<&'static str>,
    busy: bool,
) -> Element {
    let game = use_game();
    let said = if open {
        let notes = game.notes.read();
        line_notes(&turn.lines, end, &notes)
    } else {
        vec![]
    };
    rsx! {
        li { class: "dt-log-group",
            TurnHead {
                turn: turn.clone(),
                short: short.clone(),
                open,
                key_seq,
                toggled,
            }
            if open {
                ol { class: "dt-log-body",
                    for (l, said) in turn.lines.iter().zip(said) {
                        LogRow {
                            key: "{l.seq}",
                            line: l.clone(),
                            short: short.clone(),
                            notes: said,
                            undo_to,
                            busy,
                        }
                    }
                }
            }
        }
    }
}

/// A tab of the column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Log,
    Chat,
    Seat,
    Agents,
    Game,
}

impl Tab {
    fn key(self) -> &'static str {
        match self {
            Tab::Log => "log",
            Tab::Chat => "chat",
            Tab::Seat => "seat",
            Tab::Agents => "agents",
            Tab::Game => "game",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Tab::Log => "Log",
            Tab::Chat => "Chat",
            Tab::Seat => "Seat",
            Tab::Agents => "Agents",
            Tab::Game => "Game",
        }
    }
}

/// The column. The log is there from the start, with Decks under it; the
/// chat, the seats shared with models and the agents' transcript (in a game looked
/// back at, what they had said by then) have a tab each where the game has them; the
/// Game tab holds `about` (which game it is, whose view, what its source adds), the
/// sound, Undo and the ways out. `tools` (a replay's controls) stay under whichever tab
/// shows. `tab` is the one picked, kept by the table: the column goes while a view
/// loads.
#[component]
pub fn Column(
    g: Rc<Geometry>,
    tab: Signal<Tab>,
    game_id: Option<String>,
    board: Rc<Board>,
    muted: Signal<bool>,
    about: Element,
    tools: Element,
) -> Element {
    let game = use_game();
    let ctx = use_context::<TableCtx>();
    let offers = game.offers.read().clone();
    let shown = use_memo(move || game.state.read().view.as_ref().and_then(|v| v.seat))();
    let seats = game.models.listed();
    let tabs: Vec<Tab> = [
        Some(Tab::Log),
        offers.chat.then_some(Tab::Chat),
        (!seats.is_empty()).then_some(Tab::Seat),
        model::has_agents(&game).then_some(Tab::Agents),
        Some(Tab::Game),
    ]
    .into_iter()
    .flatten()
    .collect();
    let current = Some(tab()).filter(|t| tabs.contains(t)).unwrap_or(Tab::Log);
    let (feed, show) = model::use_agents(current == Tab::Agents);
    let notes = model::use_unread_notes(current == Tab::Seat);
    let evaluations = model::use_unread_evaluations(current == Tab::Agents);
    let said = chat::use_unread(current == Tab::Chat);
    // Who answers the seat shown, or the first shared one, says so on its tab.
    let seat_at = (seats.iter().find(|s| Some(s.seat) == shown))
        .or(seats.first())
        .filter(|s| !(s.attach && s.holding))
        .map(model::at);
    rsx! {
        div { class: "dt-side", style: "{g.side.style()}", "data-side-tab": current.key(),
            div { class: "dt-side-tabs", role: "tablist",
                for t in tabs.iter().copied() {
                    button {
                        key: "{t.key()}",
                        role: "tab",
                        class: if t == current { "on" },
                        "data-tab": t.key(),
                        "aria-selected": "{t == current}",
                        onclick: move |e| {
                            e.stop_propagation();
                            ctx.hover_clear();
                            tab.set(t);
                        },
                        if let (Tab::Seat, Some(at)) = (t, seat_at) {
                            span { class: "dot dot-{at.key()}", "aria-hidden": "true" }
                        }
                        if t == Tab::Seat { "{model::tab_name(seats.len())}" } else { "{t.name()}" }
                        if t == Tab::Agents && evaluations > 0 {
                            span { class: "dt-unread", title: "Unread analyst evaluations", "{evaluations}" }
                        }
                        if t == Tab::Chat && said > 0 {
                            span { class: "dt-unread", "data-unread": "{said}", "{said}" }
                        }
                        if t == Tab::Seat && notes > 0 {
                            span { class: "dt-unread", "data-unread": "{notes}", "{notes}" }
                        }
                    }
                }
            }
            crate::matches::Strip {}
            // Kept while another tab shows: it holds which turns are open.
            div { class: "dt-side-pane", hidden: current != Tab::Log,
                Log {
                    game_id,
                    rated: board.rated,
                    voided: board.voided,
                    timed: board.timed,
                    shown: current == Tab::Log,
                }
                More { board: board.clone() }
                div { class: "dt-side-tools dt-controls",
                    button {
                        "data-action": "all-decks",
                        title: "Every player's deck composition",
                        onclick: move |e| { e.stop_propagation(); ctx.open(players::all_decks_popup()); },
                        "Decks"
                    }
                }
            }
            match current {
                Tab::Log => rsx! {},
                Tab::Chat => rsx! { div { class: "dt-side-pane", chat::Chat {} } },
                Tab::Seat => rsx! { div { class: "dt-side-pane", model::SeatPane {} } },
                Tab::Agents => rsx! {
                    div { class: "dt-side-pane", model::Agents { feed, show } }
                },
                Tab::Game => rsx! {
                    div { class: "dt-side-pane dt-side-game dt-controls",
                        {about}
                        sound::MuteRow { muted }
                        crate::game::UndoRow { onundo: move |()| ctx.undo() }
                        span { class: "dt-side-fill" }
                        div { class: "game-leave", menu::Leave {} }
                    }
                },
            }
            div { class: "dt-side-foot", {tools} }
        }
    }
}

/// The log, a turn to a group that opens and closes, following its end unless scrolled
/// up. The last round's turns are open until someone opens or closes them.
#[component]
fn Log(game_id: Option<String>, rated: bool, voided: bool, timed: bool, shown: bool) -> Element {
    let game = use_game();
    let ctx = use_context::<TableCtx>();
    let cards = use_context::<crate::app::Cards>().0;
    let log_key = use_memo(move || {
        let st = game.state.read();
        let names = st
            .view
            .as_ref()
            .map(crate::game::logfmt::names)
            .unwrap_or_default();
        let shown = (st.view.as_ref())
            .map(|v| crate::game::logfmt::shown_names(v, &st.meta))
            .unwrap_or_default();
        (st.log_gen, st.log.len(), names, shown)
    });
    let turns = use_memo(move || {
        let (_, _, names, shown) = log_key();
        let st = game.state.peek();
        log_turns(&st.log, &names, &cards.read())
            .into_iter()
            .map(|t| Rc::new(t.with_names(&shown)))
            .collect::<Vec<_>>()
    });
    let (_, len, _, names) = log_key();
    let toggled = use_signal(HashMap::<usize, bool>::new);
    let short = Rc::new(initials(&names));
    let header = crate::game::meta::log_header(game_id.as_deref(), rated, voided, timed);
    let mut stick = use_signal(|| true);
    use_effect(use_reactive!(|len, shown| {
        let _ = len;
        if shown && *stick.peek() {
            document::eval(
                "requestAnimationFrame(() => { const e = document.getElementById('dt-log'); if (e) e.scrollTop = e.scrollHeight; });",
            );
        }
    }));
    let undo_state = use_memo(move || {
        let has_seat = game.seat.read().is_some();
        let st = game.state.read();
        let undo_to = (game.undo_to.is_some()
            && st
                .view
                .as_ref()
                .is_some_and(|v| crate::game::can_undo_to_log(has_seat, v, st.can_undo, &st.undo)))
        .then(|| crate::game::undo_to_title(st.undo.rule));
        (undo_to, st.answering)
    });
    let (undo_to, busy) = undo_state();
    let turns = turns.read();
    // Where each turn's lines end: at the next turn's first line, so that a note placed
    // at that turn's header is on the line before it.
    let ends: Vec<usize> = (turns.iter().skip(1))
        .map(|t| match (t.lines.first(), &t.head) {
            (Some(line), _) => line.seq,
            (None, Some(head)) => head.seq + 1,
            (None, None) => usize::MAX,
        })
        .chain([usize::MAX])
        .collect();
    let headed = turns.iter().filter(|t| t.head.is_some()).count();
    let recent = headed.saturating_sub(names.len().max(1));
    let before_notes = turns
        .first()
        .filter(|t| t.head.is_none())
        .map(|before| line_notes(&before.lines, ends[0], &game.notes.read()));
    let toggled_map = toggled.read();
    rsx! {
        div { class: "dt-log-wrap",
            ol {
                id: "dt-log",
                class: "dt-log",
                onscroll: move |e| {
                    ctx.hover_clear();
                    // Hidden, it has no height to be scrolled to the end of.
                    if e.client_height() == 0 {
                        return;
                    }
                    let end = e.scroll_top() + f64::from(e.client_height()) >= f64::from(e.scroll_height()) - 100.0;
                    if end != *stick.peek() {
                        stick.set(end);
                    }
                },
                li { class: "dt-log-meta",
                    img { src: asset!("/assets/castle-on-dark.svg"), alt: "" }
                    div {
                        strong { "{header[0]}" }
                        div { "{header[1]}" }
                    }
                }
                if let (Some(before), Some(said_list)) = (turns.first().filter(|t| t.head.is_none()), before_notes) {
                    for (l, said) in before.lines.iter().zip(said_list) {
                        LogRow { key: "{l.seq}", line: l.clone(), short: short.clone(), notes: said }
                    }
                }
                for (i, (t, end)) in turns.iter().zip(ends.iter().copied()).filter(|(t, _)| t.head.is_some()).enumerate() {
                    {
                        let key_seq = t.head.as_ref().map_or(0, |h| h.seq);
                        let open = toggled_map.get(&key_seq).copied().unwrap_or(i >= recent);
                        rsx! {
                            TurnGroup {
                                key: "{key_seq}",
                                turn: t.clone(),
                                end,
                                short: short.clone(),
                                open,
                                key_seq,
                                toggled,
                                undo_to,
                                busy,
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A player's counter in words; dominion.games shows none of them on the table.
fn counter_words(key: &str) -> &str {
    match key {
        "extraTurnsTaken" => "extra turns taken",
        "skipTurns" => "turns to skip",
        "turnsSkipped" => "turns skipped",
        k => k,
    }
}

/// How many entries the "more" panel holds.
fn extra_count(b: &Board) -> usize {
    b.lasting.len()
        + b.extra_turns.len()
        + b.notes.len()
        + b.counters.len()
        + b.players().map(|p| p.counters.len()).sum::<usize>()
        + b.opponents.iter().filter(|p| p.model.is_some()).count()
        + b.uncertain.len()
        + b.you.as_ref().map_or(0, |y| y.uncertain.len())
        + usize::from(b.boons.is_some())
        + usize::from(b.hexes.is_some())
        + b.artifacts.len()
}

/// Lasting effects, extra turns, notes, counters, uncertain cards, Boons, Hexes and
/// Artifacts in words.
#[component]
fn More(board: Rc<Board>) -> Element {
    let mut open = use_signal(|| true);
    let lobby = crate::lobby::use_lobby().lobby;
    let agent_name = |name: &str| {
        lobby.read().as_ref().map_or_else(
            || name.to_string(),
            |l| dominion_protocol::lobby::house_display_name(&l.house.models, name),
        )
    };
    let b = &board;
    let n = extra_count(b);
    if n == 0 {
        return rsx! {};
    }
    let yours = b
        .you
        .as_ref()
        .map(|y| y.uncertain.clone())
        .unwrap_or_default();
    rsx! {
        div { class: "dt-more", "data-more": "1",
            button {
                class: "dt-more-head",
                onclick: move |e| { e.stop_propagation(); open.toggle(); },
                if open() { "▾ " } else { "▸ " }
                "Effects and more ({n})"
            }
            if open() {
                ul { class: "dt-more-list",
                    for (i, l) in b.lasting.iter().enumerate() {
                        li { key: "l{i}",
                            CardName { name: l.card.clone() }
                            " "
                            span { class: "dt-pc {seat_class(l.owner.seat)}", "({l.owner.name})" }
                            " {l.until}"
                            if !l.cards.is_empty() {
                                ": "
                                for (j, c) in l.cards.iter().enumerate() {
                                    CardName { key: "{j}", name: c.clone() }
                                    " "
                                }
                            }
                            if let Some(c) = l.count { " [{c}]" }
                        }
                    }
                    for (i, e) in b.extra_turns.iter().enumerate() {
                        li { key: "x{i}",
                            "Extra turn for "
                            span { class: "dt-pc {seat_class(e.player.seat)}", "{e.player.name}" }
                            " from "
                            CardName { name: e.source.clone() }
                        }
                    }
                    // Its own player knows: the others are told.
                    for p in b.opponents.iter() {
                        if let Some(m) = &p.model {
                            li { key: "m{p.seat}", "data-seat-model": "{p.seat}",
                                span { class: "dt-pc {seat_class(p.seat)}", "{p.name}" }
                                if m.playing { " has handed the seat to {agent_name(&m.agent)}" } else { " plays with {agent_name(&m.agent)} reading along" }
                            }
                        }
                    }
                    for (i, note) in b.notes.iter().enumerate() {
                        li { key: "n{i}",
                            CardName { name: note.source.clone() }
                            if let Some(w) = &note.player {
                                " "
                                span { class: "dt-pc {seat_class(w.seat)}", "({w.name})" }
                            }
                            if !note.text.is_empty() { " — {note.text}" }
                        }
                    }
                    for (k, v) in b.counters.iter() {
                        li { key: "c{k}", "{k}: {v}" }
                    }
                    for p in b.players() {
                        for (k, v) in p.counters.iter() {
                            li { key: "p{p.seat}{k}",
                                span { class: "dt-pc {seat_class(p.seat)}", "{p.name}" }
                                " — {counter_words(k)}: {v}"
                            }
                        }
                    }
                    for (i, u) in b.uncertain.iter().chain(yours.iter()).enumerate() {
                        li { key: "u{i}",
                            "{u.count} of "
                            for s in u.candidates.iter() {
                                CardName { key: "{s.card}", name: s.card.clone(), label: format!("{} {}", s.count, s.card) }
                                " "
                            }
                            "are among {u.text}"
                        }
                    }
                    for (label, deck) in [("Boons", b.boons.clone()), ("Hexes", b.hexes.clone())] {
                        if let Some(d) = deck {
                            li { key: "{label}",
                                "{label}: {d.count} to draw"
                                if !d.discard.is_empty() { ", discarded: " }
                                for (j, c) in d.discard.iter().enumerate() {
                                    CardName { key: "{j}", name: c.clone() }
                                    " "
                                }
                            }
                        }
                    }
                    for a in b.artifacts.iter() {
                        li { key: "a{a.card}",
                            CardName { name: a.card.clone() }
                            match &a.holder {
                                Some(w) => rsx! { " held by " span { class: "dt-pc {seat_class(w.seat)}", "{w.name}" } },
                                None => rsx! { " unclaimed" },
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Where dominion.games lists a card in a deck after the game: by cost ($, Potions,
/// Debt), then name, landscapes last.
fn deck_order(card: &str, cards: &crate::cards::CardDb) -> (bool, u32, u32, u32, String) {
    let info = cards.get(card);
    let cost = info.and_then(|c| c.cost).unwrap_or_default();
    (
        info.is_some_and(crate::card::is_landscape),
        cost.coins,
        cost.potions,
        cost.debt,
        card.to_string(),
    )
}

/// The end of the game: dominion.games' "The game has ended." notice, and after its Ok
/// the score screen.
#[component]
pub fn GameOver(board: Rc<Board>) -> Element {
    let mut stage = use_signal(|| 0u8);
    let cards = use_cards();
    let Some(players) = board.result.clone() else {
        return rsx! {};
    };
    let mut players = players;
    players.sort_by_key(|p| (p.rank, p.index));
    match stage() {
        0 => {
            return rsx! {
                div { class: "dt-ended", "data-gameover": "1",
                    img { src: asset!("/assets/castle-on-dark.svg"), alt: "" }
                    p { "The game has ended." }
                    for line in crate::game::meta::ended_lines(&players, board.ended.as_deref()) {
                        p { key: "{line}", "data-ended": "1", "{line}" }
                    }
                    button {
                        class: "lb-button lb-gold dt-ok",
                        "data-action": "ok",
                        onclick: move |_| {
                            crate::platform::run_js("window.__dtResultSound && window.__dtResultSound(); window.__dtResultSound = null;");
                            stage.set(1);
                        },
                        "Ok"
                    }
                }
            };
        }
        2 => {
            return rsx! {
                button {
                    class: "dt-btn dt-show-result",
                    onclick: move |_| stage.set(1),
                    span { class: "dt-btn-label", "Score" }
                }
            };
        }
        _ => {}
    }
    let me = board.you.as_ref().map(|y| y.seat);
    let headline = me
        .and_then(|s| players.iter().find(|p| p.index == s))
        .map(|p| {
            let ties = players.iter().filter(|q| q.rank == p.rank).count() > 1;
            if p.resigned {
                "You Resigned"
            } else if p.rank == 1 && ties {
                "You Tie"
            } else if p.rank == 1 {
                "You Win"
            } else {
                "You Lose"
            }
        });
    let entries: Vec<_> = board.you.iter().chain(&board.opponents).cloned().collect();
    let game_id = crate::game::use_game().game.read().clone();
    let lobby = crate::lobby::use_lobby();
    let toast = crate::lobby::use_toast();
    let nav = navigator();
    let at_table = lobby.at_table_of(&game_id);
    let host = lobby.is_host();
    let mut focus_score = use_signal(|| true);
    let painting = match me.and_then(|s| players.iter().find(|p| p.index == s)) {
        None => "watch",
        Some(p) if p.rank > 1 => "lose",
        Some(_) => "win",
    };
    let selector = use_signal(|| false);
    let study = use_signal(|| None::<String>);
    rsx! {
        div { class: "lb-page lb-score-page {painting}", "data-gameover": "1",
            ul { class: "lb-tabs",
                crate::lobby::BrandBanner {}
                li {
                    class: if focus_score() { "lb-tab selected" } else { "lb-tab" },
                    onclick: move |_| focus_score.set(true),
                    button { class: "lb-tab-button", "Score" }
                }
                if at_table {
                    li {
                        class: if focus_score() { "lb-tab" } else { "lb-tab selected" },
                        "data-tab": "edit-table",
                        onclick: move |_| focus_score.set(false),
                        button { class: "lb-tab-button", if host { "Edit Table" } else { "Table" } }
                    }
                }
            }
            if focus_score() {
                div { class: "lb-score-panel dt-score-panel",
                    if let Some(h) = headline {
                        div { class: "dt-score-label", "{h}" }
                    }
                    crate::matches::ScoreLine {}
                    div { class: "dt-score-summary",
                        for p in players.iter() {
                            div { key: "{p.index}", class: "dt-fieldset-title dt-score-summary-row",
                                div { class: "dt-score-rank", "{p.rank}" }
                                div { class: "dt-score-title",
                                    span { class: "dt-score-name", "{p.name}" }
                                    div { class: "dt-score-sep" }
                                }
                                div { class: "dt-score-vp-box",
                                    span { class: "dt-score-vp dt-score-total", "{p.vp}" }
                                    div { class: "dt-score-sep" }
                                }
                                div { class: "dt-score-turns",
                                    "Turns: {p.turns}"
                                    div { class: if p.resigned { "dt-score-sep" } else { "dt-score-sep dt-score-sep-end" } }
                                }
                                if p.resigned {
                                    div { class: "dt-score-resigned", title: "Resigned" }
                                }
                            }
                        }
                    }
                    for p in players.iter() {
                        {
                            let entry = entries.iter().find(|e| e.seat == p.index);
                            let mut owned = entry.map(|e| e.owned.known.clone()).unwrap_or_default();
                            let (sources, estimated) = entry
                                .map(|e| score::breakdown(e, p.vp, &cards, &board.landscapes))
                                .map(|b| (b.lines, !b.exact))
                                .unwrap_or_default();
                            owned.sort_by_key(|s| deck_order(&s.card, &cards));
                            rsx! {
                                div { key: "f{p.index}", class: "dt-score-content",
                                    div { class: "dt-score-fieldset",
                                        div { class: "dt-fieldset-title",
                                            div { class: "dt-score-title", "{p.name}" }
                                        }
                                        div { class: "dt-score-fieldset-content",
                                            div { class: "dt-score-breakdown",
                                                for (i, line) in sources.iter().enumerate() {
                                                    div { key: "{i}", class: "dt-score-part",
                                                        div { class: "dt-score-card",
                                                            match &line.source {
                                                                Source::Tokens => rsx! {
                                                                    span { class: "dt-strip-n", "{line.count}" }
                                                                    span { class: "dt-strip-text", "VP tokens" }
                                                                },
                                                                Source::Unattributed => rsx! { span { class: "dt-strip-text", {score::UNATTRIBUTED} } },
                                                                Source::Card(card) => rsx! {
                                                                    TableCard { name: card.clone(), size: CardSize::Micro, count: (line.count > 0).then_some(line.count) }
                                                                },
                                                            }
                                                        }
                                                        div { class: "dt-score-gold" }
                                                        span { class: "dt-score-vp", "{line.vp}" }
                                                    }
                                                }
                                                if estimated {
                                                    p { class: "dt-vpw-note", {score::ESTIMATE} }
                                                }
                                            }
                                            div { class: "dt-score-deck",
                                                for s in owned.iter() {
                                                    div { key: "{s.card}", class: "dt-score-deck-part",
                                                        div { class: "dt-score-card",
                                                            TableCard { name: s.card.clone(), size: CardSize::Micro, count: Some(s.count) }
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
            } else {
                div { class: if host { "lb-score-table" } else { "lb-score-table lb-readonly" },
                    crate::lobby::my_table::KingdomOptions { selector, study }
                    crate::lobby::my_table::GameOptions {}
                }
                if selector() && host {
                    div { class: "lb-selector-shield lb-score-shield", onclick: { let mut selector = selector; move |_| selector.set(false) } }
                    crate::lobby::my_table::CardSelectorFor { selector, study }
                }
                crate::lobby::my_table::StudyView { study }
            }
            if at_table {
                div { class: "lb-score-side",
                    crate::lobby::my_table::Players {}
                    if let Some(t) = lobby.table() {
                        crate::lobby::my_table::TableChat { table: t.id.clone() }
                    }
                }
            }
            div { class: "lb-score-buttons",
                crate::matches::Onward { lobby: true }
                if at_table {
                    crate::lobby::my_table::ReadyButton {}
                }
                if !(at_table && lobby.plays_match()) {
                    button {
                        class: "lb-button lb-copper",
                        "data-action": "leave-table",
                        onclick: move |_| {
                            spawn(async move {
                                if at_table {
                                    lobby.leave_table().await;
                                }
                                nav.push(Route::Lobby {});
                            });
                        },
                        "Leave Table"
                    }
                }
                button { class: "lb-button lb-stone", "data-action": "see-table", onclick: move |_| stage.set(2), "See the Table" }
            }
            if let Some(m) = toast() {
                div { class: "lb-status", role: "status", "{m}" }
            }
            crate::lobby::TooltipLayer {}
        }
    }
}
