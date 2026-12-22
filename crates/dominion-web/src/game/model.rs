//! A seat a person and a model share (README "Sharing a seat with a model"). `Models`
//! keeps the game's such seats as the viewer may see them and tells the page's state who
//! answers the seat shown. `SeatPane` lists them, the viewer's own first, each with whose
//! it is and who plays it, and under the list is everything the viewer does with the one
//! picked: its switch (who answers its decisions: its model, the viewer, and where the
//! game's source can stop its agent, `Standby`, nobody), what its model wrote for whoever
//! holds it or what it was told, a line to ask or tell it, an agent to advise the viewer
//! at a seat with none or to play it for them. Every source's server says what the
//! viewer may do with a seat (`ModelSeat`), so nothing here asks which source it is.
use super::state::Hold;
use super::{GameState, Offers, use_game};
use crate::account::use_account;
use crate::lobby::agent_picker::AgentPicker;
use crate::lobby::use_lobby;
use crate::{api, platform};
use dioxus::prelude::*;
use dominion_protocol::api::{
    AdviseMode, Aside as Asked, ModelAction, ModelNote, ModelRequest, ModelSeat,
};
use dominion_protocol::lobby::AgentSelection;
use dominion_protocol::view::Answer;

const CSS: &str = include_str!("../../assets/model.css");

/// A game's seats with a model at them, as the viewer may see them, and what the viewer
/// does with them.
#[derive(Clone, Copy, PartialEq)]
pub struct Models {
    pub seats: Signal<Vec<ModelSeat>>,
    pub busy: Signal<bool>,
    pub error: Signal<Option<String>>,
    pub act: Callback<(u8, ModelAction)>,
    /// Several things done to a seat one after the other, until one is refused.
    pub run: Callback<(u8, Vec<ModelAction>)>,
    /// The decision the viewer last answered for a seat they hold, which a reading of
    /// the seat from before the answer still carries.
    pub answered: Signal<Option<String>>,
}

impl Models {
    /// The seat the viewer shares with a model, or may: their own with one attached or
    /// to attach, or a model's they hold where the page shows that seat's own view.
    pub fn shared(&self, shown: Option<u8>) -> Option<ModelSeat> {
        let seats = self.seats.read();
        let found = (seats.iter()).find(|s| Some(s.seat) == shown && (s.own || s.holding));
        found.cloned()
    }

    /// The seats the viewer may see into, their own first: every one with a model at
    /// it, and their own where one may be attached.
    pub fn listed(&self) -> Vec<ModelSeat> {
        let mut listed = self.seats.read().clone();
        listed.sort_by_key(|s| !s.own);
        listed
    }

    /// The models' own seats the viewer holds: each is played where its view is shown.
    pub fn held(&self) -> Vec<ModelSeat> {
        let seats = self.seats.read();
        let held = seats.iter().filter(|s| s.playing.is_some());
        held.cloned().collect()
    }

    /// Answers for the seat `state` shows, where the viewer holds it and its view
    /// carries no decision of their own. Whether it was theirs to answer so.
    pub fn answer(&self, state: Signal<GameState>, answer: Answer) -> bool {
        let st = state.peek();
        let seat = st.view.as_ref().and_then(|v| v.seat);
        let (Some(seat), Hold::Taken { .. }) = (seat, &st.hold) else {
            return false;
        };
        let mut answered = self.answered;
        answered.set(Some(answer.decision.clone()));
        self.act.call((seat, ModelAction::Answer { answer }));
        true
    }
}

/// Who answers the seat shown, given the seats with models and the decision just answered.
fn hold_of(seats: &[ModelSeat], shown: Option<u8>, answered: Option<&str>) -> Hold {
    match seats.iter().find(|s| Some(s.seat) == shown) {
        Some(s) if s.own && !s.controlled && !s.attach => Hold::Model,
        Some(ModelSeat {
            holding: true,
            playing: Some(playing),
            ..
        }) => Hold::Taken {
            decision: (playing.decision.clone())
                .filter(|d| Some(d.id.as_str()) != answered)
                .map(Box::new),
            version: playing.version,
        },
        _ => Hold::Served,
    }
}

/// Keeps `game`'s seats with models current for whoever is signed in, and `state` told
/// who answers the seat it shows.
pub fn use_models(
    game: Signal<String>,
    mut state: Signal<GameState>,
    offers: Memo<Offers>,
) -> Models {
    let account = use_account();
    let mut seats = use_signal(Vec::<ModelSeat>::new);
    let mut busy = use_signal(|| false);
    let mut revision = use_signal(|| 0_u64);
    let mut error = use_signal(|| None::<String>);
    let answered = use_signal(|| None::<String>);
    let endpoint = use_memo(move || {
        let signed_in = account.me.read().is_some();
        offers.read().model_controls.clone().filter(|_| signed_in)
    });
    let refresh = use_callback(move |()| {
        spawn(async move {
            let before = *revision.peek();
            let Some(url) = endpoint.peek().clone().filter(|_| !*busy.peek()) else {
                return;
            };
            let result = api::model_seats(&url).await;
            if before != *revision.peek() || *busy.peek() {
                return;
            }
            match result {
                Ok(next) if *seats.peek() != next => seats.set(next),
                Err(e) if matches!(e.status, 401 | 403 | 404) && !seats.peek().is_empty() => {
                    seats.set(Vec::new());
                }
                _ => {}
            }
        });
    });
    use_future(move || async move {
        loop {
            refresh.call(());
            // A seat only offered a model has nothing to follow.
            let quiet = seats.peek().iter().all(|s| s.attach);
            platform::sleep(if quiet { 15000 } else { 2000 }).await;
        }
    });
    // A note, a request and a change of holder all bump the game's version.
    let version = use_memo(move || (state.read().version, endpoint()));
    use_effect(move || {
        version();
        refresh.call(());
    });
    let shown = use_memo(move || state.read().view.as_ref().and_then(|v| v.seat));
    use_effect(move || {
        let hold = hold_of(&seats.read(), shown(), answered.read().as_deref());
        // The view's arrival settles it under the hold kept.
        let _ = version();
        if state.peek().hold != hold {
            state.write().set_hold(hold);
        }
    });
    let run = use_callback(move |(seat, actions): (u8, Vec<ModelAction>)| {
        let Some(url) = endpoint.peek().clone().filter(|_| !*busy.peek()) else {
            return;
        };
        busy.set(true);
        *revision.write() += 1;
        error.set(None);
        let game = game.peek().clone();
        spawn(async move {
            for action in actions {
                let req = ModelRequest {
                    game: game.clone(),
                    seat,
                    action,
                };
                match api::model_action(&url, &req).await {
                    Ok(next) => seats.set(next),
                    Err(e) => {
                        error.set(Some(e.message));
                        break;
                    }
                }
            }
            busy.set(false);
        });
    });
    let act = use_callback(move |(seat, action)| run.call((seat, vec![action])));
    Models {
        seats,
        busy,
        error,
        act,
        run,
        answered,
    }
}

/// How a note stands to the game now: about the decision open, written this turn, or
/// older.
/// How current a note is: about the open decision, of this turn, or passed. An
/// analyst's plan (`latest_plan`: the last of them) stands until its next.
fn freshness(
    note: &ModelNote,
    latest_plan: bool,
    decision: Option<&str>,
    turn: Option<u32>,
) -> &'static str {
    if note.decision.is_some() && note.decision.as_deref() == decision {
        "now"
    } else if latest_plan || (note.turn.is_some() && note.turn == turn) {
        "turn"
    } else {
        "old"
    }
}

/// Whether the model owes the seat's holder something: a note asked for, or an answer
/// to the last thing they asked.
fn awaited(notes: &[ModelNote], requested: bool) -> bool {
    let last = notes.iter().rfind(|n| n.question || n.from.is_none());
    requested || last.is_some_and(|n| n.question)
}

/// What a seat's holder and its model said to each other, the last line last and in
/// view. `writing`: the model, named, owes the next one.
#[component]
fn Notes(notes: Vec<ModelNote>, empty: String, writing: Option<String>) -> Element {
    let ctx = use_game();
    let (decision, turn) = {
        let state = ctx.state.read();
        let view = state.view.as_ref();
        (
            view.and_then(|v| v.decision.as_ref().map(|d| d.id.clone())),
            view.and_then(|v| v.turn.number),
        )
    };
    let count = notes.len() + usize::from(writing.is_some());
    let plan = notes.iter().rposition(|n| n.from.is_some());
    use_effect(use_reactive!(|count| {
        let _ = count;
        document::eval(
            "requestAnimationFrame(() => { const e = document.getElementById('model-notes'); const last = e && e.lastElementChild; if (last) e.scrollTop = last.offsetTop - e.offsetTop; });",
        );
    }));
    rsx! {
        ol { id: "model-notes", class: "model-notes", "data-notes": "{count}",
            if notes.is_empty() && writing.is_none() {
                li { class: "model-note-none", "{empty}" }
            }
            for (i, note) in notes.iter().enumerate() {
                li { key: "{i}", class: "model-note", "data-from": note.from.clone(),
                    "data-asked": note.question.then_some("1"),
                    "data-fresh": freshness(note, plan == Some(i), decision.as_deref(), turn),
                    span { class: "model-note-when",
                        if note.question { "You · " }
                        if let Some(from) = &note.from { "{from} · " }
                        if let Some(turn) = note.turn { "Turn {turn} " }
                    }
                    "{note.text}"
                }
            }
            if let Some(model) = &writing {
                li { class: "model-note-none", "data-writing": "1", "{model} is writing…" }
            }
        }
    }
}

const MODES: [(AdviseMode, &str, &str); 3] = [
    (
        AdviseMode::Off,
        "When I ask",
        "It writes only when you ask.",
    ),
    (
        AdviseMode::Buys,
        "At my buys",
        "It writes once a turn, when you can buy.",
    ),
    (
        AdviseMode::Always,
        "Always",
        "It writes at every decision of yours, often after you have moved on.",
    ),
];

/// Who answers a seat's decisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    Model,
    /// No model is at it and no person holds it.
    Nobody,
    /// Someone other than the viewer.
    Person,
    You,
}

impl At {
    pub fn key(self) -> &'static str {
        match self {
            At::Model => "model",
            At::Nobody => "nobody",
            At::Person => "person",
            At::You => "you",
        }
    }
}

pub fn at(s: &ModelSeat) -> At {
    if s.holding {
        At::You
    } else if s.controlled {
        At::Person
    } else if s.attach {
        At::Nobody
    } else {
        At::Model
    }
}

/// What a seat's row says after its name: who plays it.
pub fn standing(s: &ModelSeat) -> String {
    match (at(s), s.own, &s.agent) {
        (At::You, true, Some(agent)) => format!("You play, {agent} advises"),
        (At::You, true, None) => "You play, no agent".into(),
        (At::You, false, _) => "You play it".into(),
        (At::Model, true, Some(agent)) => format!("{agent} plays for you"),
        (At::Model, ..) => "Plays itself".into(),
        (At::Person, ..) => "A person plays it".into(),
        (At::Nobody, ..) => "Nobody plays it".into(),
    }
}

/// The name of the pane's tab: of one seat, or of several.
pub fn tab_name(seats: usize) -> &'static str {
    if seats > 1 { "Seats" } else { "Seat" }
}

/// What a game's source lets the viewer do with the agent at the seat shown besides
/// sharing the seat with it: stop it, and send the one stopped back.
#[derive(Clone, PartialEq)]
pub struct Standby {
    /// An agent is at the seat and may be stopped.
    pub running: bool,
    /// The agent stopped, which alone may play the game on.
    pub stopped: Option<String>,
    pub busy: bool,
    pub error: Option<String>,
    pub stop: Callback<()>,
    pub start: Callback<()>,
}

/// What picking a choice of a seat's switch does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Take,
    Release,
    Stop,
    Start,
}

/// One choice of a seat's switch: who would answer its decisions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub at: At,
    pub label: String,
    pub on: bool,
    /// None: it can't be picked now.
    pub pick: Option<Pick>,
}

/// A seat's switch: who answers its decisions now, among those who could. `standby` is
/// the source's agent for this seat where it offers one: whether it runs, and the one
/// stopped.
pub fn switch(s: &ModelSeat, standby: Option<(bool, Option<&str>)>) -> Vec<Segment> {
    let now = at(s);
    let stopped = standby.and_then(|(_, stopped)| stopped);
    let mut out = Vec::new();
    let model = match s.attach {
        false => Some(s.agent.clone().unwrap_or_else(|| s.name.clone())),
        true => stopped.map(str::to_string),
    };
    if let Some(label) = model {
        let pick = match now {
            At::You if !s.attach => Some(Pick::Release),
            At::You | At::Nobody => stopped.map(|_| Pick::Start),
            At::Model | At::Person => None,
        };
        out.push(Segment {
            at: At::Model,
            label,
            on: now == At::Model,
            pick,
        });
    }
    // Whoever holds a seat keeps it when its agent stops: only a seat left to its model
    // can be left to nobody.
    if let Some((running, _)) = standby
        && matches!(now, At::Model | At::Nobody)
    {
        out.push(Segment {
            at: At::Nobody,
            label: "Paused".into(),
            on: now == At::Nobody,
            pick: (now == At::Model && running).then_some(Pick::Stop),
        });
    }
    if now == At::Person {
        out.push(Segment {
            at: At::Person,
            label: "A person".into(),
            on: true,
            pick: None,
        });
    }
    if s.holding || s.can_hold {
        out.push(Segment {
            at: At::You,
            label: "You".into(),
            on: now == At::You,
            pick: (s.can_hold && matches!(now, At::Model | At::Nobody)).then_some(Pick::Take),
        });
    }
    out
}

/// What was sent to a seat's model, the last line last and in view.
#[component]
fn Sent(prompts: Vec<String>, empty: String) -> Element {
    let count = prompts.len();
    use_effect(use_reactive!(|count| {
        let _ = count;
        document::eval(
            "requestAnimationFrame(() => { const e = document.getElementById('seat-sent'); if (e) e.scrollTop = e.scrollHeight; });",
        );
    }));
    rsx! {
        ol { id: "seat-sent", class: "model-notes", "data-sent": "{count}",
            if prompts.is_empty() {
                li { class: "model-note-none", "{empty}" }
            }
            for (i, text) in prompts.iter().enumerate() {
                li { key: "{i}", class: "model-note", "{text}" }
            }
        }
    }
}

/// What was asked of a seat's model on the side while it plays and what was answered,
/// the last line last and in view. What an answer offers to tell the model at the table
/// has the way to send it (`tell`), until it is among what the model was `told`.
#[component]
fn Asides(
    asides: Vec<Asked>,
    told: Vec<String>,
    model: String,
    busy: bool,
    tell: Callback<String>,
) -> Element {
    let answering = asides.iter().any(Asked::is_open);
    let count = asides.iter().filter(|a| a.answer.is_some()).count()
        + asides.len()
        + usize::from(answering);
    use_effect(use_reactive!(|count| {
        let _ = count;
        document::eval(
            "requestAnimationFrame(() => { const e = document.getElementById('seat-asides'); const last = e && e.lastElementChild; if (last) e.scrollTop = last.offsetTop - e.offsetTop; });",
        );
    }));
    rsx! {
        ol { id: "seat-asides", class: "model-notes", "data-asides": "{asides.len()}",
            for a in asides.iter() {
                li { key: "q{a.id}", class: "model-note", "data-asked": "1",
                    "data-steered": a.steered.then_some("1"),
                    span { class: "model-note-when",
                        "Asked · "
                        if let Some(turn) = a.turn { "Turn {turn} " }
                    }
                    "{a.question}"
                }
                if let Some(answer) = &a.answer {
                    li { class: "model-note", "data-answer": "{a.id}", "{answer}" }
                }
                if let Some(suggestion) = &a.suggestion {
                    li { class: "model-note model-suggest", "data-suggestion": "{a.id}",
                        span { class: "model-note-when", "To tell {model} · " }
                        "{suggestion} "
                        if told.contains(suggestion) {
                            span { class: "model-note-when", "Told" }
                        } else {
                            button { class: "link", "data-action": "tell-suggestion", disabled: busy,
                                title: "Steers {model} right away if it's deciding, or with its next decision",
                                onclick: {
                                    let text = suggestion.clone();
                                    move |_| tell.call(text.clone())
                                },
                                "Tell it"
                            }
                        }
                    }
                }
            }
            if answering {
                li { class: "model-note-none", "data-writing": "1", "Answering on the side…" }
            }
        }
    }
}

/// The seats shared with models, or that may be: each named in its player's colour, the
/// viewer's own marked, with who plays it. Under them, for the one picked: who answers
/// its decisions (the switch), what its model wrote for whoever holds it or what it was
/// told, a line to ask or tell it, and an agent for a seat with none.
#[component]
pub fn SeatPane() -> Element {
    let ctx = use_game();
    let models = ctx.models;
    let lobby = use_lobby();
    let mut selected = use_signal(|| None::<u8>);
    let mut draft = use_signal(String::new);
    let mut picked = use_signal(|| None::<AgentSelection>);
    let meta = ctx.state.read().meta.clone();
    let house_models = lobby
        .lobby
        .read()
        .as_ref()
        .map(|l| l.house.models.clone())
        .unwrap_or_default();
    let resolve_agent = |name: &str| -> String {
        dominion_protocol::lobby::house_choice(&house_models, name)
            .map(|(m, c)| dominion_protocol::lobby::SeatAgent::from_house(m, c).display_name(name))
            .unwrap_or_else(|| name.to_string())
    };
    let shown = (ctx.state.read().view.as_ref()).and_then(|v| v.seat);
    let listed: Vec<ModelSeat> = models
        .listed()
        .into_iter()
        .map(|mut s| {
            s.name = meta.seat_display_name(s.seat, &s.name);
            if let Some(a) = &s.agent {
                s.agent = Some(resolve_agent(a));
            }
            s
        })
        .collect();
    let chosen = listed.iter().find(|s| Some(s.seat) == selected());
    let default = listed.iter().find(|s| Some(s.seat) == shown);
    let Some(current) = chosen.or(default).or(listed.first()).cloned() else {
        return rsx! {};
    };
    let seat = current.seat;
    let standby = (ctx.standby.read().clone()).filter(|_| Some(seat) == shown);
    let busy = (models.busy)() || standby.as_ref().is_some_and(|s| s.busy);
    let (act, run) = (models.act, models.run);
    let error = (models.error)().or_else(|| standby.as_ref().and_then(|s| s.error.clone()));
    let stopped = standby
        .as_ref()
        .and_then(|s| s.stopped.as_deref().map(resolve_agent));
    let segments = switch(
        &current,
        standby.as_ref().map(|s| (s.running, s.stopped.as_deref())),
    );
    let now = at(&current);
    let model = (segments.iter().find(|g| g.at == At::Model))
        .map_or_else(|| "the model".to_string(), |g| g.label.clone());
    let whose = if current.own { "your" } else { "this" };
    // Its model plays the seat and answers questions on the side.
    let aside = now == At::Model && current.aside;
    let aside_answering = aside && current.asides.iter().any(Asked::is_open);
    let advising_writing =
        !current.attach && current.holding && awaited(&current.notes, current.requested);
    let say = match (now, current.attach, &stopped) {
        (At::Model, ..) if aside => None,
        (At::Model, ..) => Some(format!(
            "{model} is playing {whose} seat. What you write steers it right away if it's deciding, or reaches it with its next decision."
        )),
        (At::Person, ..) => Some(format!(
            "A person is playing this seat. {model} answers what you write in a note for them."
        )),
        (At::Nobody, _, Some(name)) => Some(format!(
            "{name} is paused. Nobody is playing this seat, and its clock runs."
        )),
        (At::Nobody, ..) => Some("Nobody is playing this seat.".to_string()),
        (At::You, true, Some(name)) => Some(format!("You are playing this seat without {name}.")),
        (At::You, ..) => None,
    };
    let pick = move |pick: Pick| match (pick, standby.as_ref()) {
        (Pick::Take, _) => act.call((seat, ModelAction::Take)),
        (Pick::Release, _) => act.call((seat, ModelAction::Release)),
        (Pick::Stop, Some(s)) => s.stop.call(()),
        (Pick::Start, Some(s)) => s.start.call(()),
        _ => {}
    };
    let title = |g: &Segment| match g.pick {
        Some(Pick::Release) => format!("Let {model} play the seat until you take it back"),
        Some(Pick::Start) => format!("Send {model} back to the seat"),
        Some(Pick::Stop) => format!("Stop {model}: nobody plays the seat, and its clock runs"),
        Some(Pick::Take) => "Play the seat yourself on the table".to_string(),
        None => String::new(),
    };
    let mut send = move |aside: bool| {
        let text = draft.peek().trim().to_string();
        if !text.is_empty() && !*models.busy.peek() {
            let action = match aside {
                true => ModelAction::Ask { text },
                false => ModelAction::Prompt { text },
            };
            act.call((seat, action));
            draft.set(String::new());
        }
    };
    // A model can be attached where none is and none stopped waits to play on.
    let offered = (current.attach && stopped.is_none()).then_some(house_models);
    rsx! {
        style { {CSS} }
        div { class: "seat-pane dt-controls", "data-seat": "{seat}", "data-at": now.key(),
            div { class: "seat-list", role: "tablist", "aria-label": "Seats",
                for s in listed.iter() {
                    button { key: "{s.seat}", role: "tab",
                        class: if s.seat == seat { "toggle on" } else { "toggle" },
                        "aria-selected": "{s.seat == seat}", "data-seat-tab": "{s.seat}",
                        "data-own": s.own.then_some("1"),
                        onclick: {
                            let to = s.seat;
                            move |_| {
                                if to != seat { draft.set(String::new()); }
                                selected.set(Some(to));
                            }
                        },
                        span { class: "dot dot-{at(s).key()}", "aria-hidden": "true" }
                        span { class: "seat-name dt-p{s.seat % 6}", "{s.name}" }
                        if s.own { span { class: "seat-yours", "You" } }
                        span { class: "seat-standing", "{standing(s)}" }
                    }
                }
            }
            if segments.len() > 1 || current.own && !current.attach {
                div { class: "seat-row",
                    if segments.len() > 1 {
                        span { class: "seat-label", "At the seat" }
                        span { class: "seg", role: "radiogroup", "aria-label": "Who plays the seat",
                            for g in segments.iter() {
                                button { key: "{g.at.key()}", role: "radio",
                                    class: if g.on { "toggle on" } else { "toggle" },
                                    "aria-checked": "{g.on}", "data-at": g.at.key(),
                                    disabled: !g.on && (busy || g.pick.is_none()),
                                    title: title(g),
                                    onclick: {
                                        let (to, pick) = (g.pick.filter(|_| !g.on), pick.clone());
                                        move |_| if let Some(to) = to { pick(to) }
                                    },
                                    "{g.label}"
                                }
                            }
                        }
                    }
                    if current.own && !current.attach {
                        button { class: "link seat-away", "data-action": "detach-model", disabled: busy,
                            title: "Send {model} away: your seat is yours alone again",
                            onclick: move |_| act.call((seat, ModelAction::Detach)), "Send away" }
                    }
                }
            }
            if let Some(say) = say {
                p { class: "model-about", "{say}" }
            }
            if let Some(offered) = offered {
                p { class: "model-about",
                    "Pick one of the server's agents for your seat. It can advise you: you play, and it sees what you see and writes you a note when you ask. Or it can play the seat for you. Either way you can swap who plays at any time."
                }
                if offered.is_empty() {
                    p { class: "model-about", "The server's agents aren't available now." }
                } else {
                    div { class: "seat-row model-pick",
                        AgentPicker {
                            models: offered,
                            value: picked(),
                            none: "Pick a model",
                            action: "pick-model",
                            disabled: busy,
                            onpick: move |choice| picked.set(choice),
                        }
                    }
                    div { class: "seat-row seat-attach",
                        for (action, name, playing) in [("attach-model", "Advise me", false), ("attach-playing", "Play for me", true)] {
                            button { key: "{action}", class: if playing { "copper" } else { "primary" }, "data-action": action,
                                disabled: busy || picked.read().is_none(),
                                title: if playing { "It plays your seat until you take it back. It counts as one of your agent seats for today" } else { "You play, and it writes you notes. It counts as one of your agent seats for today" },
                                onclick: move |_| {
                                    if let Some(choice) = picked.peek().clone() {
                                        let attach = ModelAction::Attach { agent: choice.name().into(), options: choice.options() };
                                        let after = playing.then_some(ModelAction::Release);
                                        run.call((seat, [Some(attach), after].into_iter().flatten().collect()));
                                    }
                                },
                                "{name}"
                            }
                        }
                    }
                }
            } else if !current.attach && current.holding {
                Notes {
                    notes: current.notes.clone(),
                    empty: "Nothing said yet. Ask {model} anything about the game, or for a note on your next decision.",
                    writing: awaited(&current.notes, current.requested).then(|| model.clone()),
                }
                div { class: "seat-row",
                    button { class: "primary", "data-action": "request-advice", disabled: busy || current.requested,
                        title: "One note, on the decision you are at or reach next",
                        onclick: move |_| act.call((seat, ModelAction::Request)),
                        if current.requested { "Writing…" } else { "Advise my next decision" }
                    }
                    select { class: "model-mode", "aria-label": "When it writes unasked", disabled: busy,
                        title: MODES.iter().find(|m| m.0 == current.advise).map_or("", |m| m.2),
                        onchange: move |e| {
                            if let Some(mode) = MODES.iter().find(|m| m.1 == e.value()) {
                                act.call((seat, ModelAction::Advise { mode: mode.0 }));
                            }
                        },
                        for (mode, name, _) in MODES {
                            option { value: name, selected: current.advise == mode, "{name}" }
                        }
                    }
                }
            } else if aside {
                Asides {
                    asides: current.asides.clone(),
                    told: current.prompts.clone(),
                    model: model.clone(),
                    busy,
                    tell: move |text| act.call((seat, ModelAction::Prompt { text })),
                }
                if !current.prompts.is_empty() {
                    span { class: "seat-label", "Told at the table" }
                    Sent { prompts: current.prompts.clone(), empty: "" }
                }
            } else if !current.attach {
                Sent { prompts: current.prompts.clone(), empty: "Nothing sent yet." }
            } else {
                span { class: "seat-fill" }
            }
            if let Some(message) = error { p { class: "game-chat-error", role: "alert", "{message}" } }
            if !current.attach {
                div { class: "seat-row seat-ask",
                    input {
                        class: "game-chat-input",
                        "data-action": "prompt-model",
                        placeholder: if advising_writing {
                            format!("Steer {model}'s reply…")
                        } else if current.holding {
                            format!("Ask {model} about the game…")
                        } else if aside_answering {
                            format!("Steer the reply, or tell {model} something…")
                        } else if aside {
                            format!("Ask {model} about its game, or tell it something…")
                        } else {
                            format!("Tell {model} what to consider…")
                        },
                        maxlength: "2000",
                        value: "{draft}",
                        oninput: move |e| draft.set(e.value()),
                        onkeydown: move |e| {
                            if e.key() == Key::Enter {
                                send(aside);
                            }
                        },
                    }
                    if aside {
                        button { class: "primary", "data-action": "ask-aside", disabled: busy || draft.read().trim().is_empty(),
                            title: if aside_answering {
                                "Steers the in-flight side answer with your new message".to_string()
                            } else {
                                format!("Answered on the side: {model} plays on and isn't told")
                            },
                            onclick: move |_| send(true),
                            if aside_answering { "Steer" } else { "Ask" }
                        }
                    }
                    button { "data-action": "send-prompt", disabled: busy || draft.read().trim().is_empty(),
                        title: if advising_writing {
                            format!("Steers the reply {model} is writing")
                        } else if current.holding {
                            String::new()
                        } else {
                            format!("Steers {model} right away if it's deciding, or with its next decision")
                        },
                        onclick: move |_| send(false),
                        if advising_writing {
                            "Steer"
                        } else if current.holding {
                            "Ask"
                        } else {
                            "Tell"
                        }
                    }
                }
            }
        }
    }
}

/// How many notes the model at the seat shown has written since the viewer last had
/// them in view (`looking`). Those written before the page had the seat are no news.
pub fn use_unread_notes(looking: bool) -> usize {
    let ctx = use_game();
    let mut seen = use_signal(|| None::<usize>);
    let shown = (ctx.state.read().view.as_ref()).and_then(|v| v.seat);
    let written = |s: ModelSeat| s.notes.iter().filter(|n| !n.question).count();
    let notes = ctx.models.shared(shown).map(written);
    if notes.is_some() && (looking || seen().is_none()) && seen() != notes {
        seen.set(notes);
    }
    notes.unwrap_or(0).saturating_sub(seen().unwrap_or(0))
}

/// Completed evaluations since the Agents tab was last open at this live table.
pub fn use_unread_evaluations(looking: bool) -> usize {
    let game = use_game();
    let mut seen = use_signal(|| (None::<String>, 0));
    let id = game.offers.read().transcript.clone();
    let Some(_) = id else { return 0 };
    let count = game
        .notes
        .read()
        .evaluations
        .iter()
        .filter(|r| !r.text.is_empty())
        .count();
    let (last_game, last_count) = seen();
    let read = if last_game == id {
        last_count.min(count)
    } else {
        0
    };
    if looking {
        if last_game != id || last_count != count {
            seen.set((id, count));
        }
        0
    } else {
        count - read
    }
}

/// The agents' transcript for the pane that shows it: loaded and followed while it is in
/// view (`looking`), paused when another tab is shown, and caught up from `timeline.next`
/// when revisited.
pub fn use_agents(looking: bool) -> (crate::transcript::Feed, crate::transcript::Show) {
    let ctx = use_game();
    let offers = ctx.offers;
    let mut active = use_signal(|| looking);
    if *active.peek() != looking {
        active.set(looking);
    }
    let game = use_memo(move || active().then(|| offers.read().transcript.clone()).flatten());
    (
        crate::transcript::use_feed(game, Some(ctx.notes)),
        crate::transcript::use_show(),
    )
}

/// The game has something for an Agents tab: its agents' transcript, or what they said
/// in a game looked back at.
pub fn has_agents(ctx: &super::GameCtx) -> bool {
    ctx.offers.read().transcript.is_some() || !ctx.notes.read().agents().is_empty()
}

/// The Agents tab: what the agents said, over their transcript where the game shows it
/// and a link to it where it doesn't.
#[component]
pub fn Agents(feed: crate::transcript::Feed, show: crate::transcript::Show) -> Element {
    let offers = use_game().offers.read().clone();
    rsx! {
        crate::transcript::AgentNotes { feed, show }
        if let Some(game) = offers.transcript {
            crate::transcript::AgentsPane { feed, show, game }
        } else if let Some(id) = offers.notes {
            div { class: "transcript-pane-bar",
                Link { "data-action": "transcript-page", new_tab: true,
                    to: crate::app::Route::Transcript { id }, "Whole transcript" }
            }
        }
    }
}

/// The plain page's side panel: the chat, and under further tabs the seats shared with
/// models (`SeatPane`) and the agents' transcript (`AgentsPane`). The chat alone is
/// headed, as a panel of that page is.
#[component]
pub fn Aside() -> Element {
    let ctx = use_game();
    let offers = ctx.offers;
    let chat = offers.read().chat;
    let seats = ctx.models.listed().len();
    let has_seat = seats > 0;
    let mut tab = use_signal(|| "chat");
    let tabs: Vec<&str> = [
        chat.then_some("chat"),
        has_seat.then_some("seat"),
        has_agents(&ctx).then_some("agents"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let current = tabs
        .iter()
        .copied()
        .find(|&t| t == tab())
        .or(tabs.first().copied());
    let on_seat = current == Some("seat");
    let on_agents = current == Some("agents");
    let (feed, show) = use_agents(on_agents);
    let unread = use_unread_notes(on_seat);
    let evaluations = use_unread_evaluations(on_agents);
    if tabs.len() <= 1 && !on_seat && !on_agents {
        return rsx! {
            if chat {
                h3 { "Chat" }
                super::chat::Chat {}
            }
        };
    }
    rsx! {
        style { {CSS} }
        div { class: "aside-tabs",
            span { class: "seg", role: "tablist",
                for (key, name) in [("chat", "Chat"), ("seat", tab_name(seats)), ("agents", "Agents")] {
                    if tabs.contains(&key) {
                        button { key: "{key}", role: "tab", "data-tab": key,
                            class: if current == Some(key) { "toggle on" } else { "toggle" },
                            "aria-selected": "{current == Some(key)}",
                            onclick: move |e| { e.stop_propagation(); tab.set(key); },
                            "{name}"
                            if key == "agents" && evaluations > 0 {
                                span { class: "model-unread", title: "Unread analyst evaluations", "{evaluations}" }
                            }
                            if key == "seat" && unread > 0 {
                                span { class: "model-unread", "data-unread": "{unread}", "{unread}" }
                            }
                        }
                    }
                }
            }
        }
        if on_seat {
            SeatPane {}
        } else if on_agents {
            Agents { feed, show }
        } else {
            super::chat::Chat {}
        }
    }
}

/// Says that the model attached to the seat shown is playing it, with the way back.
#[component]
pub fn HeldNotice(#[props(default)] style: String) -> Element {
    let ctx = use_game();
    let lobby = use_lobby();
    let models = ctx.models;
    let shown = (ctx.state.read().view.as_ref()).and_then(|v| v.seat);
    let playing = |s: &ModelSeat| s.own && !s.controlled && !s.attach;
    let Some(seat) = models.shared(shown).filter(playing) else {
        return rsx! {};
    };
    let model = match seat.agent.as_deref() {
        Some(a) => lobby
            .lobby
            .read()
            .as_ref()
            .and_then(|l| dominion_protocol::lobby::house_choice(&l.house.models, a))
            .map(|(m, c)| dominion_protocol::lobby::SeatAgent::from_house(m, c).display_name(a))
            .unwrap_or_else(|| a.to_string()),
        None => "The model".into(),
    };
    let (number, act) = (seat.seat, models.act);
    rsx! {
        div { class: "waiting-notice", role: "status", style, "data-held": "model",
            p { class: "waiting-title", "{model} is playing your seat." }
            button { "data-action": "take-seat", disabled: (models.busy)(),
                onclick: move |_| act.call((number, ModelAction::Take)), "Take back" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dominion_protocol::api::HeldDecision;

    fn seat() -> ModelSeat {
        ModelSeat {
            seat: 1,
            name: "Ann".into(),
            controlled: false,
            playing: None,
            prompts: vec![],
            agent: None,
            own: false,
            holding: false,
            can_hold: true,
            attach: false,
            advise: AdviseMode::Off,
            requested: false,
            notes: vec![],
            aside: false,
            asides: vec![],
        }
    }

    #[test]
    fn the_seat_shown_is_answered_by_whoever_holds_it() {
        let hold = |s: ModelSeat| hold_of(&[s], Some(1), None);
        // A model's seat watched, and a seat only offered a model, are as served.
        assert_eq!(hold(seat()), Hold::Served);
        let offered = ModelSeat {
            own: true,
            attach: true,
            ..seat()
        };
        assert_eq!(hold(offered), Hold::Served);
        // The model attached to the viewer's seat plays it.
        let handed = ModelSeat {
            own: true,
            ..seat()
        };
        assert_eq!(hold(handed), Hold::Model);
        // The viewer holds the seat from a view with no decision of theirs.
        let held = ModelSeat {
            controlled: true,
            holding: true,
            playing: Some(HeldDecision {
                decision: None,
                version: 7,
            }),
            ..seat()
        };
        let taken = Hold::Taken {
            decision: None,
            version: 7,
        };
        assert_eq!(hold(held.clone()), taken);
        assert_eq!(hold_of(&[held], Some(0), None), Hold::Served);
    }

    #[test]
    fn a_seat_says_whose_it_is_and_who_plays_it() {
        let own = |holding, agent: Option<&str>| ModelSeat {
            own: true,
            holding,
            controlled: holding,
            attach: agent.is_none(),
            agent: agent.map(str::to_string),
            ..seat()
        };
        assert_eq!(standing(&own(true, None)), "You play, no agent");
        assert_eq!(standing(&own(true, Some("Neon"))), "You play, Neon advises");
        assert_eq!(standing(&own(false, Some("Neon"))), "Neon plays for you");
        // A model's own seat, and one the viewer or someone else took over.
        assert_eq!(standing(&seat()), "Plays itself");
        let held = |holding| ModelSeat {
            controlled: true,
            holding,
            ..seat()
        };
        assert_eq!(standing(&held(true)), "You play it");
        assert_eq!(standing(&held(false)), "A person plays it");
    }

    #[test]
    fn the_model_owes_an_answer_to_the_last_thing_asked() {
        let note = |question, from: Option<&str>| ModelNote {
            question,
            from: from.map(str::to_string),
            decision: None,
            turn: None,
            text: String::new(),
            at: 0,
        };
        let (asked, answer, plan) = (
            note(true, None),
            note(false, None),
            note(false, Some("Analyst")),
        );
        assert!(!awaited(&[], false) && awaited(&[], true));
        assert!(awaited(&[answer.clone(), asked.clone()], false));
        // An analyst's note answers nothing.
        assert!(awaited(&[asked.clone(), plan.clone()], false));
        assert!(!awaited(&[asked, answer, plan], false));
    }

    /// A switch as its segments' places, with the one lit starred and what each picks.
    fn switched(s: &ModelSeat, standby: Option<(bool, Option<&str>)>) -> Vec<String> {
        let shown = |g: &Segment| {
            let lit = if g.on { "*" } else { "" };
            match g.pick {
                Some(pick) => format!("{}{lit} {pick:?}", g.label),
                None => format!("{}{lit}", g.label),
            }
        };
        switch(s, standby).iter().map(shown).collect()
    }

    #[test]
    fn a_seat_is_switched_between_its_model_and_whoever_may_hold_it() {
        // A model's own seat, for someone who may hold it, and for someone who may not.
        assert_eq!(switched(&seat(), None), ["Ann*", "You Take"]);
        let watched = ModelSeat {
            can_hold: false,
            ..seat()
        };
        assert_eq!(switched(&watched, None), ["Ann*"]);
        let held = ModelSeat {
            controlled: true,
            holding: true,
            ..seat()
        };
        assert_eq!(switched(&held, None), ["Ann Release", "You*"]);
        // Someone else holds it: nothing to pick.
        let another = ModelSeat {
            controlled: true,
            ..seat()
        };
        assert_eq!(switched(&another, None), ["Ann", "A person*", "You"]);
        // The viewer's own seat, its model named by the agent attached.
        let advised = ModelSeat {
            own: true,
            agent: Some("Neon".into()),
            ..held.clone()
        };
        assert_eq!(switched(&advised, None), ["Neon Release", "You*"]);
        // With none to attach yet there is nobody to switch to.
        let alone = ModelSeat {
            own: true,
            attach: true,
            ..held
        };
        assert_eq!(switched(&alone, None), ["You*"]);
    }

    #[test]
    fn a_source_that_stops_its_agent_adds_nobody_to_the_switch() {
        let running = Some((true, None));
        assert_eq!(
            switched(&seat(), running),
            ["Ann*", "Paused Stop", "You Take"]
        );
        // Stopped, the seat has no model: the one stopped is who may come back.
        let stopped = ModelSeat {
            own: true,
            attach: true,
            ..seat()
        };
        let paused = Some((false, Some("Neon")));
        assert_eq!(at(&stopped), At::Nobody);
        assert_eq!(
            switched(&stopped, paused),
            ["Neon Start", "Paused*", "You Take"]
        );
        // Whoever holds the seat keeps it when the agent stops.
        let held = ModelSeat {
            controlled: true,
            holding: true,
            ..seat()
        };
        assert_eq!(switched(&held, running), ["Ann Release", "You*"]);
        let alone = ModelSeat {
            attach: true,
            ..held
        };
        assert_eq!(switched(&alone, paused), ["Neon Start", "You*"]);
        // No agent has played the game: there is none to send back.
        assert_eq!(
            switched(&stopped, Some((false, None))),
            ["Paused*", "You Take"]
        );
    }
}
