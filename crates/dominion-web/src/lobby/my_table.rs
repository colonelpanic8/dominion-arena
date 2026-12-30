//! My Table: the server's table this account sits at, as dominion.games lays one out
//! (Kingdom Options and Game Options on the left, Players and the table's chat on the
//! right, Ready and Leave Table below). Its host edits the rules and the seats; everyone
//! else sees them. While the table's game runs it shows that game, locked.

use super::agent_picker::{AgentPicker, without};
use super::chat::Chat;
use super::rules::{
    KINGDOM_SLOTS, LandscapeSlot, MAX_PLAYERS, Pick, SLOT_KINDS, Ternary, expansion_icon,
    expansions, free_seat_name, seat_edits, sets_with_removed, waiting_for,
};
use super::seat_link::SeatLink;
use super::selector::CardSelector;
use super::store;
use super::{
    Board, Fieldset, LobbyCtx, LobbyFrame, OptionRow, Switch, Tab, TooltipLayer, UserName,
    create_table, flash, handed_out, show_tooltip, use_lobby, use_toast, use_tooltip,
};
use crate::account::use_account;
use crate::api;
use crate::app::{Route, use_cards};
use crate::assets::use_assets;
use crate::card::{CardSize, CardView};
use crate::platform;
use crate::session;
use dioxus::prelude::*;
use dominion_protocol::api::GameSummary;
use dominion_protocol::lobby::{
    Clock, House, HouseModel, Pool, SeatEdit, SeatKind, TableInfo, TableSeat, UndoRule,
    house_choice,
};
use dominion_protocol::matches::{MAX_GAMES, MIN_GAMES, MatchSettings, MatchStage};

/// The table's game as `/api/games` lists it, asked again every few seconds while the
/// game runs.
fn use_table_game(ctx: LobbyCtx) -> Signal<Option<GameSummary>> {
    let mut summary = use_signal(|| None::<GameSummary>);
    let watched = use_memo(move || ctx.table().and_then(|t| t.game));
    use_resource(move || {
        let id = watched();
        async move {
            let Some(id) = id else {
                return;
            };
            loop {
                if let Ok(found) = api::game_summary(&id).await
                    && *summary.peek() != found
                {
                    summary.set(found);
                }
                platform::sleep(2000).await;
            }
        }
    });
    summary
}

#[component]
pub fn MyTableTab() -> Element {
    let ctx = use_lobby();
    let selector = use_signal(|| false);
    let study = use_signal(|| None::<String>);
    let loaded = ctx.lobby.read().is_some();
    let table = ctx.table();
    let host = ctx.is_host();
    let summary = use_table_game(ctx);
    let running = table.as_ref().and_then(|t| t.game.clone());
    let game = summary().filter(|g| Some(&g.game_id) == running.as_ref());
    rsx! {
        LobbyFrame { tab: Tab::MyTable,
            if let Some(t) = table {
                if running.is_some() {
                    div { class: "lb-table-content lb-locked", "data-table": "{t.id}",
                        div { class: "lb-table-main",
                            if let Some(g) = game.clone() {
                                LockedKingdom { game: g, study }
                            }
                        }
                        div { class: "lb-table-side",
                            if let Some(g) = game.clone() {
                                LockedPlayers { game: g.clone() }
                                SeatLinks { game: g }
                            }
                            TableChat { table: t.id.clone() }
                        }
                    }
                } else {
                    div {
                        class: if host { "lb-table-content" } else { "lb-table-content lb-readonly" },
                        "data-table": "{t.id}",
                        "data-host": "{host}",
                        div { class: "lb-table-main",
                            KingdomOptions { selector, study }
                            GameOptions {}
                        }
                        div { class: "lb-table-side",
                            Players {}
                            if let Some(last) = t.last_game.clone() {
                                p { class: "lb-last-game", "data-last-game": "{last}",
                                    "Game {last} has ended. "
                                    Link { to: Route::Game { id: last.clone() }, "Its score" }
                                }
                            }
                            TableChat { table: t.id.clone() }
                        }
                    }
                    if selector() && host {
                        div { class: "lb-selector-shield", onclick: { let mut selector = selector; move |_| selector.set(false) } }
                        CardSelector { selector, study }
                    }
                }
                TableButtons { table: t }
                StudyView { study }
            } else if loaded {
                NoTable {}
            }
            TooltipLayer {}
        }
    }
}

/// What My Table shows to someone who sits at none.
#[component]
fn NoTable() -> Element {
    let ctx = use_lobby();
    let account = use_account();
    let toast = use_toast();
    let nav = navigator();
    rsx! {
        div { class: "lb-no-table",
            p { "You aren't sitting at a table." }
            button {
                class: "lb-button lb-gold lb-starter-button",
                "data-action": "create-table",
                onclick: move |_| { spawn(async move { create_table(ctx, account, toast, nav).await; }); },
                "Create Table"
            }
            button {
                class: "lb-button lb-copper lb-starter-button",
                onclick: move |_| { nav.push(Route::Tables {}); },
                "Join a Table"
            }
        }
    }
}

/// The table's chat, where dominion.games has it: under the players.
#[component]
pub(crate) fn TableChat(table: String) -> Element {
    rsx! {
        for channel in [format!("table-{table}")] {
            Chat { key: "{channel}", channel, title: "Table Chat", class: "lb-table-chat" }
        }
    }
}

/// The card selector, for pages outside the lobby (the score page's Edit Table).
#[component]
pub fn CardSelectorFor(selector: Signal<bool>, study: Signal<Option<String>>) -> Element {
    rsx! { CardSelector { selector, study } }
}

/// A card large over a dim backdrop, with links to the other cards in its pile.
#[component]
pub fn StudyView(study: Signal<Option<String>>) -> Element {
    let cards = use_cards();
    let Some(name) = study() else {
        return rsx! {};
    };
    let members = cards.pile_members(&name);
    rsx! {
        div { class: "lb-study", onclick: move |_| study.set(None),
            if members.len() > 1 {
                div { class: "lb-study-pile",
                    for member in members {
                        button {
                            key: "{member.name}",
                            class: "lb-oval",
                            class: if member.name == name { "active" },
                            r#type: "button",
                            onclick: {
                                let name = member.name.clone();
                                move |e| {
                                    e.stop_propagation();
                                    study.set(Some(name.clone()));
                                }
                            },
                            "{member.name}"
                        }
                    }
                }
            }
            div { class: "lb-study-card",
                CardView { name, size: CardSize::Full }
            }
        }
    }
}

#[component]
pub fn KingdomOptions(selector: Signal<bool>, study: Signal<Option<String>>) -> Element {
    let cards = use_cards();
    let ctx = use_lobby();
    let host = ctx.is_host();
    let refused = ctx.refused.read().clone();
    let Some(r) = ctx.rules.read().clone() else {
        return rsx! {};
    };
    let code = r.kingdom_code(&cards);
    let all = expansions(&cards);
    rsx! {
        Fieldset { title: "Kingdom Options", class: "lb-kingdom-options",
            KingdomDisplay { selector, study }
            if !code.is_empty() {
                div { class: "lb-kingdom-code", "data-kingdom-code": "{code}", "{code}" }
            }
            CardPools {}
            Expansions {}
            RemovedCards {}
            div { class: "lb-special-rules",
                if host {
                    button {
                        class: if selector() { "lb-button lb-stone lb-selector-button activated" } else { "lb-button lb-stone lb-selector-button" },
                        "data-action": "select-kingdom",
                        onclick: move |e| {
                            e.stop_propagation();
                            selector.set(!selector());
                        },
                        "Select Kingdom Cards"
                    }
                }
                SpecialSelector { colonies: true, value: r.colonies }
                SpecialSelector { colonies: false, value: r.shelters }
            }
            OptionRow { label: "Respected Cards",
                div { class: "lb-multibutton",
                    div {
                        class: if r.respect_banned { "lb-multi active" } else { "lb-multi" },
                        "data-action": "respect-banned",
                        title: "Never deal the cards on the Banned cards lists (Cardlists) of the players at the table",
                        onclick: move |_| ctx.edit(|r| r.respect_banned = !r.respect_banned),
                        "Banned"
                    }
                }
            }
            if host {
                div { class: "lb-load-clear",
                    div {
                        class: "lb-oval",
                        "data-action": "clear-selection",
                        onclick: move |_| {
                            let all = all.clone();
                            ctx.edit(move |r| r.clear_selection(&all));
                        },
                        "Clear Selection"
                    }
                }
                if let Some(why) = refused {
                    p { class: "lb-refused", role: "alert", "Not saved: {why}" }
                }
            }
        }
    }
}

/// The ten Kingdom slots (filled from the bottom left) and the landscape slots.
#[component]
fn KingdomDisplay(selector: Signal<bool>, study: Signal<Option<String>>) -> Element {
    let cards = use_cards();
    let ctx = use_lobby();
    let host = ctx.is_host();
    let assets = use_assets();
    let tip = use_tooltip();
    let Some(r) = ctx.rules.read().clone() else {
        return rsx! {};
    };
    let blanks = super::rules::KINGDOM_SLOTS.saturating_sub(r.kingdom.len());
    let mut picks: Vec<(usize, Pick)> = r.kingdom.iter().cloned().enumerate().collect();
    picks.sort_by(|(_, a), (_, b)| match (a, b) {
        (Pick::Card(a), Pick::Card(b)) => match (cards.get(a), cards.get(b)) {
            (Some(x), Some(y)) => super::rules::card_order(&cards, x, y),
            _ => a.cmp(b),
        },
        (Pick::Card(_), Pick::FromSet(_)) => std::cmp::Ordering::Less,
        (Pick::FromSet(_), Pick::Card(_)) => std::cmp::Ordering::Greater,
        (Pick::FromSet(a), Pick::FromSet(b)) => a.cmp(b),
    });
    let narrow = r.landscape_count() < 2;
    rsx! {
        div { class: "lb-kingdom-display",
            div { class: "lb-kingdom-cards",
                for (i, pick) in picks {
                    match pick {
                        Pick::Card(name) => rsx! {
                            div {
                                key: "c{name}",
                                class: "lb-kcard clickable",
                                "data-required": "{name}",
                                onclick: {
                                    let name = name.clone();
                                    move |e: MouseEvent| {
                                        e.stop_propagation();
                                        let name = name.clone();
                                        ctx.edit(move |r| r.remove(&name));
                                    }
                                },
                                oncontextmenu: {
                                    let name = name.clone();
                                    move |e: MouseEvent| {
                                        e.prevent_default();
                                        study.set(Some(name.clone()));
                                    }
                                },
                                CardView { name: name.clone(), size: CardSize::Mini }
                                div { class: "lb-red-cross" }
                            }
                        },
                        Pick::FromSet(set) => rsx! {
                            div {
                                key: "s{i}{set}",
                                class: "lb-kcard clickable",
                                "data-from-set": "{set}",
                                onclick: move |e: MouseEvent| {
                                    e.stop_propagation();
                                    ctx.edit(move |r| r.remove_pick(i));
                                },
                                SetTile { set: set.clone() }
                                div { class: "lb-red-cross" }
                            }
                        },
                    }
                }
                for i in 0..blanks {
                    div {
                        key: "b{i}",
                        class: if selector() { "lb-kcard lb-blank clickable active" } else { "lb-kcard lb-blank clickable" },
                        onclick: move |e: MouseEvent| {
                            e.stop_propagation();
                            if host {
                                selector.set(true);
                            }
                        },
                        div { class: "lb-back" }
                    }
                }
            }
            div { class: if narrow { "lb-landscapes narrow" } else { "lb-landscapes" },
                for name in r.landscapes.iter().cloned() {
                    div {
                        key: "l{name}",
                        class: "lb-lcard clickable",
                        "data-required": "{name}",
                        onclick: {
                            let name = name.clone();
                            move |e: MouseEvent| {
                                e.stop_propagation();
                                let name = name.clone();
                                ctx.edit(move |r| r.remove(&name));
                            }
                        },
                        oncontextmenu: {
                            let name = name.clone();
                            move |e: MouseEvent| {
                                e.prevent_default();
                                study.set(Some(name.clone()));
                            }
                        },
                        CardView { name: name.clone(), size: CardSize::Mini }
                        div { class: "lb-red-cross" }
                    }
                }
                for (i, slot) in r.slots.iter().copied().enumerate() {
                    LandscapeSelector { key: "slot{i}-{slot.kinds}-{slot.empty}", index: i, slot }
                }
                if host && r.landscape_count() < super::rules::MAX_LANDSCAPES {
                    div {
                        class: "lb-lcard lb-add-landscape",
                        "data-action": "add-landscape",
                        onmouseenter: move |e| show_tooltip(tip, "Create a new slot for landscape cards and then select which types of landscapes can appear in it.".into(), &e),
                        onmouseleave: move |_| { let mut tip = tip; tip.set(None); },
                        onclick: move |_| { let mut tip = tip; tip.set(None); ctx.edit(|r| r.add_slot()); },
                        if assets.has("images/elements/add.png") { div { class: "lb-add-inner" } } else { span { class: "lb-glyph", "+" } }
                    }
                }
            }
        }
    }
}

/// A card back with an expansion's name and symbol: a random card from it.
#[component]
pub fn SetTile(set: String) -> Element {
    let assets = use_assets();
    let icon = assets.file_url(&expansion_icon(&set));
    rsx! {
        div { class: "lb-back" }
        div { class: "lb-set-wash" }
        div { class: "lb-set-title", "{set}" }
        if let Some(src) = icon {
            img { class: "lb-set-icon", src, alt: "" }
        }
    }
}

/// A landscape slot: the strips of what it may be; hovering opens them, a click on one
/// toggles that kind, the dice whether it may stay empty, the minus removes it.
#[component]
fn LandscapeSelector(index: usize, slot: LandscapeSlot) -> Element {
    let ctx = use_lobby();
    let assets = use_assets();
    let mut tip = use_tooltip();
    let mut hovered = use_signal(|| false);
    let toggle = move |kind: Option<usize>| {
        ctx.edit(move |r| {
            if let Some(s) = r.slots.get_mut(index)
                && !s.toggle(kind)
            {
                r.slots.remove(index);
            }
        });
    };
    let describe = slot.describe();
    rsx! {
        div {
            class: if hovered() { "lb-lcard lb-lselector hovered" } else { "lb-lcard lb-lselector" },
            "data-slot": "{index}",
            onmouseenter: move |e| { hovered.set(true); show_tooltip(tip, describe.clone(), &e); },
            onmouseleave: move |_| { hovered.set(false); tip.set(None); },
            div { class: "lb-lselector-body",
                div {
                    class: "lb-lselector-remove",
                    title: "Remove",
                    onclick: move |e: MouseEvent| {
                        e.stop_propagation();
                        tip.set(None);
                        ctx.edit(move |r| { if index < r.slots.len() { r.slots.remove(index); } });
                    },
                }
                for (i, kind) in SLOT_KINDS.iter().enumerate() {
                    div { key: "{kind}", class: "lb-lselector-part-box",
                        div {
                            class: if slot.takes(i) { "lb-lselector-part active" } else { "lb-lselector-part" },
                            "data-kind": "{kind}",
                            style: match assets.file_url(&format!("images/cards/templates/{}-selector.webp", kind.to_lowercase())) {
                                Some(u) => format!("background-image: url('{u}')"),
                                None => String::new(),
                            },
                            onclick: move |e: MouseEvent| { e.stop_propagation(); toggle(Some(i)); },
                            div { class: "lb-lselector-text", "{kind}" }
                        }
                    }
                }
                div {
                    class: if slot.empty { "lb-lselector-none" } else { "lb-lselector-none inactive" },
                    title: "May stay empty",
                    onclick: move |e: MouseEvent| { e.stop_propagation(); toggle(None); },
                }
            }
        }
    }
}

/// The card pools, each turning on its own expansions.
#[component]
fn CardPools() -> Element {
    let pools = super::use_card_pools();
    let ctx = use_lobby();
    let cards = use_cards();
    let all = expansions(&cards);
    let host = ctx.is_host();
    let Some(r) = ctx.rules.read().clone() else {
        return rsx! {};
    };
    rsx! {
        div { class: "lb-row", role: "group", "aria-label": "Card pool",
            div { class: "lb-row-label", title: "Reset card choices for a random deal from a leaderboard pool", "Card Pool" }
            div { class: "lb-row-rule" }
            div { class: "lb-multibutton", "data-pools": "",
                for definition in pools.active().cloned() {
                    {
                        let pool = definition.id;
                        let active = r.deals_from(&definition, &all);
                        let all = all.clone();
                        rsx! {
                            button {
                                key: "{pool}",
                                class: if active { "lb-multi active" } else { "lb-multi" },
                                "data-pool": "{pool}",
                                "aria-pressed": active,
                                disabled: !host,
                                title: definition.about(),
                                onclick: move |_| { ctx.edit(|r| r.deal_from(&definition, &all)); },
                                {pools.name(pool)}
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The expansions random cards come from, and All.
#[component]
fn Expansions() -> Element {
    let ctx = use_lobby();
    let cards = use_cards();
    let assets = use_assets();
    let tip = use_tooltip();
    let all = expansions(&cards);
    let Some(on) = ctx.rules.read().as_ref().map(|r| r.sets.clone()) else {
        return rsx! {};
    };
    let any = !on.is_empty();
    rsx! {
        div { class: "lb-expansions",
            for set in all.iter().cloned() {
                {
                    let active = on.contains(&set);
                    let icon = assets.file_url(&expansion_icon(&set));
                    let s2 = set.clone();
                    let s3 = set.clone();
                    rsx! {
                        div {
                            key: "{set}",
                            class: if active { "lb-expansion active" } else { "lb-expansion" },
                            "data-set": "{set}",
                            onmouseenter: move |e| show_tooltip(tip, s2.clone(), &e),
                            onmouseleave: move |_| { let mut tip = tip; tip.set(None); },
                            onclick: move |_| { let s = s3.clone(); ctx.edit(move |r| r.toggle_set(&s)); },
                            if let Some(src) = icon {
                                img { class: "lb-expansion-icon", src, alt: "{set}" }
                            } else {
                                span { class: "lb-glyph", "{set.chars().next().unwrap_or('?')}" }
                            }
                        }
                    }
                }
            }
            {
                let all2 = all.clone();
                rsx! {
                    div {
                        class: if any { "lb-expansion active" } else { "lb-expansion" },
                        "data-set": "All",
                        onmouseenter: move |e| show_tooltip(tip, "All".into(), &e),
                        onmouseleave: move |_| { let mut tip = tip; tip.set(None); },
                        onclick: move |_| { let all = all2.clone(); ctx.edit(move |r| r.toggle_all_sets(&all)); },
                        if let Some(src) = assets.file_url("images/elements/fullscreen-icon.png") {
                            img { class: "lb-expansion-icon", src, alt: "All" }
                        } else {
                            span { class: "lb-glyph", "All" }
                        }
                    }
                }
            }
        }
    }
}

/// Which expansions also deal the cards their second editions removed: none, those picked
/// one by one, or every one that is on.
#[component]
fn RemovedCards() -> Element {
    let ctx = use_lobby();
    let cards = use_cards();
    let sets = sets_with_removed(&cards, &expansions(&cards));
    let Some(r) = ctx.rules.read().clone() else {
        return rsx! {};
    };
    let host = ctx.is_host();
    let on = r.removed_from;
    let usable: Vec<String> = (sets.iter())
        .filter(|s| r.sets.contains(*s))
        .cloned()
        .collect();
    let all = !usable.is_empty() && usable.iter().all(|s| on.contains(s));
    rsx! {
        div { class: "lb-removed", role: "group", "aria-label": "Removed cards",
            div { class: "lb-row",
                div { class: "lb-row-label", title: "Cards a second edition took out of its expansion", "Removed Cards" }
                div { class: "lb-row-rule" }
                div { class: "lb-multibutton",
                    button {
                        class: if on.is_empty() { "lb-multi active" } else { "lb-multi" },
                        "data-action": "current-only",
                        "aria-pressed": on.is_empty(),
                        disabled: !host,
                        title: "Deal only the cards in each expansion's current edition",
                        onclick: move |_| ctx.edit(|r| r.removed_from.clear()),
                        "Current only"
                    }
                    button {
                        class: if all { "lb-multi active" } else { "lb-multi" },
                        "data-action": "include-removed",
                        "aria-pressed": all,
                        disabled: !host || usable.is_empty(),
                        title: "Also deal the removed cards of every expansion that is on",
                        onclick: move |_| {
                            let sets = usable.clone();
                            ctx.edit(move |r| r.include_removed(&sets));
                        },
                        "Include all"
                    }
                }
            }
            div { class: "lb-removed-sets",
                for set in sets {
                    {
                        let active = on.contains(&set);
                        let s = set.clone();
                        rsx! {
                            button {
                                key: "{set}",
                                class: if active { "lb-multi active" } else { "lb-multi" },
                                "data-removed-set": "{set}",
                                "aria-pressed": active,
                                disabled: !host,
                                title: if active { "Deal only {set}'s current cards" } else { "Also deal the cards removed from {set}" },
                                onclick: move |_| { let s = s.clone(); ctx.edit(move |r| r.toggle_removed(&s)); },
                                "{set}"
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Colonies (Colony and Platinum, or Province and Gold) or Shelters (Hovel, Necropolis
/// and Overgrown Estate, or three Estates), a dice while Random, and the oval saying
/// which. A click cycles Random, Yes, No.
#[component]
fn SpecialSelector(colonies: bool, value: Ternary) -> Element {
    let ctx = use_lobby();
    let shown: &[&str] = match (colonies, value) {
        (true, Ternary::No) => &["Province", "Gold"],
        (true, _) => &["Colony", "Platinum"],
        (false, Ternary::No) => &["Estate", "Estate", "Estate"],
        (false, _) => &["Hovel", "Necropolis", "Overgrown Estate"],
    };
    let label = format!(
        "{}: {}",
        if colonies { "Colonies" } else { "Shelters" },
        value.label()
    );
    rsx! {
        div {
            class: "lb-special",
            "data-special": if colonies { "colonies" } else { "shelters" },
            "data-value": "{value.label()}",
            onclick: move |_| ctx.edit(move |r| {
                if colonies {
                    r.colonies = r.colonies.cycle();
                } else {
                    r.shelters = r.shelters.cycle();
                }
            }),
            div { class: "lb-special-cards",
                for (i, name) in shown.iter().enumerate() {
                    div { key: "{i}", class: "lb-special-crop", style: "z-index: {i}",
                        div { class: "lb-kcard",
                            CardView { name: name.to_string(), size: CardSize::Mini }
                        }
                    }
                }
                if value == Ternary::Random {
                    div { class: "lb-dice" }
                }
            }
            div { class: if value == Ternary::Yes { "lb-oval lb-special-button active" } else { "lb-oval lb-special-button" }, "{label}" }
        }
    }
}

/// The card pool a rated table's game counts in, or why it can't be rated.
#[component]
fn PoolNote(pool: Option<Pool>, missing: Vec<String>) -> Element {
    let pools = super::use_card_pools();
    rsx! {
        p { class: "lb-note", "data-pool": pool.map_or_else(|| "none".into(), |p| p.slug()),
            match pool {
                Some(pool) => rsx! {
                    "Rated in the "
                    Link { class: "lb-seat-link", to: Board::Pool(pool).route(), title: pools.about(pool), {pools.name(pool)} }
                    " card pool."
                },
                None => rsx! {
                    "Unrated. Choose a pool above to reset the deal. Exact pools require every pile and landscape."
                    if !missing.is_empty() {
                        span { " Missing from {pools.name(Pool::Wide)} • " {missing.join(", ")} }
                    }
                },
            }
        }
    }
}

#[component]
pub fn GameOptions() -> Element {
    let pools = super::use_card_pools();
    let account = use_account();
    let admin = account.me.read().as_ref().is_some_and(|me| me.admin);
    let ctx = use_lobby();
    let host = ctx.is_host();
    let Some(r) = ctx.rules.read().clone() else {
        return rsx! {};
    };
    let custom = !admin && !r.random_deal(&pools, &ctx.sets.read());
    rsx! {
        Fieldset { title: "Game Options", class: "lb-game-options",
            MatchOptions {}
            OptionRow { label: "Turn limit",
                input {
                    class: "lb-rule-input",
                    "data-field": "turn-limit",
                    placeholder: "none",
                    readonly: !host,
                    value: "{r.turn_limit}",
                    oninput: move |e| { let v = e.value(); ctx.edit(move |r| r.turn_limit = v); },
                }
            }
            label { class: "lb-row", "data-option": "rated", title: "The game counts for ratings when every seat is a different registered player or bot",
                span { class: "lb-row-label", "Rated game" }
                span { class: "lb-row-rule" }
                Switch { on: r.rated, fixed: !host || custom, onclick: move |_| ctx.edit(|r| r.rated = !r.rated) }
            }
            if custom && host {
                p { class: "lb-note", "Custom deals are unrated. Select a card pool to reset the deal and enable ratings." }
            }
            if let Some(table) = ctx.table().filter(|_| r.rated) {
                PoolNote { pool: table.pool, missing: table.missing }
            }
            label { class: "lb-row", "data-option": "watchable", title: "Anyone may watch the game, signed in or not, with every player's hand and full deck visible",
                span { class: "lb-row-label", "Spectators allowed" }
                span { class: "lb-row-rule" }
                Switch { on: r.watchable, fixed: !host, onclick: move |_| ctx.edit(|r| r.watchable = !r.watchable) }
            }
            label { class: "lb-row", "data-option": "timed", title: "A player who must decide and has left, or takes too long, forfeits",
                span { class: "lb-row-label", "Timed: leaving forfeits" }
                span { class: "lb-row-rule" }
                Switch { on: r.timed, fixed: !host, onclick: move |_| ctx.edit(|r| r.timed = !r.timed) }
            }
            div { class: "lb-row", "data-option": "clock", title: "A chess clock: each player's time runs only while they must decide, and grows at the start of each of their turns. Whoever runs out forfeits",
                div { class: "lb-row-label", "Clock" }
                div { class: "lb-row-rule" }
                select {
                    class: "lb-agent-select",
                    "data-field": "clock",
                    disabled: !host,
                    onchange: move |e| {
                        let value = e.value();
                        let clock = Clock::PRESETS.iter().find(|(name, _)| *name == value).map(|(_, c)| *c);
                        if value == "off" || clock.is_some() {
                            ctx.edit(move |r| r.clock = clock);
                        }
                    },
                    option { value: "off", selected: r.clock.is_none(), "Off" }
                    for (name, clock) in Clock::PRESETS {
                        option { key: "{name}", value: "{name}", selected: r.clock == Some(clock), "{clock.label()}" }
                    }
                    if let Some(custom) = r.clock.filter(|c| c.preset().is_none()) {
                        option { value: "custom", selected: true, "{custom.label()}" }
                    }
                }
            }
            div { class: "lb-row", "data-option": "undo", title: "Whether players may take back answers, which shows them what would have happened. With permission, every other player must allow each undo (the server's agents always do)",
                div { class: "lb-row-label", "Undo" }
                div { class: "lb-row-rule" }
                select {
                    class: "lb-agent-select",
                    "data-field": "undo",
                    disabled: !host,
                    onchange: move |e| {
                        let rule = UndoRule::ALL.into_iter().find(|u| format!("{u:?}") == e.value());
                        if let Some(rule) = rule {
                            ctx.edit(move |r| r.undo = rule);
                        }
                    },
                    for rule in UndoRule::ALL {
                        option { key: "{rule:?}", value: "{rule:?}", selected: r.undo == rule, "{rule.label()}" }
                    }
                }
            }
            FeaturedCards {}
        }
    }
}

/// Whether the table's two players play a match, and how long a one.
#[component]
fn MatchOptions() -> Element {
    let ctx = use_lobby();
    let host = ctx.is_host();
    let table = ctx.table();
    let Some(r) = ctx.rules.read().clone() else {
        return rsx! {};
    };
    let two = table.as_ref().is_some_and(|t| t.seats.len() == 2);
    let agents = table.as_ref().map_or(0, |t| {
        let house = |s: &&TableSeat| {
            s.kind == SeatKind::Agent && s.user.as_ref().is_some_and(|u| u.owner.is_none())
        };
        t.seats.iter().filter(house).count() as u32
    });
    let left = (ctx.lobby.read().as_ref())
        .and_then(|l| l.house.left)
        .filter(|left| *left != House::UNLIMITED);
    let set = move |change: fn(&mut MatchSettings)| {
        ctx.edit(move |r| {
            if let Some(m) = &mut r.match_settings {
                change(m);
                *m = m.with_games(m.games);
            }
        });
    };
    rsx! {
        label { class: "lb-row", "data-option": "match", title: "The two players play a number of games in a row, taking turns going first, with a score",
            span { class: "lb-row-label", "Play a match" }
            span { class: "lb-row-rule" }
            Switch {
                on: r.match_settings.is_some(),
                fixed: !host || (!two && r.match_settings.is_none()),
                onclick: move |_| ctx.edit(|r| {
                    r.match_settings = match r.match_settings {
                        Some(_) => None,
                        None => Some(MatchSettings::default()),
                    };
                }),
            }
        }
        if let Some(m) = r.match_settings {
            div { class: "lb-match-options",
                label { class: "lb-row", "data-option": "match-games",
                    span { class: "lb-row-label", "Games" }
                    span { class: "lb-row-rule" }
                    input {
                        key: "{m.games}",
                        class: "lb-rule-input",
                        r#type: "number",
                        min: "{MIN_GAMES}",
                        max: "{MAX_GAMES}",
                        step: if m.mirrored { "2" } else { "1" },
                        "data-field": "match-games",
                        readonly: !host,
                        value: "{m.games}",
                        onchange: move |e| {
                            let games = e.value().trim().parse::<u32>().unwrap_or(m.games);
                            ctx.edit(move |r| r.match_settings = Some(m.with_games(games)));
                        },
                    }
                }
                label { class: "lb-row", "data-option": "match-mirrored", title: "Each kingdom is played a second time with the other player first",
                    span { class: "lb-row-label", "Play each kingdom twice" }
                    span { class: "lb-row-rule" }
                    Switch { on: m.mirrored, fixed: !host, onclick: move |_| set(|m| m.mirrored = !m.mirrored) }
                }
                label { class: "lb-row", "data-option": "match-stop", title: "The match ends once whoever is behind can't catch up",
                    span { class: "lb-row-label", "Stop when decided" }
                    span { class: "lb-row-rule" }
                    Switch { on: m.stop_when_decided, fixed: !host, onclick: move |_| set(|m| m.stop_when_decided = !m.stop_when_decided) }
                }
                if let Some(left) = left.filter(|left| host && agents * m.games > *left) {
                    p { class: "lb-note", "You have {left} agent seats left today and this match takes {agents * m.games}. It will wait for more." }
                }
            }
        }
    }
}

/// The featured pool: cards some Kingdom and landscape slots are dealt from first, added by
/// name or a whole set at a time, and how many slots.
#[component]
fn FeaturedCards() -> Element {
    let ctx = use_lobby();
    let cards = use_cards();
    let toast = use_toast();
    let host = ctx.is_host();
    let mut query = use_signal(String::new);
    // Remounts the set picker after each pick, back on its prompt.
    let mut picks = use_signal(|| 0u32);
    let presets = use_resource(|| async { api::presets().await.unwrap_or_default() });
    let Some(r) = ctx.rules.read().clone() else {
        return rsx! {};
    };
    let featured = r.featured.clone();
    let presets = presets.read().clone().unwrap_or_default();
    let sets = expansions(&cards);
    let shortfall = featured.shortfall(&cards);
    let slots = r.slots.len();
    let db = cards.clone();
    let mut submit = move || {
        let text = query();
        if text.trim().is_empty() {
            return;
        }
        let db = db.clone();
        let mut unknown = vec![];
        ctx.edit(|r| unknown = r.featured.apply_text(&db, &text));
        if !unknown.is_empty() {
            flash(
                toast,
                format!(
                    "No cards or sets matching \"{}\" were found.",
                    unknown.join(", ")
                ),
            );
        }
        query.set(String::new());
    };
    let db = cards.clone();
    let count = move |kingdom: bool, value: String| {
        let max = if kingdom { KINGDOM_SLOTS } else { slots };
        let Ok(n) = value.trim().parse::<u8>() else {
            return;
        };
        let n = n.min(max as u8);
        ctx.edit(move |r| {
            if kingdom {
                r.featured.kingdom = n;
            } else {
                r.featured.landscapes = n;
            }
        });
    };
    rsx! {
        div { class: "lb-featured", "data-option": "featured",
            div { class: "lb-row", title: "Cards the kingdom features: some of its Kingdom and landscape slots are dealt from them first, the rest as usual",
                div { class: "lb-row-label", "Featured cards" }
                div { class: "lb-row-rule" }
                if host && !presets.is_empty() {
                    select {
                        key: "preset-{picks}",
                        class: "lb-agent-select",
                        "data-field": "featured-preset",
                        onchange: {
                            let presets = presets.clone();
                            move |e: Event<FormData>| {
                                let name = e.value();
                                if let Some(preset) = presets.iter().find(|p| p.name == name).cloned() {
                                    ctx.edit(move |r| r.featured.apply_preset(&preset));
                                }
                                picks += 1;
                            }
                        },
                        option { value: "", selected: true, "Preset…" }
                        for preset in presets.iter() {
                            option { key: "{preset.name}", value: "{preset.name}", title: "{preset.about}", "{preset.name}" }
                        }
                    }
                }
                if host {
                    select {
                        key: "{picks}",
                        class: "lb-agent-select",
                        "data-field": "featured-set",
                        onchange: move |e| {
                            let set = e.value();
                            if !set.is_empty() {
                                let db = db.clone();
                                ctx.edit(move |r| { r.featured.add_set(&db, &set); });
                            }
                            picks += 1;
                        },
                        option { value: "", selected: true, "Add a set…" }
                        for set in sets {
                            option { key: "{set}", value: "{set}", "{set}" }
                        }
                    }
                } else if featured.cards.is_empty() && featured.preset.is_none() {
                    span { class: "lb-featured-none", "None" }
                }
            }
            if host {
                input {
                    class: "lb-input lb-featured-input",
                    "data-field": "featured-cards",
                    placeholder: "Card or set names, Enter adds",
                    value: "{query}",
                    oninput: move |e| query.set(e.value()),
                    onkeydown: move |e| {
                        if e.key() == Key::Enter {
                            submit();
                        }
                    },
                }
            }
            if !featured.cards.is_empty() || featured.preset.is_some() {
                div { class: "lb-featured-cards",
                    if let Some(preset) = &featured.preset {
                        span { class: "lb-featured-preset", "data-preset": "{preset}", "{preset}" }
                    }
                    for name in featured.cards.iter().cloned() {
                        span { key: "{name}", class: "lb-featured-card", "data-featured": "{name}",
                            "{name}"
                            if host {
                                button {
                                    class: "lb-featured-remove",
                                    "aria-label": "Remove {name}",
                                    onclick: {
                                        let name = name.clone();
                                        move |_| { let name = name.clone(); ctx.edit(move |r| r.featured.remove(&name)); }
                                    },
                                    "×"
                                }
                            }
                        }
                    }
                    if host {
                        button { class: "lb-oval", "data-action": "clear-featured", onclick: move |_| ctx.edit(|r| r.featured.clear()), "Clear" }
                    }
                }
                OptionRow { label: "Kingdom slots from the pool",
                    input {
                        class: "lb-rule-input lb-featured-count",
                        r#type: "number",
                        "data-field": "featured-kingdom",
                        min: "0",
                        max: "{KINGDOM_SLOTS}",
                        readonly: !host,
                        value: "{featured.kingdom}",
                        oninput: move |e| count(true, e.value()),
                    }
                }
                OptionRow { label: "Landscape slots from the pool",
                    input {
                        class: "lb-rule-input lb-featured-count",
                        r#type: "number",
                        "data-field": "featured-landscapes",
                        min: "0",
                        max: "{slots}",
                        readonly: !host,
                        value: "{featured.landscapes}",
                        oninput: move |e| count(false, e.value()),
                    }
                }
                if let Some(note) = shortfall {
                    p { class: "lb-note lb-featured-note", role: "status", "{note}" }
                }
            }
        }
    }
}

/// Replaces the table's seats with what `f` makes of them.
fn change_seats(
    ctx: LobbyCtx,
    toast: Signal<Option<String>>,
    f: impl FnOnce(&TableInfo, &mut Vec<SeatEdit>),
) {
    let Some(table) = ctx.table_now() else {
        return;
    };
    let mut seats = seat_edits(&table.seats);
    f(&table, &mut seats);
    spawn(ctx.set_seats(toast, seats));
}

/// Notes whether the token seat `name` of `table` is played at this screen.
fn play_here(table: &str, name: &str, here: bool) {
    let mut names = store::here(table);
    names.retain(|n| n != name);
    if here {
        names.push(name.to_string());
    }
    store::set_here(table, &names);
}

/// A token seat's name, which its host may change: sent once the typing has stopped.
#[component]
fn TokenName(index: usize, name: String, editable: bool) -> Element {
    let ctx = use_lobby();
    let toast = use_toast();
    let mut draft = use_signal(|| None::<String>);
    let mut typed = use_signal(|| 0u32);
    if !editable {
        return rsx! { span { class: "lb-person-fixed", "{name}" } };
    }
    rsx! {
        input {
            class: "lb-person-input",
            maxlength: "32",
            value: draft().unwrap_or(name),
            oninput: move |e| {
                let text = e.value();
                draft.set(Some(text.clone()));
                let n = typed() + 1;
                typed.set(n);
                spawn(async move {
                    platform::sleep(600).await;
                    let new = text.trim().to_string();
                    if *typed.peek() != n || new.is_empty() {
                        return;
                    }
                    let Some(table) = ctx.table_now() else {
                        return;
                    };
                    let old = table.seats.get(index).and_then(|s| s.name.clone());
                    let mut seats = seat_edits(&table.seats);
                    if seats.get(index) != old.clone().map(SeatEdit::Token).as_ref() {
                        return;
                    }
                    seats[index] = SeatEdit::Token(new.clone());
                    let mut here = store::here(&table.id);
                    for n in here.iter_mut().filter(|n| Some(&**n) == old.as_ref()) {
                        *n = new.clone();
                    }
                    store::set_here(&table.id, &here);
                    ctx.set_seats(toast, seats).await;
                    if *typed.peek() == n {
                        draft.set(None);
                    }
                });
            },
        }
    }
}

/// The seats: the players sitting at the table with their rating, whether they are
/// here and whether they are ready; the seats played by token, at this screen or handed
/// out; the open ones. The host changes them.
#[component]
pub fn Players() -> Element {
    let ctx = use_lobby();
    let toast = use_toast();
    let assets = use_assets();
    let tip = use_tooltip();
    let mut redraw = use_signal(|| 0u32);
    let _ = redraw();
    let Some(t) = ctx.table() else {
        return rsx! {};
    };
    let host = ctx.is_host() && t.game.is_none();
    let editable = t.game.is_none();
    let me = ctx
        .lobby
        .read()
        .as_ref()
        .and_then(|l| l.you.as_ref().map(|y| y.user.name.clone()));
    let randomize = ctx.rules.read().as_ref().is_some_and(|r| r.randomize_order);
    let here = store::here(&t.id);
    let filled = t.seats.iter().filter(|s| s.kind != SeatKind::Open).count();
    let has_add = assets.has("images/elements/add.png");
    let chevrons = assets.has("images/elements/white-chevron-up.png");
    let icon = move |name: &str, path: &str, glyph: &str| -> (String, Option<String>) {
        let has = assets.has(path);
        (
            format!("lb-icon lb-icon-{name}"),
            (!has).then(|| glyph.to_string()),
        )
    };
    let hide = move |_: MouseEvent| {
        let mut tip = tip;
        tip.set(None);
    };
    let n = t.seats.len();
    let house = ctx
        .lobby
        .read()
        .as_ref()
        .map(|l| l.house.clone())
        .unwrap_or_default();
    // The agents and bots a host may seat, but those seated (at another seat, for an
    // agent's own picker).
    let seated: Vec<String> = (t.seats.iter())
        .filter(|s| s.kind == SeatKind::Agent)
        .filter_map(|s| s.user.as_ref().map(|u| u.name.clone()))
        .collect();
    let models = (ctx.lobby.read().as_ref())
        .map(|l| l.agents_to_seat())
        .unwrap_or_default();
    let models_but = move |keep: Option<&str>| -> Vec<HouseModel> {
        let taken: Vec<String> = (seated.iter())
            .filter(|s| Some(s.as_str()) != keep)
            .cloned()
            .collect();
        without(&models, &taken)
    };
    let agents = models_but(None);
    let left_today = (house.left.filter(|_| !house.models.is_empty()))
        .map(|left| format!(" (house agents: {})", House::left_today(left)))
        .unwrap_or_default();
    let spectators = t.spectators.clone();
    rsx! {
        Fieldset { title: "Players ({filled}/{n})", class: "lb-players",
            div { class: "lb-players-content",
                for (i, seat) in t.seats.iter().cloned().enumerate() {
                    {
                        let line_class = if seat.kind == SeatKind::Open { "lb-person empty" } else { "lb-person" };
                        let (crown, crown_g) = icon("crown", "images/elements/crown.png", "♛");
                        let (person, person_g) = icon("person", "images/materials/copper_person.png", "☺");
                        let (bot, bot_g) = icon("bot", "images/elements/bot.png", "⚙");
                        let (add_bot, add_bot_g) = icon("add-bot", "images/elements/add-bot.png", "+⚙");
                        let (play, play_g) = icon("play", "images/elements/play.png", "▶");
                        let (exit, exit_g) = icon("exit", "images/elements/exit.png", "✕");
                        let (minus, minus_g) = icon("minus", "images/elements/minus.png", "−");
                        let ready = if seat.ready { "lb-icon lb-icon-ready active" } else { "lb-icon lb-icon-ready" };
                        let kind = seat.kind;
                        let up = host && i > 0 && !randomize;
                        let down = host && i + 1 < n && !randomize;
                        let name = seat.name.clone().unwrap_or_default();
                        let user = seat.user.clone();
                        let user_name = user.as_ref().map(|u| u.name.clone()).unwrap_or_default();
                        let is_host = kind == SeatKind::Player && user_name == t.host;
                        let is_me = kind == SeatKind::Player && Some(&user_name) == me.as_ref();
                        let played_here = here.contains(&name);
                        let table_id = t.id.clone();
                        let mine_to_change = host
                            || (editable && kind == SeatKind::Agent && seat.by.is_some() && seat.by == me);
                        rsx! {
                            div {
                                key: "{i}",
                                class: line_class,
                                "data-seat": "{i}",
                                "data-kind": "{kind:?}",
                                "data-ready": "{seat.ready}",
                                "data-here": "{seat.here}",
                                div { class: "lb-person-name",
                                    match kind {
                                        SeatKind::Open if editable && !agents.is_empty() => rsx! {
                                            AgentPicker {
                                                models: agents.clone(),
                                                none: "Empty Slot",
                                                class: "lb-agent-select",
                                                action: "seat-agent",
                                                title: "Seat one of the server's agents or a connected bot: it plays when the game starts{left_today}",
                                                onpick: move |name: Option<dominion_protocol::lobby::AgentSelection>| {
                                                    if let Some(name) = name {
                                                        spawn(ctx.set_seat(toast, i as u8, SeatEdit::Agent(name)));
                                                    }
                                                },
                                            }
                                        },
                                        SeatKind::Open => rsx! { span { class: "lb-empty-label", "Empty Slot" } },
                                        SeatKind::Agent => {
                                            let models = models_but(Some(&user_name));
                                            let pickable = mine_to_change && house_choice(&models, &user_name).is_some();
                                            let by = seat.by.clone().filter(|b| Some(b) != me.as_ref());
                                            let shown_user = user.clone().map(|mut u| {
                                                u.name = dominion_protocol::lobby::house_display_name(&house.models, &u.name);
                                                u
                                            });
                                            rsx! {
                                                if pickable {
                                                    div { class: "lb-agent-picks",
                                                        AgentPicker {
                                                            models,
                                                            value: dominion_protocol::lobby::AgentSelection::new(user_name.clone(), seat.options),
                                                            class: "lb-agent-select",
                                                            action: "change-agent",
                                                            title: "{user_name}: it plays when the game starts",
                                                            onpick: move |name: Option<dominion_protocol::lobby::AgentSelection>| {
                                                                if let Some(name) = name {
                                                                    spawn(ctx.set_seat(toast, i as u8, SeatEdit::Agent(name)));
                                                                }
                                                            },
                                                        }
                                                    }
                                                } else if let Some(u) = shown_user {
                                                    UserName { user: u }
                                                }
                                                span { class: "lb-person-away",
                                                    {
                                                        let what = user.as_ref().and_then(|u| u.owner.as_ref()).map_or("agent".to_string(), |o| format!("{o}'s bot"));
                                                        match (seat.here, by) {
                                                            (true, Some(by)) => format!("{what}, seated by {by}"),
                                                            (true, None) => what,
                                                            (false, _) => format!("{what}, unavailable"),
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                        SeatKind::Token => rsx! { TokenName { index: i, name: name.clone(), editable: host } },
                                        SeatKind::Player => rsx! {
                                            if let Some(u) = user.clone() {
                                                UserName { user: u }
                                            }
                                            if !seat.here {
                                                span { class: "lb-person-away", "away" }
                                            }
                                        },
                                    }
                                }
                                if up || down {
                                    div { class: if chevrons { "lb-order lb-chevrons" } else { "lb-order" },
                                        if up { div { class: "lb-order-up", title: "Earlier", onclick: move |_| change_seats(ctx, toast, move |_, s| s.swap(i, i - 1)) } }
                                        if down { div { class: "lb-order-down", title: "Later", onclick: move |_| change_seats(ctx, toast, move |_, s| s.swap(i, i + 1)) } }
                                    }
                                }
                                match kind {
                                    SeatKind::Player => rsx! {
                                        if is_host {
                                            div { class: "{crown} c3", onmouseenter: move |e| show_tooltip(tip, "Host".into(), &e), onmouseleave: hide, if let Some(g) = crown_g { "{g}" } }
                                        } else {
                                            div { class: "{person} c3", onmouseenter: move |e| show_tooltip(tip, "Player".into(), &e), onmouseleave: hide, if let Some(g) = person_g { "{g}" } }
                                        }
                                        div { class: "{ready} c4", onmouseenter: move |e| show_tooltip(tip, if seat.ready { "Ready" } else { "Not Ready" }.into(), &e), onmouseleave: hide }
                                        if host && !is_me {
                                            div {
                                                class: "{exit} c7 clickable",
                                                "data-action": "kick",
                                                onmouseenter: move |e| show_tooltip(tip, "Kick".into(), &e),
                                                onmouseleave: hide,
                                                onclick: move |_| {
                                                    let mut tip = tip;
                                                    tip.set(None);
                                                    change_seats(ctx, toast, move |_, s| s[i] = SeatEdit::Open);
                                                },
                                                if let Some(g) = exit_g { "{g}" }
                                            }
                                        }
                                    },
                                    SeatKind::Agent => rsx! {
                                        div {
                                            class: "{bot} c3",
                                            onmouseenter: {
                                                let about = house.agents.iter().find(|a| Some(&a.user) == user.as_ref()).map(|a| match a.excluded.is_empty() {
                                                    true => a.about.clone(),
                                                    false => format!("{}; doesn't play {}", a.about, a.excluded.join(", ")),
                                                });
                                                let owner = user.as_ref().and_then(|u| u.owner.clone());
                                                move |e| show_tooltip(tip, match (&owner, &about) {
                                                    (Some(owner), _) if seat.here => format!("{owner}'s bot, which plays from its owner's own machine"),
                                                    (Some(owner), _) => format!("{owner}'s bot, which isn't connected now"),
                                                    (None, Some(about)) => format!("One of the server's agents ({about}): the server starts it when the game does"),
                                                    (None, None) => "One of the server's agents, which the server can't start now".into(),
                                                }, &e)
                                            },
                                            onmouseleave: hide,
                                            if let Some(g) = bot_g { "{g}" }
                                        }
                                        div { class: "{ready} c4", onmouseenter: move |e| show_tooltip(tip, "Ready".into(), &e), onmouseleave: hide }
                                        if mine_to_change {
                                            div {
                                                class: "{exit} c7 clickable",
                                                "data-action": "kick",
                                                onmouseenter: move |e| show_tooltip(tip, "Kick".into(), &e),
                                                onmouseleave: hide,
                                                onclick: move |_| {
                                                    let mut tip = tip;
                                                    tip.set(None);
                                                    spawn(ctx.set_seat(toast, i as u8, SeatEdit::Open));
                                                },
                                                if let Some(g) = exit_g { "{g}" }
                                            }
                                        }
                                    },
                                    SeatKind::Token => rsx! {
                                        if played_here {
                                            div {
                                                class: if host { "{play} c3 clickable" } else { "{play} c3" },
                                                "data-action": "hand-out",
                                                onmouseenter: move |e| show_tooltip(tip, "Played at this screen. Click to hand its token out instead.".into(), &e),
                                                onmouseleave: hide,
                                                onclick: {
                                                    let (table_id, name) = (table_id.clone(), name.clone());
                                                    move |_| if host { play_here(&table_id, &name, !played_here); redraw += 1; }
                                                },
                                                if let Some(g) = play_g { "{g}" }
                                            }
                                        } else {
                                            div {
                                                class: if host { "{bot} c3 clickable" } else { "{bot} c3" },
                                                "data-action": "play-here",
                                                onmouseenter: move |e| show_tooltip(tip, if host { "Its token is handed out when the game starts: to an agent, or another browser. Click to play it at this screen instead." } else { "Played with a token the host hands out" }.into(), &e),
                                                onmouseleave: hide,
                                                onclick: {
                                                    let (table_id, name) = (table_id.clone(), name.clone());
                                                    move |_| if host { play_here(&table_id, &name, !played_here); redraw += 1; }
                                                },
                                                if let Some(g) = bot_g { "{g}" }
                                            }
                                        }
                                        div { class: "{ready} c4", onmouseenter: move |e| show_tooltip(tip, "Ready".into(), &e), onmouseleave: hide }
                                        if host {
                                            div {
                                                class: "{exit} c7 clickable",
                                                "data-action": "kick",
                                                onmouseenter: move |e| show_tooltip(tip, "Kick".into(), &e),
                                                onmouseleave: hide,
                                                onclick: move |_| {
                                                    let mut tip = tip;
                                                    tip.set(None);
                                                    change_seats(ctx, toast, move |_, s| s[i] = SeatEdit::Open);
                                                },
                                                if let Some(g) = exit_g { "{g}" }
                                            }
                                        }
                                    },
                                    SeatKind::Open => rsx! {
                                        if host {
                                            div {
                                                class: "{add_bot} c3 clickable",
                                                "data-action": "add-agent",
                                                onmouseenter: move |e| show_tooltip(tip, "Add Agent: a seat played with a token you hand out".into(), &e),
                                                onmouseleave: hide,
                                                onclick: move |_| {
                                                    let mut tip = tip;
                                                    tip.set(None);
                                                    change_seats(ctx, toast, move |t, s| {
                                                        let name = free_seat_name(&t.seats, "Agent");
                                                        play_here(&t.id, &name, false);
                                                        s[i] = SeatEdit::Token(name);
                                                    });
                                                },
                                                if let Some(g) = add_bot_g { "{g}" }
                                            }
                                            div {
                                                class: "{play} c4 clickable",
                                                "data-action": "hot-seat",
                                                onmouseenter: move |e| show_tooltip(tip, "Play this seat at this screen too".into(), &e),
                                                onmouseleave: hide,
                                                onclick: move |_| {
                                                    let mut tip = tip;
                                                    tip.set(None);
                                                    change_seats(ctx, toast, move |t, s| {
                                                        let name = free_seat_name(&t.seats, "Player");
                                                        play_here(&t.id, &name, true);
                                                        s[i] = SeatEdit::Token(name);
                                                    });
                                                },
                                                if let Some(g) = play_g { "{g}" }
                                            }
                                            if n > 2 {
                                                div {
                                                    class: "{minus} c5 clickable",
                                                    "data-action": "remove-slot",
                                                    onmouseenter: move |e| show_tooltip(tip, "Remove Slot".into(), &e),
                                                    onmouseleave: hide,
                                                    onclick: move |_| {
                                                        let mut tip = tip;
                                                        tip.set(None);
                                                        change_seats(ctx, toast, move |_, s| { s.remove(i); });
                                                    },
                                                    if let Some(g) = minus_g { "{g}" }
                                                }
                                            }
                                        }
                                    },
                                }
                            }
                        }
                    }
                }
                if host && n < MAX_PLAYERS {
                    div { class: "lb-person fake",
                        div {
                            class: "lb-icon lb-icon-add c5 clickable",
                            "data-action": "add-slot",
                            onmouseenter: move |e| show_tooltip(tip, "Add Slot".into(), &e),
                            onmouseleave: hide,
                            onclick: move |_| change_seats(ctx, toast, |_, s| s.push(SeatEdit::Open)),
                            if !has_add { "+" }
                        }
                    }
                }
            }
            if !spectators.is_empty() {
                div { class: "lb-spectators", "data-spectators": "{spectators.len()}",
                    div { class: "lb-list-head", "Spectators" }
                    for (k, u) in spectators.iter().cloned().enumerate() {
                        div { key: "{k}", class: "lb-person lb-spectator",
                            div { class: "lb-person-name",
                                UserName { user: u.clone() }
                                if u.name == t.host {
                                    span { class: "lb-person-away", "host" }
                                }
                            }
                        }
                    }
                }
            }
            label { class: "lb-row lb-randomize",
                span { class: "lb-row-label", "Randomize Player Order" }
                Switch { on: randomize, fixed: !host, onclick: move |_| ctx.edit(|r| r.randomize_order = !r.randomize_order) }
            }
        }
    }
}

/// The seats of the running game whose tokens the host hands out: their link, token and
/// the line to give an agent, and whether they have joined.
#[component]
fn SeatLinks(game: GameSummary) -> Element {
    let ctx = use_lobby();
    let links = ctx
        .lobby
        .read()
        .as_ref()
        .map(handed_out)
        .unwrap_or_default();
    if links.is_empty() {
        return rsx! {};
    }
    let waiting = game
        .deciding
        .filter(|&d| links.iter().any(|l| l.seat == d))
        .filter(|&d| !game.joined.get(usize::from(d)).copied().unwrap_or(true))
        .map(|d| game.seat_display_name(usize::from(d)));
    rsx! {
        Fieldset { title: "Seat Links", class: "lb-links",
            div { class: "lb-links-content",
                if let Some(name) = waiting {
                    p { class: "lb-waiting", role: "status", "The game is waiting for {name}, who hasn't joined. Give its agent the line below." }
                } else {
                    p { class: "lb-links-note", "Each seat's token is the only way to play it." }
                }
                for s in links {
                    SeatLink {
                        key: "{s.seat}",
                        game: game.game_id.clone(),
                        joined: game.joined.get(usize::from(s.seat)).copied(),
                        seat: s,
                    }
                }
            }
        }
    }
}

/// The running game's kingdom, which can't change until it ends.
#[component]
fn LockedKingdom(game: GameSummary, study: Signal<Option<String>>) -> Element {
    let cards = use_cards();
    let mut kingdom: Vec<String> = game.kingdom.clone();
    kingdom.sort_by(|a, b| match (cards.get(a), cards.get(b)) {
        (Some(x), Some(y)) => super::rules::card_order(&cards, x, y),
        _ => a.cmp(b),
    });
    let code = game
        .kingdom
        .iter()
        .chain(&game.landscapes)
        .map(|n| n.to_lowercase())
        .collect::<Vec<_>>()
        .join(", ");
    rsx! {
        Fieldset { title: "Kingdom Options", class: "lb-kingdom-options",
            div { class: "lb-kingdom-display",
                div { class: "lb-kingdom-cards",
                    for name in kingdom {
                        div {
                            key: "{name}",
                            class: "lb-kcard",
                            "data-dealt": "{name}",
                            oncontextmenu: {
                                let name = name.clone();
                                move |e: MouseEvent| {
                                    e.prevent_default();
                                    study.set(Some(name.clone()));
                                }
                            },
                            CardView { name: name.clone(), size: CardSize::Mini }
                        }
                    }
                }
                div {
                    class: "lb-landscapes",
                    style: "width: calc({game.landscapes.len().div_ceil(2).max(1) * 15} * var(--lu));",
                    for name in game.landscapes.iter().cloned() {
                        div {
                            key: "{name}",
                            class: "lb-lcard",
                            "data-dealt": "{name}",
                            oncontextmenu: {
                                let name = name.clone();
                                move |e: MouseEvent| {
                                    e.prevent_default();
                                    study.set(Some(name.clone()));
                                }
                            },
                            CardView { name: name.clone(), size: CardSize::Mini }
                        }
                    }
                }
            }
            div { class: "lb-kingdom-code", "data-kingdom-code": "{code}", "{code}" }
            p { class: "lb-locked-note", role: "status",
                "Game {game.game_id} is being played with this kingdom. The table's rules can be changed once it ends."
            }
        }
    }
}

/// The running game's players in turn order: their accounts, who plays at this screen,
/// who plays by a token handed out and whether they have joined.
#[component]
fn LockedPlayers(game: GameSummary) -> Element {
    let ctx = use_lobby();
    let assets = use_assets();
    let tip = use_tooltip();
    let host = ctx.table().map(|t| t.host).unwrap_or_default();
    let held = session::seats(&game.game_id);
    let n = game.names.len();
    let hide = move |_: MouseEvent| {
        let mut tip = tip;
        tip.set(None);
    };
    rsx! {
        Fieldset { title: "Players ({n}/{n})", class: "lb-players",
            div { class: "lb-players-content",
                for i in 0..n {
                    {
                        let here = held.iter().any(|h| usize::from(h.seat) == i);
                        let mut user = game.users.get(i).cloned().flatten();
                        let display = game.seat_display_name(i);
                        if let (Some(u), Some(Some(a))) = (&mut user, game.agents.get(i)) {
                            u.name = a.display_name(&u.name);
                        }
                        let joined = here || user.is_some() || game.joined.get(i).copied().unwrap_or(false);
                        let (icon, path, glyph, what) = match &user {
                            Some(u) if u.name == host => ("lb-icon lb-icon-crown c3", "elements/crown", "♛", "Host"),
                            Some(_) => ("lb-icon lb-icon-person c3", "materials/copper_person", "☺", "Player"),
                            None if here => ("lb-icon lb-icon-play c3", "elements/play", "▶", "Played at this screen"),
                            None => ("lb-icon lb-icon-bot c3", "elements/bot", "⚙", "Played with the seat's token"),
                        };
                        let glyph = (!assets.has(&format!("images/{path}.png"))).then_some(glyph);
                        let light = if joined { "lb-icon lb-icon-ready active c4" } else { "lb-icon lb-icon-ready c4" };
                        let state = if here { "Here" } else if joined { "Joined" } else { "Hasn't joined yet" };
                        let deciding = game.deciding == Some(i as u8);
                        rsx! {
                            div { key: "{i}", class: "lb-person", "data-seat": "{i}", "data-joined": "{joined}",
                                div { class: "lb-person-name",
                                    if let Some(u) = user.clone() {
                                        UserName { user: u }
                                    } else {
                                        span { class: "lb-person-fixed", "{display}" }
                                    }
                                    if deciding { span { class: "lb-person-turn", "to play" } }
                                }
                                div { class: icon, onmouseenter: move |e| show_tooltip(tip, what.into(), &e), onmouseleave: hide,
                                    if let Some(g) = glyph { "{g}" }
                                }
                                div { class: light, onmouseenter: move |e| show_tooltip(tip, state.into(), &e), onmouseleave: hide }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Ready, and Not Ready once you are: the game starts when everyone at the table is. A
/// host watching starts it instead; anyone else watching has nothing to say.
#[component]
pub fn ReadyButton() -> Element {
    let ctx = use_lobby();
    let toast = use_toast();
    let mut busy = use_signal(|| false);
    let me = ctx
        .lobby
        .read()
        .as_ref()
        .and_then(|l| l.you.as_ref().map(|y| y.user.name.clone()));
    let Some(t) = ctx.table() else {
        return rsx! {};
    };
    // Between its games a match goes on by itself.
    if super::match_running(&t).is_some_and(|m| m.stage != MatchStage::Paused) {
        return rsx! {};
    }
    let mine = |s: &&TableSeat| {
        s.kind == SeatKind::Player && s.user.as_ref().map(|u| &u.name) == me.as_ref()
    };
    let seat = t.seats.iter().find(mine);
    let watching_host = seat.is_none() && me.as_ref() == Some(&t.host);
    if seat.is_none() && !watching_host {
        return rsx! {};
    }
    let ready = match seat {
        Some(s) => s.ready,
        None => t.host_ready,
    };
    let label = match (watching_host, ready) {
        (false, true) => "Not Ready",
        (false, false) => "Ready",
        (true, true) => "Don't Start",
        (true, false) => "Start",
    };
    rsx! {
        button {
            class: if ready { "lb-button lb-stone activated" } else { "lb-button lb-gold" },
            "data-action": "ready",
            "data-ready": "{ready}",
            disabled: busy(),
            onclick: move |_| {
                if busy() {
                    return;
                }
                busy.set(true);
                spawn(async move {
                    ctx.set_ready(toast, !ready).await;
                    busy.set(false);
                });
            },
            "{label}"
        }
    }
}

/// What the table is waiting for, then Ready (Play while the table's game is running)
/// and Leave Table.
#[component]
fn TableButtons(table: TableInfo) -> Element {
    let ctx = use_lobby();
    let nav = navigator();
    let me = ctx
        .lobby
        .read()
        .as_ref()
        .and_then(|l| l.you.as_ref().map(|y| y.user.name.clone()));
    let toast = use_toast();
    let note = waiting_for(&table, me.as_deref().unwrap_or_default());
    let watching = ctx.spectating();
    let open = table.seats.iter().any(|s| s.kind == SeatKind::Open);
    let in_match = super::match_running(&table).cloned();
    let can_watch = table.game.is_none() && in_match.is_none() && !watching && table.spec.watchable;
    rsx! {
        div { class: "lb-table-buttons",
            if let Some(played) = in_match {
                crate::matches::Between { played, lobby: true }
            } else {
                p { class: "lb-table-note", role: "status", {note.unwrap_or_default()} }
            }
            if let Some(game) = table.game.clone() {
                button {
                    class: "lb-button lb-gold",
                    "data-action": if watching { "watch" } else { "play" },
                    onclick: move |_| { nav.push(Route::Game { id: game.clone() }); },
                    if watching { "Watch" } else { "Play" }
                }
            } else {
                ReadyButton {}
            }
            if table.game.is_none() && watching && open {
                button {
                    class: "lb-button lb-copper",
                    "data-action": "sit",
                    title: "Take an empty seat",
                    onclick: move |_| { spawn(ctx.spectate(toast, false)); },
                    "Sit Down"
                }
            }
            if can_watch {
                button {
                    class: "lb-button lb-copper",
                    "data-action": "spectate",
                    title: "Give up your seat and watch the game instead",
                    onclick: move |_| { spawn(ctx.spectate(toast, true)); },
                    "Spectate"
                }
            }
            if !ctx.plays_match() {
                button {
                    class: "lb-button lb-copper",
                    "data-action": "leave-table",
                    onclick: move |_| {
                        // These buttons go with the table.
                        dioxus::core::spawn_forever(async move {
                            ctx.leave_table().await;
                            nav.push(Route::Lobby {});
                        });
                    },
                    "Leave Table"
                }
            }
        }
    }
}
