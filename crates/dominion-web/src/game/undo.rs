//! Undo controls and notices: the Game tab's Undo row, log-line undo guards, and the
//! notice for an undo waiting to be allowed (withdraw yours, allow or refuse another's,
//! or someone else's). A refusal is said in the chat.

use super::{plain, use_game};
use dioxus::prelude::*;
use dominion_protocol::AgentView;
use dominion_protocol::api::UndoState;
use dominion_protocol::lobby::{GameMeta, UndoRule};

fn answers(n: u32) -> String {
    if n == 1 {
        "1 answer".to_string()
    } else {
        format!("{n} answers")
    }
}

fn player_name(view: &AgentView, meta: &GameMeta, seat: u8) -> String {
    meta.seat_display_name(seat, &plain::player_name(view, seat))
}

fn names(view: &AgentView, meta: &GameMeta, seats: &[u8]) -> String {
    seats
        .iter()
        .map(|&s| player_name(view, meta, s))
        .collect::<Vec<_>>()
        .join(" and ")
}

fn rule_key(rule: UndoRule) -> &'static str {
    match rule {
        UndoRule::Off => "off",
        UndoRule::Ask => "ask",
        UndoRule::Free => "free",
    }
}

/// What the Game tab's Undo row shows for the seat currently displayed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UndoRowState {
    /// Undo is disabled by the game's rules.
    Off,
    /// The seat may take back its last answer (when `can_undo` is true), or no answer of
    /// its own can be taken back right now.
    Action { rule: UndoRule, can_undo: bool },
    /// This seat asked to undo and waits for others to allow it.
    Asked { what: String, waiting: String },
    /// Another seat asked to undo and waits for this seat to allow or refuse it.
    Asking { asker: String, what: String },
    /// Another seat asked to undo and waits for other seats.
    Other {
        asker: String,
        what: String,
        waiting: String,
    },
}

/// Computes what the Game tab's Undo row should show, or `None` when the viewer plays no
/// seat (or the game is over and can no longer be undone).
pub fn undo_row_state(
    has_seat: bool,
    plays_undoable: bool,
    may_undo: bool,
    view: &AgentView,
    meta: &GameMeta,
    undo: &UndoState,
) -> Option<UndoRowState> {
    let active = has_seat || plays_undoable || may_undo;
    if !active {
        return None;
    }
    let seat = view.seat;
    if let Some(r) = &undo.request {
        let what = answers(r.answers);
        let waiting = names(view, meta, &r.waiting);
        let asker = player_name(view, meta, r.by);
        return Some(if Some(r.by) == seat {
            UndoRowState::Asked { what, waiting }
        } else if seat.is_some_and(|s| r.waiting.contains(&s)) {
            UndoRowState::Asking { asker, what }
        } else {
            UndoRowState::Other {
                asker,
                what,
                waiting,
            }
        });
    }
    if plays_undoable || may_undo {
        return Some(UndoRowState::Action {
            rule: undo.rule,
            can_undo: may_undo,
        });
    }
    if has_seat && view.game.running && undo.rule == UndoRule::Off {
        return Some(UndoRowState::Off);
    }
    None
}

/// Whether the viewer may ask to rewind to an earlier log entry.
pub fn can_undo_to_log(has_seat: bool, view: &AgentView, can_undo: bool, undo: &UndoState) -> bool {
    has_seat
        && undo.rule != UndoRule::Off
        && (view.game.running || can_undo)
        && undo
            .request
            .as_ref()
            .is_none_or(|r| Some(r.by) == view.seat)
}

#[component]
pub fn UndoNotice(#[props(default)] style: String) -> Element {
    let ctx = use_game();
    let st = ctx.state.read();
    let Some(view) = st.view.as_ref() else {
        return rsx! {};
    };
    let undo = st.undo.clone();
    let busy = st.answering;
    let seat = view.seat.filter(|_| !view.spectating);
    if let Some(r) = undo.request {
        let what = answers(r.answers);
        let waiting = names(view, &st.meta, &r.waiting);
        let asker = player_name(view, &st.meta, r.by);
        drop(st);
        return if Some(r.by) == seat {
            rsx! {
                div { class: "waiting-notice undo-notice", role: "status", style, "data-undo": "asked",
                    p { class: "waiting-title", "You asked to take back {what}." }
                    p { "Waiting for {waiting} to allow it." }
                    button {
                        "data-action": "cancel-undo",
                        disabled: busy,
                        onclick: move |_| ctx.cancel_undo.call(()),
                        "Withdraw"
                    }
                }
            }
        } else if seat.is_some_and(|s| r.waiting.contains(&s)) {
            rsx! {
                div { class: "waiting-notice undo-notice", role: "alert", style, "data-undo": "asking",
                    p { class: "waiting-title", "{asker} asks to take back {what}." }
                    button {
                        "data-action": "allow-undo",
                        disabled: busy,
                        onclick: move |_| ctx.answer_undo.call(true),
                        "Allow"
                    }
                    " "
                    button {
                        "data-action": "refuse-undo",
                        disabled: busy,
                        onclick: move |_| ctx.answer_undo.call(false),
                        "Refuse"
                    }
                }
            }
        } else {
            rsx! {
                div { class: "waiting-notice undo-notice", role: "status", style, "data-undo": "other",
                    p { class: "waiting-title", "{asker} asked to take back {what}; waiting for {waiting}." }
                }
            }
        };
    }
    rsx! {}
}

/// The Game tab's row for taking back the seat's last answer, seeing when undo is off,
/// and withdrawing or answering a pending undo request.
#[component]
pub fn UndoRow(onundo: EventHandler<()>) -> Element {
    let ctx = use_game();
    let has_seat = ctx.seat.read().is_some();
    let st = ctx.state.read();
    let Some(view) = st.view.as_ref() else {
        return rsx! {};
    };
    let rule = st.undo.rule;
    let busy = st.answering;
    let (undoable, may_undo) = (st.plays_undoable(), st.may_undo());
    let Some(row) = undo_row_state(has_seat, undoable, may_undo, view, &st.meta, &st.undo) else {
        return rsx! {};
    };
    drop(st);
    rsx! {
        div { class: "game-opt game-opt-undo", "data-undo-row": "1", "data-undo-rule": rule_key(rule),
            span { class: "game-opt-name", "Undo" }
            div { class: "game-opt-body",
                match row {
                    UndoRowState::Off => rsx! {
                        span {
                            class: "muted",
                            title: "Answers can't be taken back in this game",
                            "{UndoRule::Off.label()}"
                        }
                    },
                    UndoRowState::Action { rule, can_undo } => {
                        let title = if can_undo {
                            undo_title(rule)
                        } else {
                            "No answer of yours to take back now"
                        };
                        rsx! {
                            button {
                                "data-action": "undo",
                                title,
                                disabled: busy || !can_undo,
                                onclick: move |e| {
                                    e.stop_propagation();
                                    onundo.call(());
                                },
                                "Take back last answer"
                            }
                        }
                    }
                    UndoRowState::Asked { what, waiting } => rsx! {
                        button {
                            "data-action": "cancel-undo",
                            disabled: busy,
                            onclick: move |e| {
                                e.stop_propagation();
                                ctx.cancel_undo.call(());
                            },
                            "Withdraw"
                        }
                        span {
                            class: "muted",
                            title: "You asked to take back {what}. Waiting for {waiting} to allow it.",
                            "Waiting for {waiting}"
                        }
                    },
                    UndoRowState::Asking { asker, what } => rsx! {
                        button {
                            "data-action": "allow-undo",
                            disabled: busy,
                            onclick: move |e| {
                                e.stop_propagation();
                                ctx.answer_undo.call(true);
                            },
                            "Allow"
                        }
                        button {
                            "data-action": "refuse-undo",
                            disabled: busy,
                            onclick: move |e| {
                                e.stop_propagation();
                                ctx.answer_undo.call(false);
                            },
                            "Refuse"
                        }
                        span {
                            class: "muted",
                            title: "{asker} asks to take back {what}.",
                            "{asker} asked"
                        }
                    },
                    UndoRowState::Other { asker, what, waiting } => rsx! {
                        span {
                            class: "muted",
                            title: "{asker} asked to take back {what}; waiting for {waiting}.",
                            "Waiting for {waiting}"
                        }
                    },
                }
            }
        }
    }
}

/// The Undo button's tooltip under `rule`.
pub fn undo_title(rule: UndoRule) -> &'static str {
    match rule {
        UndoRule::Ask => "Ask the other players to let you take back your last answer (Ctrl+Z)",
        _ => "Take back your last answer (Ctrl+Z)",
    }
}

/// Tooltip for undoing to a specific log line under `rule`.
pub fn undo_to_title(rule: UndoRule) -> &'static str {
    match rule {
        UndoRule::Ask => "Ask to undo to before this move",
        _ => "Undo to before this move",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dominion_protocol::api::UndoRequest;
    use dominion_protocol::{
        DeckView, GameInfo, Owned, PlayerView, SCHEMA, Tokens, TurnView, ZoneView,
    };

    fn player(index: u8, name: &str) -> PlayerView {
        PlayerView {
            index,
            name: name.into(),
            vp: Some(3),
            hand: ZoneView::default(),
            in_play: ZoneView::default(),
            deck: DeckView::default(),
            discard: ZoneView::default(),
            other_zones: Default::default(),
            owned: Owned::default(),
            uncertain: vec![],
            unlocated: Default::default(),
            tokens: Tokens::default(),
            adventure_tokens: Default::default(),
            projects: vec![],
            states: vec![],
            boons: vec![],
            artifacts: vec![],
            turns_taken: Some(0),
            counters: Default::default(),
        }
    }

    fn view(running: bool, seat: Option<u8>) -> AgentView {
        AgentView {
            schema: SCHEMA.into(),
            game: GameInfo {
                id: Some("g1".into()),
                running,
                result: None,
                kingdom: vec![],
                landscapes: vec![],
            },
            seat,
            spectating: seat.is_none(),
            turn: TurnView::default(),
            you: seat.map(|s| player(s, "Ada")),
            opponents: vec![player(1, "Bo"), player(2, "Cy")],
            supply: vec![],
            non_supply: vec![],
            landscapes: vec![],
            trash: ZoneView::default(),
            uncertain: vec![],
            boons: None,
            hexes: None,
            artifacts: vec![],
            lasting: vec![],
            extra_turns: vec![],
            notes: vec![],
            counters: Default::default(),
            decision: None,
            since_last_decision: vec![],
        }
    }

    #[test]
    fn row_handles_spectator_off_action_and_held_official_seat() {
        let ask = UndoState {
            rule: UndoRule::Ask,
            request: None,
            refused_by: None,
        };
        let off = UndoState {
            rule: UndoRule::Off,
            request: None,
            refused_by: None,
        };

        assert_eq!(
            undo_row_state(
                false,
                false,
                false,
                &view(true, None),
                &GameMeta::default(),
                &ask
            ),
            None
        );
        assert_eq!(
            undo_row_state(
                true,
                false,
                false,
                &view(true, Some(0)),
                &GameMeta::default(),
                &off
            ),
            Some(UndoRowState::Off)
        );
        assert_eq!(
            undo_row_state(
                true,
                false,
                false,
                &view(false, Some(0)),
                &GameMeta::default(),
                &off
            ),
            None
        );
        assert_eq!(
            undo_row_state(
                false,
                true,
                false,
                &view(true, Some(0)),
                &GameMeta::default(),
                &ask
            ),
            Some(UndoRowState::Action {
                rule: UndoRule::Ask,
                can_undo: false,
            })
        );
        assert_eq!(
            undo_row_state(
                true,
                false,
                true,
                &view(false, Some(0)),
                &GameMeta::default(),
                &ask
            ),
            Some(UndoRowState::Action {
                rule: UndoRule::Ask,
                can_undo: true,
            })
        );
    }

    #[test]
    fn row_shows_pending_undo_requests_for_asker_approver_and_others() {
        let v = view(true, Some(0));
        let asked = UndoState {
            rule: UndoRule::Ask,
            request: Some(UndoRequest {
                by: 0,
                answers: 1,
                waiting: vec![1, 2],
            }),
            refused_by: None,
        };
        assert_eq!(
            undo_row_state(true, true, true, &v, &GameMeta::default(), &asked),
            Some(UndoRowState::Asked {
                what: "1 answer".into(),
                waiting: "Bo and Cy".into(),
            })
        );

        let asking = UndoState {
            rule: UndoRule::Ask,
            request: Some(UndoRequest {
                by: 1,
                answers: 2,
                waiting: vec![0, 2],
            }),
            refused_by: None,
        };
        assert_eq!(
            undo_row_state(true, true, false, &v, &GameMeta::default(), &asking),
            Some(UndoRowState::Asking {
                asker: "Bo".into(),
                what: "2 answers".into(),
            })
        );

        let other = UndoState {
            rule: UndoRule::Ask,
            request: Some(UndoRequest {
                by: 1,
                answers: 1,
                waiting: vec![2],
            }),
            refused_by: None,
        };
        assert_eq!(
            undo_row_state(true, true, false, &v, &GameMeta::default(), &other),
            Some(UndoRowState::Other {
                asker: "Bo".into(),
                what: "1 answer".into(),
                waiting: "Cy".into(),
            })
        );
    }

    #[test]
    fn undo_to_log_requires_a_seat_allowed_rule_and_no_other_request() {
        let running = view(true, Some(0));
        let ended = view(false, Some(0));
        let ask = UndoState {
            rule: UndoRule::Ask,
            request: None,
            refused_by: None,
        };
        let off = UndoState {
            rule: UndoRule::Off,
            request: None,
            refused_by: None,
        };
        let own_req = UndoState {
            rule: UndoRule::Ask,
            request: Some(UndoRequest {
                by: 0,
                answers: 1,
                waiting: vec![1],
            }),
            refused_by: None,
        };
        let other_req = UndoState {
            rule: UndoRule::Ask,
            request: Some(UndoRequest {
                by: 1,
                answers: 1,
                waiting: vec![0],
            }),
            refused_by: None,
        };

        assert!(!can_undo_to_log(false, &running, false, &ask));
        assert!(!can_undo_to_log(true, &running, false, &off));
        assert!(can_undo_to_log(true, &running, false, &ask));
        assert!(!can_undo_to_log(true, &ended, false, &ask));
        assert!(can_undo_to_log(true, &ended, true, &ask));
        assert!(can_undo_to_log(true, &running, true, &own_req));
        assert!(!can_undo_to_log(true, &running, false, &other_req));
    }
}
