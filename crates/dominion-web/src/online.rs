//! dominion.games through the official accounts the server keeps connected: the page
//! watching one's game on the table (for its owner with the game's connection, stopping
//! its agent and resigning), the lobby's panel where its owner sends one of the server's
//! agents to play as it, and its rating there for the Account tab.

use crate::account::use_account;
use crate::app::Route;
use crate::lobby::agent_picker::AgentPicker;
use crate::lobby::{Fieldset, use_lobby};
use crate::{
    api,
    game::{GameShell, GameState, Offers, Powers, Say, Standby, table, use_watched_game},
    platform,
};
use dioxus::prelude::*;
use dominion_protocol::api::{
    GameSummary, OnlineManagement, OnlineMatching, OnlineMode, OnlineObservation, OnlineOpponent,
    OnlineOutcome, OnlineRating, OnlineRatingType, OnlineStart,
};
use dominion_protocol::lobby::{AgentSelection, LaunchOptions, house_display_name};
use dominion_protocol::lobby::{OfficialAccount, official_game_id};

const CSS: &str = include_str!("../assets/online.css");

#[derive(Clone)]
enum Action {
    Start,
    Attach,
    Resume(String),
    Pause,
    Resign,
    Reconnect,
    Cancel,
}

/// What its owner does with an official account's running game from the game's page.
#[derive(Clone)]
enum Upkeep {
    Pause,
    Resume(String),
    Resign,
    Reconnect,
}

/// An official account's management as its game's page keeps it for the account's owner.
#[derive(Clone, Copy, PartialEq)]
struct Running {
    management: Signal<Option<OnlineManagement>>,
    busy: Signal<bool>,
    error: Signal<Option<String>>,
    act: Callback<Upkeep>,
}

/// Keeps the management of official account `owned` current: none while the viewer
/// doesn't own the account shown.
fn use_running(owned: Option<String>) -> Running {
    let mut account = use_signal(|| owned.clone());
    if *account.peek() != owned {
        account.set(owned);
    }
    let mut management = use_signal(|| None::<OnlineManagement>);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    use_future(move || async move {
        loop {
            let id = account.peek().clone();
            let Some(id) = id else {
                if management.peek().is_some() {
                    management.set(None);
                }
                platform::sleep(500).await;
                continue;
            };
            match api::online_management(Some(&id)).await {
                Ok(status) if !*busy.peek() => management.set(Some(status)),
                Err(e) if matches!(e.status, 401 | 403) => management.set(None),
                _ => {}
            }
            platform::sleep(3000).await;
        }
    });
    let act = use_callback(move |action: Upkeep| {
        let id = account.peek().clone();
        let Some(id) = id.filter(|_| !*busy.peek()) else {
            return;
        };
        busy.set(true);
        error.set(None);
        let game = (management.peek().as_ref()).and_then(|m| m.game.clone());
        spawn(async move {
            let account = Some(id.as_str());
            let result = match action {
                Upkeep::Pause => api::online_manage_action(account, "pause").await,
                Upkeep::Resume(agent) => api::online_attach(account, agent, None).await,
                Upkeep::Reconnect => api::online_manage_action(account, "reconnect").await,
                Upkeep::Resign => {
                    let reason = "resigned by the owner from the game's page";
                    api::online_resign(account, game.unwrap_or_default(), reason).await
                }
            };
            match result {
                Ok(status) => management.set(Some(status)),
                Err(e) => error.set(Some(e.to_string())),
            }
            busy.set(false);
        });
    });
    Running {
        management,
        busy,
        error,
        act,
    }
}

#[derive(Clone, Copy)]
enum OnlineUndo {
    Ask,
    Cancel,
    Answer(bool),
}

/// Manages undos for the account's seat held here (take back, withdraw, allow/refuse):
/// dominion.games' answer comes with the game's next view.
fn use_undo(account: Signal<Option<String>>, mut state: Signal<GameState>) -> Callback<OnlineUndo> {
    use_callback(move |action: OnlineUndo| {
        if state.peek().answering {
            return;
        }
        state.write().answering = true;
        spawn(async move {
            let account = account.peek().clone();
            let result = match action {
                OnlineUndo::Ask => api::online_undo(account.as_deref()).await,
                OnlineUndo::Cancel => api::online_cancel_undo(account.as_deref()).await,
                OnlineUndo::Answer(allow) => {
                    api::online_answer_undo(account.as_deref(), allow).await
                }
            };
            let mut st = state.write();
            st.answering = false;
            if let Err(e) = result {
                st.error = Some(e.to_string());
            }
        });
    })
}

/// What the owner of the account may do with its running game besides look, and whoever
/// holds its seat: `undo`.
fn use_powers(running: Running, undo: Callback<OnlineUndo>) -> Powers {
    let management = running.management;
    let stop = use_callback(move |()| running.act.call(Upkeep::Pause));
    let start = use_callback(move |()| {
        let stopped = (management.peek().as_ref()).and_then(|m| m.game_agent.clone());
        if let Some(agent) = stopped {
            running.act.call(Upkeep::Resume(agent));
        }
    });
    Powers {
        resign: use_callback(move |()| running.act.call(Upkeep::Resign)),
        undo: use_callback(move |()| undo.call(OnlineUndo::Ask)),
        answer_undo: use_callback(move |allow: bool| undo.call(OnlineUndo::Answer(allow))),
        cancel_undo: use_callback(move |()| undo.call(OnlineUndo::Cancel)),
        may_resign: use_memo(move || {
            (management.read().as_ref()).is_some_and(|m| m.running && m.game.is_some())
        }),
        standby: use_memo(move || {
            let management = management.read();
            let status = management.as_ref().filter(|m| m.running)?;
            Some(Standby {
                running: status.agent.is_some(),
                stopped: (status.game_agent.clone()).filter(|_| status.agent.is_none()),
                busy: (running.busy)(),
                error: (running.error)(),
                stop,
                start,
            })
        }),
    }
}

fn mode_words(status: &OnlineManagement) -> &'static str {
    match status.mode {
        _ if status.paired => "Unrated, against your other account",
        OnlineMode::Bots => "Unrated, server bots",
        OnlineMode::Unrated => "Unrated, public humans",
        OnlineMode::Rated => "Rated, public humans",
    }
}

/// The running game's rows for its account's owner: what is played, and the account's
/// connection with the way to make it again.
#[component]
fn RunningRows(running: Running) -> Element {
    let management = running.management.read();
    let Some(status) = management.as_ref() else {
        return rsx! {};
    };
    let busy = (running.busy)();
    rsx! {
        div { class: "game-opt",
            span { class: "game-opt-name", "Match" }
            span { "{mode_words(status)}" }
        }
        div { class: "game-opt", "data-connected": "{status.connected}",
            span { class: "game-opt-name", "Connection" }
            span { class: if status.connected { "dot dot-ok" } else { "dot dot-down" }, "aria-hidden": "true" }
            span { if status.connected { "Connected" } else { "Disconnected" } }
            button {
                class: if status.connected { "link right" } else { "primary right" },
                "data-action": "reconnect",
                disabled: busy,
                title: "Connect the account to dominion.games again; its game plays on",
                onclick: move |_| running.act.call(Upkeep::Reconnect),
                "Reconnect"
            }
        }
        if let Some(error) = &status.error { p { class: "error", "{error}" } }
    }
}

fn card_names(text: &str) -> Vec<String> {
    text.split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// The official accounts the signed-in player sends agents to play as.
fn use_owned() -> Vec<OfficialAccount> {
    let ctx = use_lobby();
    let account = use_account();
    let me = account.name();
    let lobby = ctx.lobby.read();
    (lobby.iter().flat_map(|l| &l.official))
        .filter(|a| me.as_deref() == Some(a.owner.as_str()))
        .cloned()
        .collect()
}

/// Takes in what the server says of the account. False, taking in nothing, when it gives
/// only part of a log that what is held doesn't go on to: the whole must be fetched.
fn apply(
    mut state: Signal<GameState>,
    mut game: Signal<String>,
    update: OnlineObservation,
) -> bool {
    if let (Some(sv), Some(tail)) = (&update.game, update.log_tail)
        && !state.peek().follows(sv, tail)
    {
        return false;
    }
    table::before_change();
    let mut st = state.write();
    match update.game {
        Some(sv) => {
            let id = sv.view.game.id.as_deref().unwrap_or_default();
            if *game.peek() != id {
                game.set(id.to_owned());
            }
            st.server_ahead = crate::game::server_ahead(sv.meta.now, st.server_ahead);
            match update.log_tail {
                Some(tail) => st.apply_tail(sv, tail),
                None => st.apply_whole(sv),
            }
        }
        None => st.reset(),
    }
    st.chat = update.chat;
    st.error = update
        .error
        .or_else(|| (!update.connected).then(|| "Official connection is disconnected".into()));
    true
}

/// An official account's game on the table, for anyone to watch: `account` none is the
/// primary account's. Its owner also gets the account's panel under the log.
#[component]
pub fn OnlinePage(account: Option<String>) -> Element {
    let id = use_signal(|| account.clone());
    let mut primary = use_signal(|| None::<String>);
    use_future(move || async move {
        if id.peek().is_none()
            && let Ok(list) = api::online_accounts().await
        {
            primary.set(list.into_iter().find(|a| a.primary).map(|a| a.id));
        }
    });
    let owned = use_owned();
    let shown = account.clone().or(primary());
    let owner = (shown.as_ref()).filter(|s| owned.iter().any(|a| &&a.id == s));
    let running = use_running(owner.cloned());
    let mut state = use_signal(GameState::default);
    let undo = use_undo(id, state);
    let powers = use_powers(running, undo);
    let game = use_signal(String::new);
    let summary = use_signal(|| None::<GameSummary>);
    use_context_provider(|| summary);
    // Its owner speaks at its table, as it.
    let say = (shown.as_ref())
        .and_then(|s| owned.iter().find(|a| &a.id == s))
        .map(|a| Say::Official {
            account: Some(a.id.clone()),
            name: a.account.clone(),
        });
    let model_controls = shown
        .as_deref()
        .map(|id| api::online_path(Some(id), "model"));
    let offers = use_memo(use_reactive!(|(say, model_controls)| Offers {
        model_controls,
        chat: say.is_some() || !state.read().chat.is_empty(),
        say,
        transcript: Some(game())
            .filter(|g| !g.is_empty())
            .map(|g| official_game_id(&g)),
        notes: None,
    }));
    use_watched_game(game, state, offers, powers);
    use_future(move || async move {
        loop {
            let account = id.peek().clone();
            match api::online_view(account.as_deref()).await {
                Ok(view) => {
                    apply(state, game, view);
                    api::follow_online(account.as_deref(), &mut |view| apply(state, game, view))
                        .await;
                }
                Err(e) => {
                    let mut current = state.write();
                    if matches!(e.status, 401 | 403) {
                        current.view = None;
                        current.log.clear();
                        current.log_gen += 1;
                    }
                    current.error = Some(e.to_string());
                }
            }
            platform::sleep(3000).await;
        }
    });
    let error = state.read().error.clone();
    // Whoever holds the account's seat plays it here, on the table.
    let holding = matches!(state.read().hold, crate::game::state::Hold::Taken { .. });
    let playing = (state.read().view.as_ref())
        .and_then(|v| v.you.as_ref())
        .map(|y| y.name.clone());
    let controls = rsx! {
        if let Some(account) = owner.cloned() {
            if state.read().view.is_some() {
                RunningRows { running }
            } else {
                OfficialPanel { key: "{account}", account }
            }
        }
        if let Some(error) = error.clone() {
            p { class: "error", "{error}" }
        }
    };
    rsx! {
        style { {CSS} }
        if state.read().view.is_some() {
            GameShell {
                title: format!("dominion.games {}", game().rsplit(':').next().unwrap_or_default()),
                who: rsx! {
                    if holding {
                        span { class: "muted", "data-holding": "1", "playing" }
                    } else {
                        span { class: "watching-mark", "data-watching": "1", "watching" }
                    }
                    if let Some(name) = playing {
                        span { class: "muted", "as {name}" }
                    }
                },
                extra: controls,
            }
        } else {
            section { class: "online-idle",
                h1 { class: "page-title", "dominion.games" }
                p { class: "page-lede",
                    "No game on dominion.games right now. "
                    Link { to: Route::Lobby {}, "Back to the lobby" }
                }
                div { class: "panel", {controls} }
            }
        }
    }
}

/// The lobby's dominion.games box: for the owner of an official account, sending one of
/// the server's agents to play as it.
#[component]
pub fn OfficialBox() -> Element {
    let owned = use_owned();
    let mut picked = use_signal(|| None::<String>);
    let nav = navigator();
    let Some(shown) = (owned.iter())
        .find(|a| picked().as_ref() == Some(&a.id))
        .or(owned.first())
        .cloned()
    else {
        return rsx! {};
    };
    let running = shown.game.as_ref().is_some_and(|g| g.running);
    rsx! {
        style { {CSS} }
        Fieldset { title: "dominion.games", class: "lb-official",
            p { class: "lb-note",
                "Send one of the server's agents to play on dominion.games as {shown.account}. "
                "Its game is listed on the Tables tab, and the agent's history keeps it."
            }
            if owned.len() > 1 {
                div { class: "lb-multibutton",
                    for a in owned.iter() {
                        {
                            let id = a.id.clone();
                            rsx! {
                                div {
                                    key: "{a.id}",
                                    class: if a.id == shown.id { "lb-multi active" } else { "lb-multi" },
                                    onclick: move |_| picked.set(Some(id.clone())),
                                    "{a.account}"
                                }
                            }
                        }
                    }
                }
            }
            if running {
                {
                    let account = shown.id.clone();
                    rsx! {
                        button {
                            class: "lb-button lb-gold",
                            "data-action": "watch-official",
                            onclick: move |_| { nav.push(Route::OnlineAccount { account: account.clone() }); },
                            "Watch"
                        }
                    }
                }
            }
            {
                let account = shown.id.clone();
                rsx! { OfficialPanel { key: "{account}", account } }
            }
        }
    }
}

/// What the owner of official account `account` does with it: start a game or a search
/// with an agent, cancel the search, pause or resume the agent, resign, reconnect.
#[component]
fn OfficialPanel(account: String) -> Element {
    // The player's other accounts, which this one can play at a private unrated table.
    let others: Vec<(String, String)> = (use_owned().into_iter())
        .filter(|a| a.id != account)
        .map(|a| (a.id, a.account))
        .collect();
    let id = use_signal(|| account.clone());
    let mut against = use_signal(|| None::<String>);
    let mut options = use_signal(LaunchOptions::default);
    let mut against_options = use_signal(LaunchOptions::default);
    let mut against_agent = use_signal(String::new);
    let mut management = use_signal(|| None::<OnlineManagement>);
    let mut agent = use_signal(String::new);
    let mut hold = use_signal(|| false);
    let mut kingdom = use_signal(String::new);
    let mut landscapes = use_signal(String::new);
    let mut bots = use_signal(|| 1_u8);
    let mut mode = use_signal(|| OnlineMode::Rated);
    let mut players = use_signal(|| 2_u8);
    let mut min_rating = use_signal(|| -10_i32);
    let mut max_rating = use_signal(|| 10_i32);
    let mut timer = use_signal(|| 3_u8);
    let mut busy = use_signal(|| false);
    let mut action_error = use_signal(|| None::<String>);
    let mut confirming = use_signal(|| false);
    use_future(move || async move {
        loop {
            match api::online_management(Some(&id.peek())).await {
                Ok(status) => {
                    let first = (status.models.first())
                        .and_then(|m| m.default_choice())
                        .map(|c| &c.agent)
                        .or(status.agents.first());
                    // A selection no longer offered goes back to the default.
                    if !status.agents.contains(&agent.peek()) {
                        options.set(LaunchOptions::default());
                        agent.set(first.cloned().unwrap_or_default());
                    }
                    if !status.agents.contains(&against_agent.peek()) {
                        against_options.set(LaunchOptions::default());
                        against_agent.set(first.cloned().unwrap_or_default());
                    }
                    management.set(Some(status));
                }
                Err(e) if matches!(e.status, 401 | 403) => management.set(None),
                Err(_) => {}
            }
            platform::sleep(3000).await;
        }
    });
    let execute = use_callback(move |action: Action| {
        if *busy.peek() {
            return;
        }
        busy.set(true);
        action_error.set(None);
        confirming.set(false);
        let selected = agent.peek().clone();
        let game = (management.peek().as_ref()).and_then(|m| m.game.clone());
        let opponent = (against.peek().clone()).map(|account| OnlineOpponent {
            account,
            agent: against_agent.peek().clone(),
            options: *against_options.peek(),
        });
        let chooses_cards = *mode.peek() == OnlineMode::Bots || opponent.is_some();
        let request = OnlineStart {
            agent: selected.clone(),
            options: *options.peek(),
            mode: if opponent.is_some() {
                OnlineMode::Unrated
            } else {
                *mode.peek()
            },
            against: opponent.clone(),
            matching: OnlineMatching {
                players: if opponent.is_some() {
                    2
                } else {
                    *players.peek()
                },
                min_rating: *min_rating.peek(),
                max_rating: *max_rating.peek(),
                timer: *timer.peek(),
            },
            kingdom: if chooses_cards {
                card_names(&kingdom.peek())
            } else {
                vec![]
            },
            landscapes: if chooses_cards {
                card_names(&landscapes.peek())
            } else {
                vec![]
            },
            bots: *bots.peek(),
            hold: *hold.peek() && opponent.is_none(),
        };
        let account = id.peek().clone();
        spawn(async move {
            let account = Some(account.as_str());
            let result = match action {
                Action::Start => api::online_start(account, &request).await,
                Action::Attach => {
                    api::online_attach(account, selected, Some(request.options)).await
                }
                Action::Resume(agent) => api::online_attach(account, agent, None).await,
                Action::Pause => api::online_manage_action(account, "pause").await,
                Action::Resign => {
                    let reason = "resigned by the owner from the Automatch tab";
                    api::online_resign(account, game.unwrap_or_default(), reason).await
                }
                Action::Cancel => api::online_manage_action(account, "cancel").await,
                Action::Reconnect => api::online_manage_action(account, "reconnect").await,
            };
            match result {
                Ok(status) => management.set(Some(status)),
                Err(e) => action_error.set(Some(e.to_string())),
            }
            busy.set(false);
        });
    });
    rsx! {
        div { class: "online-controls",
            if let Some(status) = management.read().as_ref() {
                p { class: "muted",
                    if status.connected { "Official account connected" } else { "Official account disconnected" }
                    if let Some(account) = &status.account { " · {account}" }
                }
                if status.running || status.searching {
                    p { class: "muted", "{mode_words(status)}" }
                }
                // A running game keeps the agent it started with.
                if !status.running || (status.agent.is_none() && status.game_agent.is_none()) {
                label { "Agent"
                    if status.models.is_empty() {
                        select { value: "{agent}", disabled: busy(), onchange: move |e| agent.set(e.value()),
                            for name in &status.agents { option { value: "{name}", "{name}" } }
                        }
                    } else {
                        AgentPicker {
                            models: status.models.clone(),
                            value: Some(AgentSelection::new(agent(), options())),
                            disabled: busy(),
                            onpick: move |selection: Option<AgentSelection>| if let Some(pick) = selection { agent.set(pick.name().into()); options.set(pick.options()); },
                        }
                    }
                }
                }
                if status.agents.is_empty() {
                    p { class: "muted", "The agent runner is unavailable. No game will be started without an agent." }
                }
                if status.searching && !status.queue_feedback.is_empty() {
                    p { class: "muted", "dominion.games' feedback on the search: {status.queue_feedback.join(\", \")}" }
                }
                if status.searching {
                    p { "Searching for a public match… The selected agent starts when a match is found." }
                    button { disabled: busy(), onclick: move |_| execute.call(Action::Cancel), "Cancel matchmaking" }
                } else if !status.running {
                    label { "Game type"
                        select {
                            value: match mode() { _ if against().is_some() => "paired", OnlineMode::Bots => "bots", OnlineMode::Unrated => "unrated", OnlineMode::Rated => "rated" },
                            disabled: busy(),
                            onchange: {
                                let first = others.first().map(|(id, _)| id.clone());
                                move |e: Event<FormData>| {
                                    let value = e.value();
                                    against.set((value == "paired").then(|| first.clone()).flatten());
                                    // A table's timer may be Off; a search's may not.
                                    if value != "paired" && timer() > 3 {
                                        timer.set(3);
                                    }
                                    mode.set(match value.as_str() { "bots" => OnlineMode::Bots, "rated" => OnlineMode::Rated, _ => OnlineMode::Unrated });
                                }
                            },
                            option { value: "rated", "Public humans · rated" }
                            option { value: "unrated", "Public humans · unrated" }
                            option { value: "bots", "Server bots · unrated" }
                            if !others.is_empty() {
                                option { value: "paired", "Your other account · unrated" }
                            }
                        }
                    }
                    if let Some(opponent) = against() {
                        label { "Opponent"
                            select { value: "{opponent}", disabled: busy(), onchange: move |e| against.set(Some(e.value())),
                                for (other, name) in &others { option { value: "{other}", "{name}" } }
                            }
                        }
                        label { "Opponent's agent"
                            if status.models.is_empty() {
                                select { value: "{against_agent}", disabled: busy(), onchange: move |e| against_agent.set(e.value()),
                                    for name in &status.agents { option { value: "{name}", "{name}" } }
                                }
                            } else {
                                AgentPicker {
                                    models: status.models.clone(),
                                    value: Some(AgentSelection::new(against_agent(), against_options())),
                                    disabled: busy(),
                                    onpick: move |selection: Option<AgentSelection>| if let Some(pick) = selection { against_agent.set(pick.name().into()); against_options.set(pick.options()); },
                                }
                            }
                        }
                        label { "Kingdom (optional, comma-separated)"
                            textarea { value: "{kingdom}", disabled: busy(), oninput: move |e| kingdom.set(e.value()) }
                        }
                        label { "Landscapes (optional, comma-separated)"
                            input { value: "{landscapes}", disabled: busy(), oninput: move |e| landscapes.set(e.value()) }
                        }
                        label { "Timer"
                            select { value: "{timer}", disabled: busy(), onchange: move |e| { if let Ok(n) = e.value().parse() { timer.set(n); } },
                                option { value: "3", "Patient" }
                                option { value: "2", "Friendly" }
                                option { value: "1", "Hasty" }
                                option { value: "0", "Reckless" }
                                option { value: "4", "Off" }
                            }
                        }
                    } else if mode() == OnlineMode::Bots {
                        label { "Server bots"
                            input { r#type: "number", min: "1", max: "5", value: "{bots}", disabled: busy(), oninput: move |e| { if let Ok(n) = e.value().parse() { bots.set(n); } } }
                        }
                        label { "Kingdom (optional, comma-separated)"
                            textarea { value: "{kingdom}", disabled: busy(), oninput: move |e| kingdom.set(e.value()) }
                        }
                        label { "Landscapes (optional, comma-separated)"
                            input { value: "{landscapes}", disabled: busy(), oninput: move |e| landscapes.set(e.value()) }
                        }
                    } else {
                        label { "Players"
                            select { value: "{players}", disabled: busy(), onchange: move |e| { if let Ok(n) = e.value().parse() { players.set(n); } },
                                option { value: "2", "2" }
                                option { value: "3", "3" }
                            }
                        }
                        label { "Minimum rating difference"
                            input { r#type: "number", min: "-100", max: "100", value: "{min_rating}", disabled: busy(), oninput: move |e| { if let Ok(n) = e.value().parse() { min_rating.set(n); } } }
                        }
                        label { "Maximum rating difference"
                            input { r#type: "number", min: "-100", max: "100", value: "{max_rating}", disabled: busy(), oninput: move |e| { if let Ok(n) = e.value().parse() { max_rating.set(n); } } }
                        }
                        if let Some(floor) = status.min_opponent_level {
                            p { class: "muted", "The server raises the minimum to match no one below level {floor}." }
                        }
                        label { "Timer"
                            select { value: "{timer}", disabled: busy(), onchange: move |e| { if let Ok(n) = e.value().parse() { timer.set(n); } },
                                option { value: "3", "Patient" }
                                option { value: "2", "Friendly" }
                                option { value: "1", "Hasty" }
                                option { value: "0", "Reckless" }
                            }
                        }
                    }
                    if against().is_none() {
                        label { class: "check",
                            title: "You play the account's seat on the table here; the agent reads along and writes you notes. You can hand it the seat and take it back.",
                            input { r#type: "checkbox", checked: hold(), disabled: busy(), "data-action": "hold-seat",
                                onchange: move |e| hold.set(e.checked()) }
                            "Play it myself, with the agent advising"
                        }
                    }
                    button {
                        class: "primary",
                        disabled: busy() || agent.read().is_empty() || !status.connected || status.agents.is_empty()
                            || (against().is_some() && against_agent.read().is_empty()),
                        onclick: move |_| execute.call(Action::Start),
                        match mode() {
                            _ if against().is_some() => "Start unrated game against your other account",
                            OnlineMode::Bots => "Start unrated bot game",
                            OnlineMode::Rated => "Find rated human match",
                            OnlineMode::Unrated => "Find unrated human match",
                        }
                    }
                } else {
                    if let Some(playing) = &status.agent {
                        p { "Agent at the seat: {house_display_name(&status.models, playing)}" }
                        button { disabled: busy(), onclick: move |_| execute.call(Action::Pause), "Pause agent" }
                    } else if let Some(paused) = status.game_agent.clone() {
                        p { "{house_display_name(&status.models, &paused)} is paused" }
                        button { disabled: busy(), onclick: move |_| execute.call(Action::Resume(paused.clone())), "Resume {house_display_name(&status.models, &paused)}" }
                    } else {
                        p { "No agent is playing this game" }
                        button { disabled: busy() || agent.read().is_empty(), onclick: move |_| execute.call(Action::Attach), "Start the selected agent" }
                    }
                    if confirming() {
                        p { "Resign this official game?" }
                        button { disabled: busy(), onclick: move |_| execute.call(Action::Resign), "Confirm resign" }
                        button { onclick: move |_| confirming.set(false), "Keep playing" }
                    } else {
                        button { disabled: busy(), onclick: move |_| confirming.set(true), "Resign…" }
                    }
                }
                button { disabled: busy(), onclick: move |_| execute.call(Action::Reconnect), "Reconnect official account" }
                if busy() { p { class: "muted", "Updating…" } }
                if let Some(error) = &status.error { p { class: "error", "{error}" } }
            } else {
                p { class: "muted", "Asking the server…" }
            }
            if let Some(error) = action_error() { p { class: "error", "{error}" } }
        }
    }
}

/// The Account tab's box for each official account the player owns: its rating and
/// latest results on dominion.games.
#[component]
pub fn OfficialRatings() -> Element {
    let owned = use_owned();
    rsx! {
        for a in owned {
            Fieldset { key: "{a.id}", title: "dominion.games: {a.account}", class: "lb-official-rating",
                style { {CSS} }
                OfficialRating { account: a.id.clone(), running: a.game.as_ref().is_some_and(|g| g.running) }
            }
        }
    }
}

#[component]
fn OfficialRating(account: String, running: bool) -> Element {
    let id = use_signal(|| account.clone());
    let mut rating_type = use_signal(OnlineRatingType::default);
    let mut refresh = use_signal(|| 0_u32);
    let rating = use_resource(move || async move {
        refresh();
        api::online_rating(Some(&id()), rating_type())
            .await
            .map_err(|e| e.to_string())
    });
    // Asked again each minute, and twice once a game ends: at once, and once dominion.games
    // has had time to count it.
    let mut was_running = use_signal(|| running);
    if *was_running.peek() != running {
        was_running.set(running);
        if !running {
            refresh += 1;
            spawn(async move {
                platform::sleep(30_000).await;
                refresh += 1;
            });
        }
    }
    use_future(move || async move {
        loop {
            platform::sleep(60_000).await;
            refresh += 1;
        }
    });
    rsx! {
        div { class: "online-rating",
            div { class: "lb-row",
                div { class: "lb-row-label", "Rating" }
                div { class: "lb-row-rule" }
                crate::rating::OnlineRatingSelect { kind: rating_type(), onchange: move |kind| rating_type.set(kind) }
            }
            match rating.read().as_ref() {
                None => rsx! { p { class: "muted", "Asking dominion.games…" } },
                Some(Err(e)) => rsx! { p { class: "muted", "{e}" } },
                Some(Ok(r)) => rsx! { RatingSummary { rating: r.clone() } },
            }
        }
    }
}

#[component]
fn RatingSummary(rating: OnlineRating) -> Element {
    let r = &rating;
    let fetched = crate::lobby::date(r.fetched);
    rsx! {
        crate::rating::OnlineRatingCard { rating: rating.clone() }
        if !r.results.is_empty() {
            details {class:"online-results",
                summary {"Recent games in detail"}
                ol {
                    for game in &r.results {
                        li {key:"{game.game}",
                            strong {match game.outcome {OnlineOutcome::Win=>"W",OnlineOutcome::Loss=>"L",OnlineOutcome::Tie=>"T"}}
                            " {game.score}"
                            for o in &game.opponents {" · {o.name} {o.score}"}
                            if game.rated {" · {game.level:.2} vs {game.opponent_level:.2}"} else {" · unrated"}
                            if game.resigned || game.opponents.iter().any(|o| o.resigned) {" · resigned"}
                            span {class:"muted"," · {crate::lobby::date(game.time.max(0) as u64)}"}
                            if !game.kingdom.is_empty() {
                                br {}
                                span {class:"muted","{game.kingdom.join(\", \")}"}
                            }
                        }
                    }
                }
            }
        }
        if !fetched.is_empty() {p {class:"muted","From dominion.games, {fetched}"}}
    }
}
