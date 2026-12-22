//! Boons and Hexes being received, in a window over the table as dominion.games shows
//! the Reveal zone it turns them over into: each at full size, captioned with who
//! receives it. One still out when a view arrives stays shown while it is; one the new
//! log entries say was received and put back already shows for a moment.

use super::layout::{Geometry, Rect};
use super::pieces::TableCard;
use crate::app::{Cards, use_cards};
use crate::card::{CardSize, aspect_ratio};
use crate::cards::CardDb;
use crate::game::GameCtx;
use crate::game::board::Board;
use crate::platform;
use dioxus::prelude::*;
use dominion_protocol::LogEntry;
use std::cell::Cell;
use std::rc::Rc;

/// How long a Boon or Hex received between two views stays shown, in ms.
const FLASH_MS: u32 = 2500;

/// A Boon or Hex shown, and the seats receiving it (else the seat that turned it over).
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub card: String,
    pub seats: Vec<u8>,
}

fn is_fate(cards: &CardDb, card: &str) -> bool {
    cards
        .get(card)
        .is_some_and(|c| c.types.iter().any(|t| t == "Boon" || t == "Hex"))
}

/// Adds `seat` as a receiver of `card`, in the order received.
fn add(out: &mut Vec<Shown>, card: &str, seat: Option<u8>) {
    let i = match out.iter().position(|s| s.card == card) {
        Some(i) => i,
        None => {
            out.push(Shown {
                card: card.to_string(),
                seats: vec![],
            });
            out.len() - 1
        }
    };
    if let Some(seat) = seat.filter(|s| !out[i].seats.contains(s)) {
        out[i].seats.push(seat);
    }
}

/// The Boons and Hexes `entries` say were received, by whom.
pub fn received(entries: &[LogEntry], cards: &CardDb) -> Vec<Shown> {
    let mut out = vec![];
    for e in entries.iter().filter(|e| e.kind == "received") {
        if let Some(card) = e.card.as_deref().filter(|c| is_fate(cards, c)) {
            add(&mut out, card, e.player);
        }
    }
    out
}

/// What the window shows: the Boons and Hexes out with a player now, each captioned with
/// those the log says received it since the turn began (else that player), then those
/// received since the last view that are back already.
pub fn shown(b: &Board, log: &[LogEntry], flash: &[Shown], cards: &CardDb) -> Vec<Shown> {
    let turn = (log.iter().rposition(|e| e.kind == "turn-start")).unwrap_or(0);
    let lately = received(&log[turn..], cards);
    let mut out: Vec<Shown> = vec![];
    for p in b.players() {
        for card in &p.fates {
            match lately.iter().find(|s| &s.card == card) {
                Some(s) => out.push(s.clone()),
                None => add(&mut out, card, Some(p.seat)),
            }
        }
    }
    for s in flash {
        if !out.iter().any(|o| o.card == s.card) {
            out.push(s.clone());
        }
    }
    out
}

/// The Boons and Hexes received since the view before, put back already, while they are
/// to be shown: the log's new entries are read each time the view changes.
pub fn use_flash(game: GameCtx) -> Signal<Vec<Shown>> {
    let mut flash = use_signal(Vec::<Shown>::new);
    let mut generation = use_signal(|| 0u64);
    let cards = use_context::<Cards>().0;
    let seen = use_hook(|| Rc::new(Cell::new(None::<usize>)));
    use_effect(move || {
        let st = game.state.read();
        let last = st.log.last().map(|e| e.seq);
        let before = seen.replace(last);
        let got = match (before, last) {
            (Some(b), Some(l)) if l > b => {
                let start = st.log.partition_point(|e| e.seq <= b);
                received(&st.log[start..], &cards.peek())
            }
            _ => vec![],
        };
        drop(st);
        if got.is_empty() {
            if before.zip(last).is_some_and(|(b, l)| l < b) {
                flash.set(vec![]);
            }
            return;
        }
        flash.set(got);
        let mine = *generation.peek() + 1;
        generation.set(mine);
        spawn(async move {
            platform::sleep(FLASH_MS).await;
            if *generation.peek() == mine {
                flash.set(vec![]);
            }
        });
    });
    flash
}

/// The window. `low` puts it over the hand, where a pile is to be clicked.
#[component]
pub fn FateWindow(
    board: Rc<Board>,
    g: Rc<Geometry>,
    ui: Option<Rc<super::Ui>>,
    flash: Vec<Shown>,
    looking: bool,
) -> Element {
    let cards = use_cards();
    let mut hidden = use_signal(|| None::<Vec<String>>);
    let ctx = super::use_table();
    let game = crate::game::use_game();
    if flash.is_empty() && board.players().all(|p| p.fates.is_empty()) {
        return rsx! {};
    }
    let low = match super::prompt::decision_window(ui.as_deref(), &ctx.selection(), looking) {
        Some(low) => !low,
        None => ui.as_ref().is_some_and(|u| u.piles_clickable()),
    };
    let items = shown(&board, &game.state.read().log, &flash, &cards);
    let names: Vec<String> = items.iter().map(|s| s.card.clone()).collect();
    if items.is_empty() || hidden.read().as_ref() == Some(&names) {
        return rsx! {};
    }
    let wide: Vec<bool> = items
        .iter()
        .map(|s| cards.get(&s.card).is_some_and(crate::card::is_landscape))
        .collect();
    let units: f64 = wide.iter().map(|&w| if w { 3.0 } else { 1.0 }).sum();
    let win = g.window(units, low);
    let row = g.window_row(&win, items.len(), &wide, 0.0);
    let player = |seat: u8| {
        board
            .players()
            .find(|p| p.seat == seat)
            .map_or_else(|| format!("P{}", seat + 1), |p| p.name.clone())
    };
    rsx! {
        div {
            class: "dt-window dt-fates",
            style: "{win.style()}",
            "data-fates": "{names.join(\",\")}",
            onclick: move |e| e.stop_propagation(),
            button {
                class: "dt-x",
                title: "Hide (to see the table under it)",
                "data-action": "hide-fates",
                onclick: move |_| hidden.set(Some(names.clone())),
                "✕"
            }
            for (k, s) in items.iter().enumerate() {
                {
                    let w = if wide[k] { 2.0 * row.w } else { row.w };
                    let h = w * f64::from(aspect_ratio(cards.get(&s.card), CardSize::Full));
                    let at = Rect::new(row.xs[k] - win.x, row.y - win.y + (row.h - h) / 2.0, w, h);
                    let who: Vec<String> = s.seats.iter().map(|&seat| player(seat)).collect();
                    rsx! {
                        div { key: "{s.card}", "data-fate": "{s.card}",
                            TableCard { name: s.card.clone(), size: CardSize::Full, at, class: "dt-tslot" }
                            div {
                                class: "dt-fate-who",
                                style: "left:{at.x:.1}px;top:{at.y + h + 0.6 * g.vh:.1}px;width:{w:.1}px;",
                                "{who.join(\", \")}"
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dominion_protocol::api::CardInfo;

    fn entry(seq: usize, kind: &str, player: Option<u8>, card: Option<&str>) -> LogEntry {
        LogEntry {
            seq,
            kind: kind.into(),
            player,
            card: card.map(Into::into),
            text: String::new(),
        }
    }

    #[test]
    fn a_hex_received_by_several_players_is_one_card_with_each_of_them() {
        let card = |name: &str, kind: &str| CardInfo {
            name: name.into(),
            set: "Nocturne".into(),
            types: vec![kind.into()],
            kind: kind.to_lowercase(),
            cost: None,
            variable_cost: false,
            overpay: false,
            coins: 0,
            potions: 0,
            vp: 0,
            kingdom: false,
            basic: false,
            removed: false,
            unimplemented: false,
            pile: None,
            text: String::new(),
            online_text: None,
            online_production: None,
        };
        let cards = CardDb::new(vec![card("Envy", "Hex"), card("Envious", "State")]);
        let log = [
            entry(0, "turn-start", Some(0), None),
            entry(1, "played", Some(0), Some("Skulk")),
            entry(2, "received", Some(1), Some("Envy")),
            entry(3, "received", Some(1), Some("Envious")),
            entry(4, "received", Some(2), Some("Envy")),
        ];
        assert_eq!(
            received(&log, &cards),
            [Shown {
                card: "Envy".into(),
                seats: vec![1, 2],
            }]
        );
    }
}
