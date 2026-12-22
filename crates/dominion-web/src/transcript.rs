//! A separate, resumable timeline of agent output and Dominion actions: beside a game's chat
//! (`AgentsPane`), over it in full, or on a page of its own.

mod analyst;
mod opening;
pub(crate) mod usage;

use crate::api;
use crate::app::Route;
use crate::notes::{Note, NoteKind, Notes, Standing, Turns};
use dioxus::prelude::*;
use dominion_protocol::card_words::expand_card_name_forms;
use dominion_protocol::lobby::OFFICIAL_GAME_PREFIX;
use dominion_protocol::series::COACHES_PREFIX;
use dominion_protocol::transcript::{
    Evaluation, TranscriptEntry, TranscriptKind as Kind, TranscriptPage as Page,
};
use futures_util::StreamExt;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

const CSS: &str = include_str!("../assets/transcript.css");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    key: String,
    pub sequence: u64,
    pub time: u64,
    pub seat: u8,
    pub agent: String,
    pub kind: Kind,
    pub text: String,
    evaluation: Option<Evaluation>,
    /// A tool call's result block's key, whether or not it has arrived.
    result: Option<String>,
}

#[derive(Clone, Default)]
pub struct Timeline {
    pub blocks: Vec<Rc<Block>>,
    pub next: u64,
    index: HashMap<String, usize>,
    usage: dominion_protocol::transcript::UsageLedger,
}

impl Timeline {
    pub fn merge(&mut self, page: Page) {
        let mut needs_sort = false;
        for entry in page.entries {
            if entry.sequence <= self.next {
                continue;
            }
            let TranscriptEntry {
                sequence,
                seat,
                agent,
                activity: a,
            } = entry;
            self.usage.add(seat, &a.attempt, a.kind, a.offset, a.usage);
            let key = if a.kind == Kind::Game {
                a.block.clone()
            } else {
                format!("{seat}/{}/{:?}/{}", a.attempt, a.kind, a.block)
            };
            let result = (a.kind == Kind::Call)
                .then(|| result_block(&a.block))
                .flatten()
                .map(|block| format!("{seat}/{}/{:?}/{block}", a.attempt, Kind::Result));
            if let Some(&i) = self.index.get(&key) {
                if a.kind == Kind::Game {
                    continue;
                }
                let block = Rc::make_mut(&mut self.blocks[i]);
                if a.evaluation.is_some() {
                    block.evaluation = a.evaluation;
                    if !a.append {
                        needs_sort |= block.time != a.time;
                        block.time = a.time;
                    }
                }
                if a.append {
                    block.text.push_str(&a.text);
                } else {
                    block.text = a.text;
                }
            } else {
                if self
                    .blocks
                    .last()
                    .is_some_and(|prev| (prev.time, prev.sequence) > (a.time, sequence))
                {
                    needs_sort = true;
                }
                self.index.insert(key.clone(), self.blocks.len());
                self.blocks.push(Rc::new(Block {
                    key,
                    sequence,
                    time: a.time,
                    seat,
                    agent,
                    kind: a.kind,
                    text: a.text,
                    evaluation: a.evaluation,
                    result,
                }));
            }
        }
        if needs_sort {
            self.blocks.sort_by_key(|b| (b.time, b.sequence));
            self.index = self
                .blocks
                .iter()
                .enumerate()
                .map(|(i, b)| (b.key.clone(), i))
                .collect();
        }
        self.next = self.next.max(page.next);
    }
}

/// The block a tool call's result has: the call's with `call` replaced by `result`.
fn result_block(call: &str) -> Option<String> {
    if let Some(id) = call.strip_prefix("call/") {
        return Some(format!("result/{id}"));
    }
    let (before, id) = call.rsplit_once("/call/")?;
    Some(format!("{before}/result/{id}"))
}

/// Each shown block, a tool call with its result: a result whose call is shown is shown
/// with it instead of in its own place.
fn paired(blocks: Vec<Rc<Block>>) -> Vec<(Rc<Block>, Option<Rc<Block>>)> {
    let calls: HashSet<&str> = blocks.iter().filter_map(|b| b.result.as_deref()).collect();
    let mut results: HashMap<String, Rc<Block>> = blocks
        .iter()
        .filter(|b| b.kind == Kind::Result && calls.contains(b.key.as_str()))
        .map(|b| (b.key.clone(), Rc::clone(b)))
        .collect();
    let with_call: HashSet<String> = results.keys().cloned().collect();
    let mut shown = Vec::with_capacity(blocks.len());
    for b in blocks {
        if b.kind == Kind::Result && with_call.contains(&b.key) {
            continue;
        }
        let result = b.result.as_ref().and_then(|key| results.remove(key));
        shown.push((b, result));
    }
    shown
}

fn took(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} s", ms as f64 / 1000.0)
    }
}

async fn refresh(
    mut timeline: Signal<Timeline>,
    mut collect: Option<Signal<Notes>>,
    game: &str,
    token: Option<&str>,
) -> api::Result<()> {
    loop {
        let after = timeline.peek().next;
        let page = api::transcript(game, token, after).await?;
        let more = page.more;
        if page.next > after || !page.entries.is_empty() {
            if let Some(notes) = &mut collect {
                notes.write().merge_transcript(&page);
            }
            timeline.write().merge(page);
        }
        if !more {
            return Ok(());
        }
    }
}

fn label(kind: Kind) -> &'static str {
    match kind {
        Kind::System => "System prompt",
        Kind::Observation => "Prompt",
        Kind::Reasoning => "Reasoning",
        Kind::Message => "Model reply",
        Kind::Call => "Tool call",
        Kind::Action => "Dominion action",
        Kind::Game => "Game",
        Kind::Result => "Tool result",
        Kind::Status => "Status",
        Kind::Why => "Why",
        Kind::Plan => "Plan",
        Kind::Standing => "Standing",
        Kind::Read => "Read",
        Kind::Asked => "Asked on the side",
        Kind::Answered => "Answered on the side",
        Kind::Evaluation => "Analyst evaluation",
    }
}

/// A collapsed block's one-line summary: its first non-empty line, shortened, and how
/// many lines it has.
fn summary(text: &str) -> (String, usize) {
    let first = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let short = match first.char_indices().nth(140) {
        Some((end, _)) => format!("{}…", &first[..end]),
        None => first.to_string(),
    };
    (short, text.lines().count().max(1))
}

/// Whether a block is short enough to show open without being asked.
fn short(text: &str) -> bool {
    text.len() <= 240 && text.lines().count() <= 3
}

fn clock(time: u64) -> String {
    let seconds = time / 1000;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        (seconds / 3600) % 24,
        (seconds / 60) % 60,
        seconds % 60,
        time % 1000
    )
}

/// A game's transcript: loaded, then followed as it grows, while `game` names it.
#[derive(Clone, Copy, PartialEq)]
pub struct Feed {
    pub timeline: Signal<Timeline>,
    notes: Signal<Notes>,
    pub error: Signal<Option<String>>,
    pub ready: Signal<bool>,
}

pub fn use_feed(game: Memo<Option<String>>, game_notes: Option<Signal<Notes>>) -> Feed {
    // On the standalone transcript page the table isn't already following the notes.
    let notes = use_signal(Notes::default);
    let mut collect = game_notes.is_none().then_some(notes);
    let mut timeline = use_signal(Timeline::default);
    let mut error = use_signal(|| None::<String>);
    let mut ready = use_signal(|| false);
    let mut loaded = use_signal(|| None::<String>);
    let account = crate::account::use_account();
    use_resource(move || {
        let _ = account.name();
        let game = game();
        async move {
            let Some(game) = game else { return };
            if loaded.peek().as_ref() != Some(&game) {
                timeline.set(Timeline::default());
                if let Some(notes) = &mut collect {
                    notes.set(Notes::default());
                }
                ready.set(false);
                error.set(None);
                loaded.set(Some(game.clone()));
            }
            let token = crate::session::seats(&game)
                .first()
                .map(|s| s.token.clone());
            match refresh(timeline, collect, &game, token.as_deref()).await {
                Ok(()) => {
                    error.set(None);
                    ready.set(true);
                }
                Err(e) => {
                    error.set(Some(e.to_string()));
                    return;
                }
            }
            let (send, mut receive) = futures_channel::mpsc::unbounded();
            let changed = async {
                while receive.next().await.is_some() {
                    // Coalesce streaming token bursts into one page fetch and render.
                    crate::platform::sleep(150).await;
                    while receive.try_recv().is_ok() {}
                    match refresh(timeline, collect, &game, token.as_deref()).await {
                        Ok(()) => error.set(None),
                        Err(e) => error.set(Some(e.to_string())),
                    }
                }
            };
            let feed = api::watch_transcript(&game, token.as_deref(), move |_| {
                let _ = send.unbounded_send(());
            });
            futures_util::future::join(feed, changed).await;
        }
    });
    Feed {
        timeline,
        notes: game_notes.unwrap_or(notes),
        error,
        ready,
    }
}

/// What of a transcript is shown: one seat's or all, and which kinds of block.
#[derive(Clone, Copy, PartialEq)]
pub struct Show {
    seat: Signal<Option<u8>>,
    reasoning: Signal<bool>,
    inputs: Signal<bool>,
    tools: Signal<bool>,
    expand: Signal<bool>,
    follow: Signal<bool>,
}

pub fn use_show() -> Show {
    Show {
        seat: use_signal(|| None),
        reasoning: use_signal(|| true),
        inputs: use_signal(|| true),
        tools: use_signal(|| true),
        expand: use_signal(|| false),
        follow: use_signal(|| true),
    }
}

impl Show {
    fn blocks(&self, timeline: &Timeline) -> Vec<(Rc<Block>, Option<Rc<Block>>)> {
        let (seat, reasoning, inputs, tools) = (
            (self.seat)(),
            (self.reasoning)(),
            (self.inputs)(),
            (self.tools)(),
        );
        paired(
            timeline
                .blocks
                .iter()
                .filter(|b| seat.is_none_or(|s| b.seat == s || b.kind == Kind::Game))
                .filter(|b| reasoning || b.kind != Kind::Reasoning)
                .filter(|b| inputs || !matches!(b.kind, Kind::Observation | Kind::System))
                .filter(|b| tools || !matches!(b.kind, Kind::Call | Kind::Result))
                .cloned()
                .collect(),
        )
    }
}

/// The agents in a transcript, by seat.
fn agents(timeline: &Timeline) -> BTreeMap<u8, String> {
    (timeline.blocks.iter())
        .filter(|b| b.kind != Kind::Game)
        .map(|b| (b.seat, b.agent.clone()))
        .collect()
}

/// Keeps the newest block in sight while `follow` is on: `script` scrolls to it.
fn use_follow(feed: Feed, show: Show, script: &'static str) {
    use_effect(move || {
        let _ = feed.timeline.read().next;
        if (show.follow)() {
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            document::eval(script);
            #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
            let _ = script;
        }
    });
}

/// Scrolls every transcript that scrolls by itself (`data-trace-scroll`) to its end.
const SCROLL_OWN: &str = "requestAnimationFrame(() => { for (const e of document.querySelectorAll('[data-trace-scroll]')) e.scrollTop = e.scrollHeight; })";

/// Scrolls the page to its transcript's end.
const SCROLL_PAGE: &str =
    "document.querySelector('[data-trace-end]')?.scrollIntoView({block:'end'})";

const DESCRIPTION: &str = "Everything each model was given and everything it returned, in order: its system prompt, prompts, reasoning, replies, tool calls and what they returned, with the game's events. Long inputs and results are folded; open them, or expand everything. Transcripts may reveal hidden cards. Reasoning appears when the model provides it. Times are UTC.";

#[component]
pub fn TranscriptPage(id: String) -> Element {
    let game = use_signal(move || id);
    let feed = use_feed(use_memo(move || Some(game())), None);
    let show = use_show();
    use_follow(feed, show, SCROLL_PAGE);
    // An official account's game is shown on that account's page.
    let lobby = crate::lobby::use_lobby().lobby;
    let back = match game().strip_prefix(OFFICIAL_GAME_PREFIX) {
        None => Route::Game { id: game() },
        Some(official) => (lobby.read().iter().flat_map(|l| &l.official))
            .find(|a| a.game.as_ref().is_some_and(|g| g.id == official))
            .map_or(Route::Lobby {}, |a| Route::OnlineAccount {
                account: a.id.clone(),
            }),
    };
    rsx! {
        document::Title { "Agent transcript · Dominion" }
        document::Style { "{CSS}" }
        Full { feed, show, eyebrow: "Game {game}",
            Link { class:"button copper",to:back,"Back to game" }
        }
    }
}

/// What a series' coaches were given and said, each round's once it is over.
#[component]
pub fn CoachesPage(id: String) -> Element {
    let series = use_signal(move || id);
    let feed = use_feed(
        use_memo(move || Some(format!("{COACHES_PREFIX}{series}"))),
        None,
    );
    let show = use_show();
    use_follow(feed, show, SCROLL_PAGE);
    rsx! {
        document::Title { "Coaches' transcript · Dominion" }
        document::Style { "{CSS}" }
        if series.read().starts_with('r') {
            Full { feed, show, eyebrow: "Round robin {series}", title: "Coaches' Transcript",
                Link { class: "button copper", to: Route::RoundRobin { id: series() }, "Back to round robin" }
            }
        } else {
            Full { feed, show, eyebrow: "Series {series}", title: "Coaches' Transcript",
                Link { class: "button copper", to: Route::Series { id: series() }, "Back to series" }
            }
        }
    }
}

/// The whole transcript: the seats and what is shown beside the timeline. `children` is
/// the way back to what it is of.
#[component]
fn Full(
    feed: Feed,
    show: Show,
    eyebrow: String,
    #[props(default = "Agent Transcript".into())] title: String,
    children: Element,
) -> Element {
    rsx! {
        section { class:"agent-transcript",
            header { class:"transcript-heading",
                div {
                    p { class:"transcript-eyebrow", "{eyebrow}" }
                    h1 { "{title}" }
                    p { class:"transcript-description", "{DESCRIPTION}" }
                }
                {children}
            }
            usage::Panel { feed, show }
            div { class:"transcript-body",
                aside { class:"transcript-side",
                    opening::KingdomAnalysis { feed, show }
                    section { class:"panel", role:"group", "aria-label":"Seats",
                        h3 { "Seats" }
                        Seats { feed, show }
                    }
                    section { class:"panel", role:"group", "aria-label":"Show",
                        h3 { "Show" }
                        Switch { label:"Reasoning", on:show.reasoning }
                        Switch { label:"Prompts", on:show.inputs }
                        Switch { label:"Tool calls and results", on:show.tools }
                        Switch { label:"Expand everything", on:show.expand }
                        Switch { label:"Follow latest", on:show.follow }
                    }
                }
                section { class:"panel transcript-main",
                    h3 { "Timeline" }
                    Entries { feed, show }
                    div {"data-trace-end":"", "aria-hidden":"true"}
                }
            }
        }
    }
}

#[component]
fn Seats(feed: Feed, show: Show) -> Element {
    let mut selected = show.seat;
    let agents = agents(&feed.timeline.read());
    rsx! {
        div { class:"transcript-seats",
            button { class:if selected().is_none(){"toggle on"}else{"toggle"}, "aria-pressed":"{selected().is_none()}", onclick:move |_|selected.set(None), "All seats" }
            for (seat,name) in agents {
                button { key:"{seat}", class:if selected()==Some(seat){"toggle on"}else{"toggle"}, "aria-pressed":"{selected()==Some(seat)}", style:"--seat: var(--seat-{seat % 6})", onclick:move |_|selected.set(Some(seat)),
                    span { class:"seat-dot" } "P{seat+1} · {name}"
                }
            }
        }
    }
}

#[component]
fn TraceRow(block: Rc<Block>, result: Option<Rc<Block>>, expand: bool) -> Element {
    rsx! {
        li {
            class: format!("trace-block trace-{:?}", block.kind).to_lowercase(),
            style: "--seat: var(--seat-{block.seat % 6})",
            time { "{clock(block.time)}" }
            div { class: "trace-content",
                if block.kind == Kind::Game {
                    p { class: "trace-game-line", span { class: "trace-kind", "Game" } "{block.text}" }
                } else {
                    header {
                        span { class: "trace-kind", if result.is_some() { "Tool call and result" } else { "{label(block.kind)}" } }
                        span { class:"trace-agent", span { class:"seat-dot" }
                            if let Some(e) = &block.evaluation { "P{block.seat+1} · {e.analyst} · {analyst::title(e.turn)}" } else { "P{block.seat+1} · {block.agent}" }}
                    }
                    if let Some(e) = &block.evaluation {
                        span { class: "trace-lines", "{analyst::status(e.delivery, block.seat)}" }
                    }
                    if block.kind == Kind::Call {
                        div { class: "trace-call-body",
                            BlockBody { block: block.clone(), expand }
                        }
                    } else {
                        BlockBody { block: block.clone(), expand }
                    }
                    if let Some(result) = result {
                        div { class: "trace-result trace-paired",
                            span { class: "trace-kind", "Result" }
                            span { class: "trace-lines", " · {took(result.time.saturating_sub(block.time))}" }
                            BlockBody { block: result, expand }
                        }
                    }
                }
            }
        }
    }
}

/// The timeline, with what is wrong or why it is empty.
#[component]
fn Entries(feed: Feed, show: Show) -> Element {
    let (error, ready, expand) = ((feed.error)(), (feed.ready)(), (show.expand)());
    let blocks = use_memo(move || Rc::new(show.blocks(&feed.timeline.read())))();
    rsx! {
        if let Some(message)=error.clone() { p {class:"transcript-error",role:"alert","{message}"} }
        if !ready && error.is_none() {p {class:"transcript-empty",role:"status","Loading transcript…"}}
        if ready && blocks.is_empty() {p {class:"transcript-empty",role:"status","Waiting for agent activity. New output will appear here automatically."}}
        ol {class:"transcript-timeline", "aria-label":"Agent activity",
            for (block, result) in blocks.iter() {
                TraceRow {
                    key: "{block.sequence}",
                    block: block.clone(),
                    result: result.clone(),
                    expand,
                }
            }
        }
    }
}

/// The transcript beside the game's chat: a seat to follow and the timeline, and the
/// whole transcript over the page on asking.
#[component]
pub fn AgentsPane(feed: Feed, show: Show, game: String) -> Element {
    let mut full = use_signal(|| false);
    let mut selected = show.seat;
    let agents = agents(&feed.timeline.read());
    use_follow(feed, show, SCROLL_OWN);
    rsx! {
        style { {CSS} }
        div { class: "transcript-pane",
            div { class: "transcript-pane-bar",
                if agents.len() > 1 {
                    select { "aria-label": "Seat",
                        value: selected().map_or(String::new(), |s| s.to_string()),
                        onchange: move |e| selected.set(e.value().parse().ok()),
                        option { value: "", "All seats" }
                        for (seat, name) in agents {
                            option { key: "{seat}", value: "{seat}", "P{seat + 1} · {name}" }
                        }
                    }
                }
                button { class: "toggle", "data-action": "transcript-full", "aria-haspopup": "dialog",
                    title: "The whole transcript, over the game",
                    onclick: move |e| { e.stop_propagation(); full.set(true); },
                    "Full screen"
                }
            }
            div { class: "transcript-pane-scroll", "data-trace-scroll": "",
                Entries { feed, show }
            }
        }
        if full() {
            dialog { class: "transcript-full", "data-trace-scroll": "", "aria-label": "Agent transcript",
                onmounted: move |_| {
                    #[cfg(all(feature = "web", target_arch = "wasm32"))]
                    document::eval(&format!("document.querySelector('dialog.transcript-full')?.showModal(); {SCROLL_OWN}"));
                },
                onkeydown: move |e| { if e.key() == Key::Escape { e.prevent_default(); full.set(false); } },
                onclick: move |e| e.stop_propagation(),
                Full { feed, show, eyebrow: "Game {game}",
                    button { class: "copper", "data-action": "transcript-close", autofocus: true,
                        onclick: move |_| full.set(false), "Close" }
                }
            }
        }
    }
}

/// An assessment on the chart: where it falls across the game, what it judged and what
/// its point says when pointed at.
#[derive(Clone, PartialEq)]
struct Judged {
    across: f64,
    standing: Standing,
    seq: usize,
    title: String,
}

/// An assessment picked on the chart: its seat and its log entry.
type Picked = Signal<Option<(u8, usize)>>;

/// The height of one level's band, in the chart's 100 units.
const BAND: f64 = 100.0 / Standing::LEVELS.len() as f64;

/// The most turn numbers written under the chart.
const TURN_LABELS: usize = 10;

/// How far across the chart "now" is written: no turn number from there on.
const NOW_FROM: f64 = 0.86;

/// Brings the picked assessment into sight once it is drawn.
fn show_picked() {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    document::eval(
        "requestAnimationFrame(() => requestAnimationFrame(() => document.querySelector('.agent-notes [data-picked]')?.scrollIntoView({block: 'nearest'})))",
    );
}

/// How one agent has judged its own game, assessment by assessment: each a point on the
/// seven steps from far behind to far ahead, in its step's colour, across the game's
/// turns with now at the right edge. A point picks its assessment below.
#[component]
fn StandingChart(
    seat: u8,
    points: Vec<Judged>,
    rounds: Vec<(f64, u32)>,
    picked: Picked,
) -> Element {
    let mut picked = picked;
    if points.is_empty() {
        return rsx! {};
    }
    let height = |standing: Standing| 50.0 - BAND * f64::from(standing.level().unwrap_or(0));
    let step = rounds.len().div_ceil(TURN_LABELS).max(1);
    let rounds: Vec<(f64, u32)> = rounds.into_iter().step_by(step).collect();
    let last = points.len() - 1;
    rsx! {
        figure { class: "standing-chart",
            div { class: "standing-levels", "aria-hidden": "true",
                for level in Standing::LEVELS {
                    span { key: "{level.word()}", "{level.word()}" }
                }
            }
            div { class: "standing-plot",
                svg { "viewBox": "0 0 100 100", "preserveAspectRatio": "none", "aria-hidden": "true",
                    defs {
                        linearGradient { id: "standing-fade-{seat}", "gradientUnits": "userSpaceOnUse",
                            x1: "0", y1: "0", x2: "0", y2: "100",
                            for level in Standing::LEVELS {
                                stop { key: "{level.word()}", class: "{level.class()}", offset: "{height(level):.2}%" }
                            }
                        }
                    }
                    for level in Standing::LEVELS.into_iter().filter(|level| *level != Standing::Even) {
                        rect { key: "{level.word()}", class: "standing-band {level.class()}",
                            x: "0", y: "{height(level) - BAND / 2.0:.2}", width: "100", height: "{BAND:.2}" }
                    }
                    line { class: "standing-even-line", x1: "0", y1: "50", x2: "100", y2: "50" }
                    for (across, number) in rounds.iter() {
                        line { key: "{number}", class: "standing-rule",
                            x1: "{across * 100.0:.2}", y1: "0", x2: "{across * 100.0:.2}", y2: "100" }
                    }
                    polyline { stroke: "url(#standing-fade-{seat})",
                        points: (points.iter())
                            .map(|p| format!("{:.2},{:.2}", p.across * 100.0, height(p.standing)))
                            .collect::<Vec<_>>()
                            .join(" ") }
                }
                for (i, p) in points.iter().cloned().enumerate() {
                    button { key: "{p.seq}",
                        class: "standing-point {p.standing.class()}",
                        class: if i == last { "latest" },
                        class: if picked() == Some((seat, p.seq)) { "on" },
                        style: "left: {p.across * 100.0:.2}%; top: {height(p.standing):.2}%",
                        title: "{p.title}",
                        "aria-label": "{p.title}",
                        "aria-pressed": "{picked() == Some((seat, p.seq))}",
                        onclick: move |e| {
                            e.stop_propagation();
                            let pick = Some((seat, p.seq));
                            picked.set(if picked() == pick { None } else { pick });
                            show_picked();
                        },
                    }
                }
            }
            span { class: "standing-axis", "aria-hidden": "true", "turn" }
            div { class: "standing-turns", "aria-hidden": "true",
                for (across, number) in rounds.iter().filter(|(across, _)| *across < NOW_FROM) {
                    span { key: "{number}", style: "left: {across * 100.0:.2}%", "{number}" }
                }
                span { class: "standing-now", "now" }
            }
        }
    }
}

/// One thing an agent said, as its seat's notes list it.
#[derive(Clone, PartialEq)]
struct Entry {
    seq: usize,
    when: String,
    /// The move it explains.
    action: Option<String>,
    standing: Option<Standing>,
    text: String,
}

/// One kind of a seat's notes, `entries` newest first: the latest, then
/// `children` (the assessments' chart), the earlier ones folded under them. An earlier
/// one picked on the chart unfolds them.
#[component]
fn Said(
    kind: NoteKind,
    seat: u8,
    entries: Vec<Entry>,
    picked: Picked,
    children: Element,
) -> Element {
    let mut picked = picked;
    let mut unfolded = use_signal(|| false);
    let Some((latest, earlier)) = entries.split_first() else {
        return rsx! {};
    };
    let is_picked = |e: &Entry| kind == NoteKind::Read && picked() == Some((seat, e.seq));
    let open = unfolded() || earlier.iter().any(is_picked);
    let line = |e: &Entry| {
        rsx! {
            if let Some(action) = &e.action { span { class: "agent-note-move", "{action}" } }
            if let Some(standing) = e.standing {
                span { class: "standing {standing.class()}", "{standing.word()}" }
            }
            span { class: "agent-note-when", "{e.when}" }
        }
    };
    rsx! {
        section { class: "agent-note-kind", "data-note": "{kind.label()}",
            div { class: "agent-note-entry", "data-picked": is_picked(latest).then_some(""),
                header { b { "{kind.label()}" } {line(latest)} }
                if kind == NoteKind::Plan && !short(&latest.text) {
                    details { class: "agent-note", key: "{latest.seq}",
                        summary { "Full plan" span { " · {summary(&latest.text).0}" } }
                        {analyst::sheet(&latest.text)}
                    }
                } else if !latest.text.is_empty() {
                    p { class: "agent-note", "{latest.text}" }
                }
            }
            {children}
            if !earlier.is_empty() {
                button { class: "agent-note-more", "aria-expanded": "{open}",
                    onclick: move |e| {
                        e.stop_propagation();
                        if open && kind == NoteKind::Read { picked.set(None); }
                        unfolded.set(!open);
                    },
                    if open { "Hide earlier" } else { "{earlier.len()} earlier" }
                }
            }
            if open {
                ol { class: "agent-note-earlier",
                    for e in earlier {
                        li { key: "{e.seq}", class: "agent-note-entry", "data-picked": is_picked(e).then_some(""),
                            header { {line(e)} }
                            if !e.text.is_empty() { p { class: "agent-note", "{e.text}" } }
                        }
                    }
                }
            }
        }
    }
}

/// What the agents said with their moves, over their transcript. A card an agent, in
/// the colour of how it now judges its game: its assessment, with its assessments
/// charted across the turns, then its plan and why it made its last move, every one with
/// the turn it is from and the earlier ones under it. A game looked back at has them as
/// they stood at the point shown. Nothing for a game whose agents said none of it.
#[component]
pub fn AgentNotes(feed: Feed, show: Show) -> Element {
    let ctx = crate::game::use_game();
    let picked: Picked = use_signal(|| None);
    let log_key = use_memo(move || {
        let st = ctx.state.read();
        (st.log_gen, st.log.len())
    });
    let turns = use_memo(move || {
        let _ = log_key();
        Rc::new(Turns::of(&ctx.state.peek().log))
    })();
    let end = use_memo(move || {
        let _ = log_key();
        ctx.offers
            .read()
            .looking_back()
            .then(|| ctx.state.peek().log_from())
    })();
    let whole = ctx.notes.read();
    let past = end.map(|end| whole.before(end));
    let notes = past.as_ref().unwrap_or(&whole);
    let seats = notes.agents();
    let when = |n: &Note| turns.name(n.seq, n.seat).unwrap_or_default();
    let ago = |n: &Note| match turns.since(n.seq, n.seat) {
        0 => String::new(),
        1 => " · 1 turn ago".into(),
        turns => format!(" · {turns} turns ago"),
    };
    let entries = |seat: u8, kind: NoteKind| -> Vec<Entry> {
        let entry = |(i, n): (usize, &Note)| Entry {
            seq: n.seq,
            when: match (kind, i) {
                (NoteKind::Plan, 0) => format!("since {}", when(n)),
                (NoteKind::Read, 0) => format!("as of {}{}", when(n), ago(n)),
                _ => when(n),
            },
            action: (kind == NoteKind::Why).then(|| n.action.clone()),
            standing: n.standing,
            text: n.text.clone(),
        };
        notes.of(seat, kind).rev().enumerate().map(entry).collect()
    };
    let judged = |(across, n): (f64, &Note)| {
        let standing = n.standing?;
        let said = if n.text.is_empty() {
            String::new()
        } else {
            format!("\n{}", n.text)
        };
        Some(Judged {
            across,
            standing,
            seq: n.seq,
            title: format!("{}: {}{said}", when(n), standing.word()),
        })
    };
    let mut charted: HashMap<u8, Vec<Judged>> = (notes.standings(&turns).into_iter())
        .map(|(seat, points)| (seat, points.into_iter().filter_map(judged).collect()))
        .collect();
    let now = |seat: u8| {
        let last = notes.of(seat, NoteKind::Read).last();
        last.and_then(|n| n.standing)
            .map(Standing::class)
            .unwrap_or_default()
    };
    let rounds = turns.rounds();
    rsx! {
        style { {CSS} }
        if end.is_none() || !seats.is_empty() {
            opening::KingdomAnalysis { feed, show, end }
        }
        if seats.is_empty() {
            if !whole.agents().is_empty() {
                p { class: "agent-notes agent-notes-none", "The agents have said nothing yet." }
            }
        } else {
            div { class: "agent-notes",
                for (seat, agent) in seats.iter().map(|(seat, agent)| (*seat, agent.clone())) {
                    section { key: "{seat}", class: "agent-note-seat {now(seat)}", "data-seat": "{seat}",
                        span { class: "trace-agent", style: "--seat: var(--seat-{seat % 6})",
                            span { class: "seat-dot" } "P{seat + 1} · {agent}"
                        }
                        Said { kind: NoteKind::Read, seat, entries: entries(seat, NoteKind::Read), picked,
                            StandingChart { seat, points: charted.remove(&seat).unwrap_or_default(), rounds: rounds.clone(), picked }
                        }
                        for kind in [NoteKind::Plan, NoteKind::Why] {
                            Said { key: "{kind.label()}", kind, seat, entries: entries(seat, kind), picked }
                        }
                        {analyst::evaluations(&notes.evaluations, seat)}
                    }
                }
            }
        }
    }
}

fn render_body(kind: Kind, text: &str, expand: bool) -> Element {
    let (first, lines) = summary(text);
    let open = expand || short(text);
    match kind {
        Kind::System => rsx! {
            details { open: expand, summary { "{lines} lines" } pre { "{text}" } }
        },
        Kind::Observation => rsx! {
            details { open: expand, summary { "{first}" span { class:"trace-lines", " · {lines} lines" } } pre { "{text}" } }
        },
        Kind::Result | Kind::Call if !short(text) => rsx! {
            details { open, summary { "{first}" span { class:"trace-lines", " · {lines} lines" } } pre { "{text}" } }
        },
        Kind::Action => rsx! { pre { {expand_card_name_forms(text).into_owned()} } },
        _ => rsx! { pre { "{text}" } },
    }
}

#[component]
fn BlockBody(block: Rc<Block>, expand: bool) -> Element {
    render_body(block.kind, &block.text, expand)
}

#[cfg(test)]
#[component]
fn Body(kind: Kind, text: String, expand: bool) -> Element {
    render_body(kind, &text, expand)
}

#[component]
fn Switch(label: String, on: Signal<bool>) -> Element {
    let mut on = on;
    rsx! {
        label { class: "transcript-switch-row",
            "{label}"
            crate::lobby::Switch { on: on(), onclick: move |_| on.toggle() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dominion_protocol::transcript::TranscriptInput;

    #[test]
    fn saved_action_labels_render_card_name_forms() {
        for (kind, expected) in [
            (Kind::Action, "Tunnel: gain a Gold"),
            (Kind::Message, "Tunnel: gain [^nGold]"),
        ] {
            let mut dom = VirtualDom::new_with_props(
                Body,
                BodyProps {
                    kind,
                    text: "Tunnel: gain [^nGold]".into(),
                    expand: false,
                },
            );
            assert!(dom.rebuild_to_vec().edits.iter().any(|edit| {
                matches!(edit, dioxus::dioxus_core::Mutation::CreateTextNode { value, .. } if value == expected)
            }));
        }
    }

    pub(super) fn entry(
        sequence: u64,
        time: u64,
        seat: u8,
        kind: Kind,
        block: &str,
        text: &str,
        append: bool,
    ) -> TranscriptEntry {
        TranscriptEntry {
            sequence,
            seat,
            agent: format!("Agent {seat}"),
            activity: TranscriptInput {
                usage: Default::default(),
                evaluation: None,
                batch: None,
                attempt: "attempt".into(),
                offset: sequence,
                time,
                kind,
                block: block.into(),
                text: text.into(),
                append,
            },
        }
    }

    #[test]
    fn kingdom_analysis_shows_the_selected_players_opening_after_updates() {
        use dioxus::dioxus_core::Mutation;
        let mut dom = VirtualDom::new(|| {
            let page = Page {
                entries: vec![
                    entry(1, 1, 0, Kind::Reasoning, "r", "Other seat", false),
                    entry(2, 2, 1, Kind::Action, "a", "Look up Village", false),
                    entry(3, 3, 1, Kind::Reasoning, "r", "Compare openings", false),
                    entry(4, 4, 1, Kind::Message, "m", "Build for draw", false),
                    entry(5, 5, 1, Kind::Plan, "p", "Village engine\n\nOpen ", false),
                    entry(6, 5, 1, Kind::Plan, "p", "Smithy and Silver.", true),
                    entry(7, 6, 1, Kind::Action, "buy", "Buy Village", false),
                    entry(8, 7, 1, Kind::Game, "game/3", "Bought", false),
                    entry(9, 8, 1, Kind::Reasoning, "r2", "Later reasoning", false),
                    entry(10, 9, 1, Kind::Plan, "p2", "New plan", false),
                    entry(11, 10, 1, Kind::Action, "buy2", "Buy Gold", false),
                    entry(
                        12,
                        11,
                        1,
                        Kind::Result,
                        "advice",
                        "Opening analyst (initial kingdom): Prioritize trashing.\n\nDECISION",
                        false,
                    ),
                    entry(
                        13,
                        12,
                        1,
                        Kind::Result,
                        "update",
                        "Strategy analyst (turn 5): Start greening.\n\nDECISION",
                        false,
                    ),
                ],
                next: 13,
                more: false,
            };
            let notes = use_signal(|| {
                let mut notes = Notes::default();
                notes.merge_transcript(&page);
                notes
            });
            let timeline = use_signal(|| {
                let mut timeline = Timeline::default();
                timeline.merge(page);
                timeline
            });
            let feed = Feed {
                timeline,
                notes,
                error: use_signal(|| None),
                ready: use_signal(|| true),
            };
            let show = Show {
                seat: use_signal(|| Some(1)),
                reasoning: use_signal(|| false),
                ..use_show()
            };
            rsx! { opening::Openings { feed, show } }
        });
        let edits = dom.rebuild_to_vec().edits;
        let text: Vec<_> = edits
            .iter()
            .filter_map(|e| match e {
                Mutation::CreateTextNode { value, .. } => Some(value.as_str()),
                _ => None,
            })
            .collect();
        for shown in [
            "Village engine",
            "Open Smithy and Silver.",
            "Build for draw",
            "Compare openings",
            "Prioritize trashing.",
        ] {
            assert!(text.contains(&shown), "{text:?}");
        }
        for hidden in [
            "Other seat",
            "Later reasoning",
            "New plan",
            "Start greening.",
        ] {
            assert!(!text.contains(&hidden), "{text:?}");
        }
    }

    #[test]
    fn replay_deduplicates_deltas_and_snapshots_without_losing_action_order() {
        let mut model = Timeline::default();
        let entries = vec![
            entry(1, 1, 0, Kind::Reasoning, "thought", "Buy ", true),
            entry(2, 2, 0, Kind::Reasoning, "thought", "Silver", true),
            entry(3, 3, 0, Kind::Reasoning, "thought", "Buy Silver", false),
            entry(4, 4, 0, Kind::Action, "action", "Buy Silver ($3)", false),
        ];
        let page = Page {
            entries,
            next: 4,
            more: false,
        };
        model.merge(page.clone());
        model.merge(page);
        assert_eq!(model.blocks.len(), 2);
        assert_eq!(model.blocks[0].text, "Buy Silver");
        assert_eq!(model.blocks[1].kind, Kind::Action);
    }

    #[test]
    fn results_are_shown_with_their_calls() {
        let mut model = Timeline::default();
        model.merge(Page {
            entries: vec![
                entry(1, 1, 0, Kind::Call, "call/c1", "state", false),
                entry(2, 2, 0, Kind::Action, "action-2", "Play Treasures", false),
                entry(3, 3, 0, Kind::Result, "result/c1", "STATUS", false),
                entry(4, 4, 0, Kind::Call, "r1/call/2", "answer", false),
                entry(5, 5, 0, Kind::Result, "r1/result/2", "GAME", false),
                entry(6, 6, 0, Kind::Result, "result/orphan", "lost", false),
                entry(7, 7, 0, Kind::Call, "call/c2", "wait", false),
            ],
            next: 7,
            more: false,
        });
        let shown: Vec<_> = paired(model.blocks)
            .into_iter()
            .map(|(b, r)| (b.text.clone(), r.map(|r| r.text.clone())))
            .collect();
        assert_eq!(
            shown,
            [
                ("state".into(), Some("STATUS".into())),
                ("Play Treasures".into(), None),
                ("answer".into(), Some("GAME".into())),
                ("lost".into(), None),
                ("wait".into(), None),
            ]
        );
    }

    #[test]
    fn delayed_uploads_sort_by_capture_time_and_seats_do_not_share_blocks() {
        let mut model = Timeline::default();
        model.merge(Page {
            entries: vec![entry(1, 20, 0, Kind::Action, "a", "Action", false)],
            next: 1,
            more: false,
        });
        model.merge(Page {
            entries: vec![
                entry(2, 10, 1, Kind::Reasoning, "a", "Earlier reasoning", false),
                entry(3, 30, 0, Kind::Action, "a", "Corrected action", false),
            ],
            next: 3,
            more: false,
        });
        assert_eq!(model.blocks.len(), 2);
        assert_eq!(model.blocks[0].text, "Earlier reasoning");
        assert_eq!(model.blocks[1].text, "Corrected action");
    }
}
