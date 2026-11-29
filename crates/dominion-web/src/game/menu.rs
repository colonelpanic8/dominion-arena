//! Leaving a game (resigning it, going back to the lobby) and the question asked before
//! resigning.

use super::use_game;
use crate::app::Route;
use dioxus::prelude::*;

/// Resign, for whoever may, and the way back to the lobby.
#[component]
pub fn Leave() -> Element {
    let ctx = use_game();
    let mut resigning = ctx.resigning;
    rsx! {
        if (ctx.may_resign)() {
            button {
                class: "copper",
                "data-action": "resign",
                onclick: move |e| {
                    e.stop_propagation();
                    resigning.set(true);
                },
                "Resign"
            }
        }
        Link { class: "button copper", to: Route::Lobby {}, "data-action": "lobby", "Lobby" }
    }
}

/// "Are you sure you want to resign?", over the game.
#[component]
pub fn ResignDialog() -> Element {
    let ctx = use_game();
    let mut resigning = ctx.resigning;
    let running = (ctx.state.read().view.as_ref()).is_some_and(|v| v.game.running);
    if !resigning() || !running {
        return rsx! {};
    }
    rsx! {
        div {
            class: "resign-ask",
            role: "dialog",
            "data-resign": "1",
            onclick: move |e| e.stop_propagation(),
            p { "Are you sure you want to resign?" }
            div { class: "resign-buttons",
                button {
                    class: "copper",
                    "data-action": "resign-yes",
                    onclick: move |_| {
                        resigning.set(false);
                        ctx.resign.call(());
                    },
                    "Resign"
                }
                button {
                    "data-action": "resign-no",
                    onclick: move |_| resigning.set(false),
                    "Cancel"
                }
            }
        }
    }
}
