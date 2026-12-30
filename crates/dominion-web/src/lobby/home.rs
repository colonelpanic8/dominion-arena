//! The Automatch tab: dominion.games' landing tab. Searching for a game against whoever
//! else is searching, Bot Game (a search for agents, or two of the server's agents to
//! watch), the table starter, joining a seat
//! by its token, the lobby's chat, the sign-in panel while nobody is signed in, and for
//! the owner of a dominion.games account, sending agents to play as it.

use super::account::SignIn;
use super::agent_picker::{AgentPicker, without};
use super::chat::Chat;
use super::{
    Fieldset, LobbyFrame, OptionRow, Switch, Tab, create_table, flash, now_ms, signed_in, store,
    use_lobby, use_toast, watch_agents,
};
use crate::account::use_account;
use crate::api;
use crate::app::Route;
use crate::platform;
use crate::session::{self, HeldSeat};
use dioxus::prelude::*;
use dominion_protocol::lobby::{
    AgentSelection, House, HouseModel, LaunchOptions, MatchRequest, Opponents, Pool, PoolCatalog,
    QueueState, house_choice,
};

#[component]
pub fn AutomatchTab() -> Element {
    let account = use_account();
    let signed_out = *account.loaded.read() && account.me.read().is_none();
    rsx! {
        LobbyFrame { tab: Tab::Automatch,
            div { class: "lb-columns",
                div { class: "lb-column",
                    Automatch {}
                    crate::online::OfficialBox {}
                }
                div { class: "lb-column",
                    if signed_out {
                        SignIn {}
                    }
                    Fieldset { title: "Custom table", class: "lb-custom",
                        div { class: "lb-custom-actions",
                            TableStarter {}
                            span { class: "lb-or", "or" }
                            JoinSeat {}
                        }
                    }
                    Chat { key: "lobby", channel: "lobby", title: "Lobby Chat", class: "lb-lobby-chat" }
                }
            }
        }
    }
}

/// How long a search has run, as m:ss.
pub fn elapsed(since: u64, now: u64) -> String {
    let s = now.saturating_sub(since) / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// What a search is for, in a few words: "2/3 players, agents only, Base cards".
fn search_text(request: &MatchRequest, models: &[HouseModel], pools: &PoolCatalog) -> String {
    let counts: Vec<String> = request.players.iter().map(|n| n.to_string()).collect();
    let who = match request.opponents {
        Opponents::Any => "",
        Opponents::Humans => ", people only",
        Opponents::Agents => ", agents only",
    };
    let pool = (request.pool).map(|p| format!(", {} cards", pools.name(p)));
    let agent = request.agent.as_ref().map(|a| {
        let shown = dominion_protocol::lobby::house_display_name(models, a);
        format!(", against {shown}")
    });
    format!(
        "{} players{who}{}{}",
        counts.join("/"),
        pool.unwrap_or_default(),
        agent.unwrap_or_default()
    )
}

/// What to search for (player counts, opponents, rated), the search while it runs, and
/// Bot Game: the same search, for agents only.
#[component]
fn Automatch() -> Element {
    let ctx = use_lobby();
    let account = use_account();
    let toast = use_toast();
    let nav = navigator();
    let mut request = use_signal(store::search);
    let mut now = use_signal(now_ms);
    let lobby = ctx.lobby.read();
    if let Some(lobby) = lobby.as_ref()
        && request
            .peek()
            .pool
            .is_some_and(|id| !lobby.card_pools.active().any(|p| p.id == id))
    {
        request.write().pool = None;
        store::set_search(&request.peek());
    }
    let queue = lobby.as_ref().and_then(|l| l.queue.clone());
    let searching = queue
        .as_ref()
        .is_some_and(|q| q.state == QueueState::Searching);
    let counts = lobby.as_ref().map(|l| (l.online, l.searching));
    let house = lobby.as_ref().map(|l| l.house.clone()).unwrap_or_default();
    let agents = (lobby.as_ref())
        .map(|l| l.agents_to_seat())
        .unwrap_or_default();
    drop(lobby);
    let mut opponent = use_signal(|| None::<dominion_protocol::lobby::AgentSelection>);
    let house_names: Vec<String> = house
        .models
        .iter()
        .map(|m| {
            m.choices.first().map_or_else(
                || m.name.clone(),
                |c| dominion_protocol::lobby::SeatAgent::from_house(m, c).model_title(),
            )
        })
        .collect();
    if opponent
        .peek()
        .as_ref()
        .is_some_and(|o| house_choice(&agents, o.name()).is_none())
    {
        opponent.set(None);
    }
    use_future(move || async move {
        loop {
            platform::sleep(1000).await;
            now.set(now_ms());
        }
    });
    let search = move |request: MatchRequest| {
        spawn(async move {
            if !signed_in(account, toast, nav).await {
                return;
            }
            if let Err(e) = api::search(&request).await {
                flash(toast, e.message);
            }
            ctx.refresh().await;
        });
    };
    let cancel = move |_| {
        spawn(async move {
            let _ = api::cancel_search().await;
            ctx.refresh().await;
        });
    };
    let pools = super::use_card_pools();
    let r = request();
    let mut change = move |f: &dyn Fn(&mut MatchRequest)| {
        f(&mut request.write());
        store::set_search(&request.peek());
    };
    rsx! {
        Fieldset { title: "Automatch", class: "lb-automatch-box",
            OptionRow { label: "Players",
                div { class: "lb-multibutton",
                    for n in 2..=6u8 {
                        button {
                            key: "{n}",
                            "aria-pressed": r.players.contains(&n),
                            class: if r.players.contains(&n) { "lb-multi active" } else { "lb-multi" },
                            "data-players": "{n}",
                            onclick: move |_| change(&|r| {
                                if !r.players.contains(&n) {
                                    r.players.push(n);
                                    r.players.sort_unstable();
                                } else if r.players.len() > 1 {
                                    r.players.retain(|p| *p != n);
                                }
                            }),
                            "{n}"
                        }
                    }
                }
            }
            OptionRow { label: "Opponents",
                div { class: "lb-multibutton",
                    for (o, label, title) in [
                        (Opponents::Any, "Any", "Whoever is searching"),
                        (Opponents::Humans, "Humans", "Only people"),
                        (Opponents::Agents, "Agents", "Only agents: bots, and anyone searching over MCP"),
                    ] {
                        button {
                            key: "{label}",
                            "aria-pressed": r.opponents == o,
                            class: if r.opponents == o { "lb-multi active" } else { "lb-multi" },
                            "data-opponents": "{label}",
                            title,
                            onclick: move |_| change(&|r| r.opponents = o),
                            "{label}"
                        }
                    }
                }
            }
            OptionRow { label: "Card pool",
                div { class: "lb-multibutton", "data-pools": "",
                    for pool in [None].into_iter().chain(pools.active().map(|p| Some(p.id))) {
                        button {
                            key: "{pool:?}",
                            "aria-pressed": r.pool == pool,
                            class: if r.pool == pool { "lb-multi active" } else { "lb-multi" },
                            "data-pool": pool.map_or_else(|| "any".into(), |p| p.slug()),
                            title: pool.map_or("The widest you and your opponent both play".to_string(), |p| pools.about(p)),
                            onclick: move |_| change(&|r| r.pool = pool),
                            {pool.map_or_else(|| "Any".into(), |p| pools.name(p))}
                        }
                    }
                }
            }
            label { class: "lb-row", "data-option": "rated", title: "A game is rated when everyone in it accepts rated games and is a registered player or a bot",
                span { class: "lb-row-label", "Rated games" }
                Switch { on: r.rated, onclick: move |_| change(&|r| r.rated = !r.rated) }
            }
            div { class: "lb-search",
                if let Some((online, s)) = counts {
                    p { class: "lb-online", "data-online": "{online}",
                        strong { "{online} online" }
                        span {
                            "Searching: {s.humans} "
                            if s.humans == 1 { "person" } else { "people" }
                            ", {s.agents} "
                            if s.agents == 1 { "agent" } else { "agents" }
                        }
                    }
                }
                match queue {
                    Some(q) if q.state == QueueState::Searching => rsx! {
                        p { class: "lb-searching", role: "status", "data-searching": "1",
                            "Searching for a game... {elapsed(q.since, now())}"
                            span { class: "lb-search-what", "{search_text(&q.request, &house.models, &pools)}" }
                        }
                        button { class: "lb-button lb-copper lb-search-button", "data-action": "cancel-search", onclick: cancel, "Cancel" }
                    },
                    Some(q) => rsx! {
                        p { class: "lb-searching", role: "status", "data-matched": q.game_id.clone().unwrap_or_default(), "A game was found." }
                        if let Some(id) = q.game_id.clone() {
                            button {
                                class: "lb-button lb-gold lb-search-button",
                                "data-action": "play",
                                onclick: move |_| { nav.push(Route::Game { id: id.clone() }); },
                                "Play"
                            }
                        }
                        button { class: "lb-button lb-copper lb-search-button", "data-action": "search", onclick: move |_| search(request()), "Search Again" }
                    },
                    None => rsx! {
                        button { class: "lb-button lb-gold lb-search-button", "data-action": "search", onclick: move |_| search(request()), "Find Game" }
                    },
                }
            }
        }
        Fieldset { title: "Bot Game", class: "lb-botmatch",
            p { class: "lb-note", "Play a bot, or an AI agent connected over MCP." }
            if house.left.is_none() && !house.models.is_empty() {
                p { class: "lb-note", "Registered players also play the server's own agents: {house_names.join(\", \")}." }
            }
            if !agents.is_empty() {
                p { class: "lb-note lb-house", "data-house": "{agents.len()}",
                    "For 1 Bot, if nobody joins, play "
                    AgentPicker {
                        models: agents.clone(),
                        value: opponent(),
                        none: "any of them",
                        class: "lb-agent-select",
                        action: "pick-agent",
                        onpick: move |name| opponent.set(name),
                    }
                    if let Some(left) = house.left.filter(|_| !house.models.is_empty()) {
                        " (house agents: {House::left_today(left)})"
                    }
                }
            }
            div { class: "lb-botmatch-buttons",
                for n in 1..=3u8 {
                    button {
                        key: "{n}",
                        class: "lb-button lb-stone lb-botmatch-button",
                        "data-bots": "{n}",
                        disabled: searching,
                        onclick: move |_| search(MatchRequest {
                            players: vec![n + 1],
                            opponents: Opponents::Agents,
                            rated: request.peek().rated,
                            pool: request.peek().pool,
                            options: opponent().filter(|_| n == 1).map(|o| o.options()).unwrap_or_default(),
                            agent: opponent().filter(|_| n == 1).map(|o| o.name().to_owned()),
                        }),
                        if n == 1 { "1 Bot" } else { "{n} Bots" }
                    }
                }
            }
            if agents.len() > 1 {
                AgentMatch { models: agents.clone(), left: house.left.unwrap_or(0), rated: r.rated, pool: r.pool }
            }
        }
    }
}

/// The first agent `models` offers but those `taken`.
fn first_agent(models: &[HouseModel], taken: &[String]) -> Option<AgentSelection> {
    let models = without(models, taken);
    let choice = models
        .iter()
        .find(|m| m.superseded_by.is_none())?
        .default_choice()?;
    Some(AgentSelection::new(
        choice.agent.clone(),
        LaunchOptions::default(),
    ))
}

/// Two agents, the server's or connected bots, playing each other, watched: a table
/// seating both, which starts at once.
#[component]
fn AgentMatch(models: Vec<HouseModel>, left: u32, rated: bool, pool: Option<Pool>) -> Element {
    let ctx = use_lobby();
    let account = use_account();
    let toast = use_toast();
    let nav = navigator();
    let mut picks = use_signal(|| [None::<AgentSelection>, None::<AgentSelection>]);
    let mut busy = use_signal(|| false);
    let offered = |p: &Option<AgentSelection>| {
        p.clone()
            .filter(|p| house_choice(&models, p.name()).is_some())
    };
    let [a, b] = picks();
    let a = offered(&a).or_else(|| first_agent(&models, &[]));
    let a_name: Vec<String> = a.iter().map(|a| a.name().to_owned()).collect();
    let b = offered(&b)
        .filter(|b| !a_name.iter().any(|a| a.eq_ignore_ascii_case(b.name())))
        .or_else(|| first_agent(&models, &a_name));
    let b_name: Vec<String> = b.iter().map(|b| b.name().to_owned()).collect();
    let house_seats = [&a, &b]
        .into_iter()
        .flatten()
        .filter_map(|s| house_choice(&models, s.name()))
        .filter(|(m, _)| m.program != HouseModel::PLAYERS_BOTS)
        .count() as u32;
    let enough = left >= house_seats;
    let ready = a.clone().zip(b.clone()).filter(|_| enough && !busy());
    let blocked = ready.is_none();
    rsx! {
        div { class: "lb-agent-match",
            p { class: "lb-note",
                "Watch two agents play"
                if house_seats == 0 { ":" }
                else if enough { " ({House::left_today(left)} for you):" }
                else { " (it takes {house_seats} of your agent seats; you have {left} left today)." }
            }
            div { class: "lb-agent-match-row",
                AgentPicker {
                    models: without(&models, &b_name),
                    value: a.clone(),
                    class: "lb-agent-select",
                    action: "match-agent-1",
                    onpick: move |pick| picks.write()[0] = pick,
                }
                span { class: "lb-agent-match-vs", "vs" }
                AgentPicker {
                    models: without(&models, &a_name),
                    value: b.clone(),
                    class: "lb-agent-select",
                    action: "match-agent-2",
                    onpick: move |pick| picks.write()[1] = pick,
                }
                button {
                    class: "lb-button lb-stone lb-agent-match-button",
                    "data-action": "watch-agents",
                    disabled: blocked,
                    onclick: move |_| {
                        let Some((a, b)) = ready.clone() else {
                            return;
                        };
                        busy.set(true);
                        spawn(async move {
                            watch_agents(ctx, account, toast, nav, vec![a, b], rated, pool).await;
                            busy.set(false);
                        });
                    },
                    "Watch"
                }
            }
        }
    }
}

/// Create a table or return to the current one.
#[component]
pub fn TableStarter() -> Element {
    let ctx = use_lobby();
    let account = use_account();
    let toast = use_toast();
    let nav = navigator();
    let has_table = ctx.lobby.read().as_ref().is_some_and(|l| l.table.is_some());
    rsx! {
        button {
            class: "lb-button lb-stone lb-create",
            "data-action": "create-table",
            onclick: move |_| {
                spawn(async move {
                    if create_table(ctx, account, toast, nav).await {
                        nav.push(Route::MyTable {});
                    }
                });
            },
            if has_table { "My Table" } else { "Create Table" }
        }
    }
}

/// Takes a seat by its token.
#[component]
fn JoinSeat() -> Element {
    let mut token = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    let nav = navigator();
    let mut join = move || {
        let t = token().trim().to_string();
        if t.is_empty() {
            return;
        }
        error.set(None);
        spawn(async move {
            match api::seat(&t).await {
                Ok(info) => {
                    session::hold(
                        &info.game_id,
                        HeldSeat {
                            seat: info.seat,
                            name: info.name,
                            token: t,
                        },
                    );
                    nav.push(Route::Game { id: info.game_id });
                }
                Err(e) => error.set(Some(e.message)),
            }
        });
    };
    rsx! {
        div { class: "lb-join",
            input {
                class: "lb-input",
                placeholder: "Seat token",
                "aria-label": "Seat token",
                value: "{token}",
                oninput: move |e| token.set(e.value()),
                onkeydown: move |e| {
                    if e.key() == Key::Enter {
                        join();
                    }
                },
            }
            button { class: "lb-button lb-copper lb-join-button", onclick: move |_| join(), "Join" }
            if let Some(e) = error() {
                p { class: "lb-error", "{e}" }
            }
        }
    }
}
