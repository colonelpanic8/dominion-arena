use super::rules::expansion_icon;
use super::{Board, flash, use_card_pools, use_lobby, use_toast};
use crate::{api, assets::use_assets};
use dioxus::prelude::*;
use dominion_protocol::lobby::{Pool, PoolDefinition, PoolEdit};

#[component]
pub(super) fn PoolEditor(pool: Pool, onclose: EventHandler<()>) -> Element {
    let ctx = use_lobby();
    let assets = use_assets();
    let nav = use_navigator();
    let toast = use_toast();
    let catalog = use_card_pools();
    let original = use_signal(|| catalog.clone());
    let mut draft = use_signal(|| original.read().get(pool).cloned());
    let mut saving = use_signal(|| false);
    let mut error = use_signal(String::new);
    let Some(current) = draft() else {
        return rsx! { p { class: "lb-error", "Choose a leaderboard to edit." } };
    };
    let id = current.id;
    let wide = id == Pool::Wide;
    let old = original.read().get(id).cloned();
    let new = old.is_none();
    let dirty = old.as_ref() != Some(&current);
    let stale = *original.read() != catalog;
    let sets = (ctx.sets)();
    let save = move |_| {
        if saving() {
            return;
        }
        let Some(pool) = draft() else { return };
        let change = PoolEdit {
            previous: original(),
            pool,
        };
        saving.set(true);
        error.set(String::new());
        spawn(async move {
            match api::edit_pool(&change).await {
                Ok(saved) => {
                    ctx.refresh().await;
                    flash(toast, format!("Saved {}.", saved.name(id)));
                    onclose.call(());
                    if new {
                        nav.push(Board::Pool(id).route());
                    }
                }
                Err(e) => error.set(e.message),
            }
            saving.set(false);
        });
    };
    rsx! {
        section { class: "lb-pool-editor", "aria-label": "Manage pools",
            div { class: "lb-pool-controls",
                strong { if new { "New leaderboard" } else { "Edit leaderboard" } }
                if !new {
                    button { class: "lb-button lb-stone", disabled: saving() || dirty,
                        onclick: move |_| {
                            draft.set(Some(PoolDefinition {
                                id: original.read().next_id(), name: String::new(),
                                sets: vec![], retired: false, may_miss: 0,
                            }));
                            error.set(String::new());
                        }, "New leaderboard"
                    }
                }
            }
            label { class: "lb-pool-controls", "Name"
                input { class: "lb-input", maxlength: 48, value: "{current.name}", disabled: saving(),
                    oninput: move |e| if let Some(p) = draft.write().as_mut() { p.name = e.value(); }
                }
                span { class: "lb-caption", "ID · {id}" }
            }
            if wide {
                p { class: "lb-note", "The main leaderboard includes all sets. Each expansion counts when at least 75% of its Kingdom piles remain. Promos and Arcana don’t count." }
                label { class: "lb-pool-controls", "Expansions players may leave out"
                    select { class: "lb-input", value: "{current.may_miss}", disabled: saving(),
                        onchange: move |e| if let Ok(n) = e.value().parse() && let Some(p) = draft.write().as_mut() { p.may_miss = n; },
                        for n in 0..sets.iter().filter(|s| !matches!(s.as_str(), "Promos" | "Arcana")).count() {
                            option { value: "{n}", selected: n == current.may_miss, "{n}" }
                        }
                    }
                }
            } else {
                p { class: "lb-note", "Choose expansions for the random deal. Players must allow every current Kingdom pile and landscape in each selected set." }
                div { class: "lb-pool-sets", role: "group", "aria-label": "Expansions",
                    for set in sets {
                        label { key: "{set}",
                            input { r#type: "checkbox", checked: current.sets.contains(&set), disabled: saving(),
                                onchange: {
                                    let set = set.clone();
                                    move |e| if let Some(p) = draft.write().as_mut() {
                                        p.sets.retain(|s| s != &set);
                                        if e.checked() { p.sets.push(set.clone()); }
                                    }
                                }
                            }
                            if let Some(src) = assets.file_url(&expansion_icon(&set)) {
                                img { src, alt: "" }
                            }
                            "{set}"
                        }
                    }
                }
                if !new {
                    label { class: "lb-pool-controls",
                        input { r#type: "checkbox", checked: current.retired, disabled: saving(),
                            onchange: move |e| if let Some(p) = draft.write().as_mut() { p.retired = e.checked(); }
                        }
                        "Retire this leaderboard from new games"
                    }
                }
            }
            p { class: "lb-note", "Existing ratings, history and links stay intact. Changing a deal ends searches for this pool and resets readiness at affected tables." }
            if stale {
                p { role: "alert", class: "lb-error", "The pools changed. Close and reopen the editor to load them." }
            } else if !error().is_empty() {
                p { role: "alert", class: "lb-error", "{error}" }
            }
            div { class: "lb-pool-controls",
                button { class: "lb-button lb-gold", onclick: save,
                    disabled: stale || saving() || !dirty || current.name.trim().is_empty() || (!wide && current.sets.is_empty()),
                    if saving() { "Saving…" } else if new { "Create leaderboard" }
                    else if old.as_ref().is_some_and(|p| p.retired != current.retired) {
                        if current.retired { "Retire leaderboard" } else { "Restore leaderboard" }
                    } else { "Save changes" }
                }
                button { class: "lb-button lb-stone", disabled: saving(), onclick: move |_| onclose.call(()), "Cancel" }
            }
        }
    }
}
