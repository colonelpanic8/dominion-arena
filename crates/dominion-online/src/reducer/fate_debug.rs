//! With `DOMINION_ONLINE_DEBUG=fate`, what the server sends about the Boons' and Hexes'
//! decks, on stderr: their zones in each snapshot, and every move, pile status, card
//! status, rename and image change touching them or a card that has been in them.
use std::collections::BTreeSet;
use std::sync::OnceLock;

use super::{FATE_DECKS, Reducer};
use crate::model;

const ENV: &str = "DOMINION_ONLINE_DEBUG";

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var(ENV).is_ok_and(|v| v.split(',').any(|s| s.trim() == "fate")))
}

/// The zones and cards followed: the decks' own zones, any zone a PilesStatus pairs with
/// one, where cards leaving them go, and every card seen in such a move.
#[derive(Clone, Default)]
pub(super) struct FateWatch {
    zones: BTreeSet<i32>,
    cards: BTreeSet<i32>,
}

impl Reducer {
    fn is_fate_zone(&self, zone: &model::Zone) -> bool {
        self.catalog
            .card(zone.pile_name)
            .is_ok_and(|c| FATE_DECKS.iter().any(|d| d.0 == c.key || d.1 == c.key))
    }

    fn describe_zone(&self, index: i32) -> String {
        let Ok(z) = self.zone(index) else {
            return format!("zone {index} (unknown)");
        };
        let pile = self
            .catalog
            .card(z.pile_name)
            .map_or("?", |c| c.key.as_str());
        format!(
            "zone {index} (kind {}, owner {}, pile {} {pile})",
            z.kind, z.owner, z.pile_name
        )
    }

    fn describe_card(&self, id: i32) -> String {
        if id < 0 {
            return id.to_string();
        }
        let name = self.raw_name(id).ok();
        let key = name
            .and_then(|n| self.catalog.card(n).ok())
            .map_or("?", |c| c.key.as_str());
        let statuses: Vec<_> = self
            .state
            .iter()
            .flat_map(|s| &s.card_statuses)
            .filter(|s| s.card == id)
            .map(|s| &s.properties)
            .collect();
        let images: Vec<_> = self
            .state
            .iter()
            .flat_map(|s| &s.temporary_effects.image_changes)
            .filter(|c| c.id == id)
            .map(|c| c.card_name)
            .collect();
        format!(
            "{id}={key}({}) statuses {statuses:?} images {images:?}",
            name.unwrap_or(-1)
        )
    }

    fn fate_log(&self, what: String) {
        eprintln!(
            "dominion-online: fate debug: game {}: {what}",
            self.game_id.unwrap_or_default()
        );
    }

    pub(super) fn fate_debug_snapshot(&mut self) {
        self.fate_watch = FateWatch::default();
        if !enabled() {
            return;
        }
        let Ok(state) = self.state() else {
            return;
        };
        // An unnamed hidden window could be a discard pile too.
        let watched: Vec<_> = state
            .zones
            .iter()
            .filter(|z| self.is_fate_zone(z) || (z.owner < 0 && matches!(z.kind, 9 | 14..=19)))
            .map(|z| (z.index, z.cards.clone()))
            .collect();
        for (index, cards) in watched {
            let cards: Vec<_> = cards.iter().map(|id| self.describe_card(*id)).collect();
            self.fate_log(format!("snapshot {}: {cards:?}", self.describe_zone(index)));
            self.fate_watch.zones.insert(index);
        }
    }

    pub(super) fn fate_debug_event(&mut self, event: &model::Event) {
        if !enabled() || self.fate_watch.zones.is_empty() {
            return;
        }
        use model::Event::*;
        let watching = |r: &Self, zone: i32| r.fate_watch.zones.contains(&zone);
        let card = |r: &Self, id: &i32| r.fate_watch.cards.contains(id);
        match event {
            CardMove(m) => {
                let from = watching(self, m.from_zone);
                if !(from
                    || watching(self, m.to_zone)
                    || m.before.iter().chain(&m.after).any(|id| card(self, id)))
                {
                    return;
                }
                let pairs: Vec<_> = (m.before.iter().zip(&m.after))
                    .map(|(b, a)| {
                        format!("{} -> {}", self.describe_card(*b), self.describe_card(*a))
                    })
                    .collect();
                self.fate_log(format!(
                    "move {} -> {} (movement {}, animation {}): {pairs:?}",
                    self.describe_zone(m.from_zone),
                    self.describe_zone(m.to_zone),
                    m.movement_type,
                    m.animation_class
                ));
                if from {
                    self.fate_watch.zones.insert(m.to_zone);
                }
                let ids = m.before.iter().chain(&m.after).filter(|id| **id >= 0);
                self.fate_watch.cards.extend(ids);
            }
            PilesStatus(p) => {
                if !(watching(self, p.draw_index) || watching(self, p.discard_index)) {
                    return;
                }
                self.fate_log(format!(
                    "piles status: draw {} size {}, discard {} size {}, top {}",
                    self.describe_zone(p.draw_index),
                    p.draw_size,
                    self.describe_zone(p.discard_index),
                    p.discard_size,
                    self.describe_card(p.top_card_id)
                ));
                self.fate_watch
                    .zones
                    .extend([p.draw_index, p.discard_index]);
            }
            PileUpdate(p) if watching(self, p.index) => {
                let top = self.describe_card(p.top_card_id);
                self.fate_log(format!(
                    "pile update {}: top {top}",
                    self.describe_zone(p.index)
                ));
            }
            PileReorder(p) if watching(self, p.pile) => {
                let cards: Vec<_> = p.cards.iter().map(|id| self.describe_card(*id)).collect();
                self.fate_log(format!("reorder {}: {cards:?}", self.describe_zone(p.pile)));
            }
            CardStatus(s) if card(self, &s.card) => {
                self.fate_log(format!(
                    "card status {}: properties {:?}, stays out {}",
                    self.describe_card(s.card),
                    s.properties,
                    s.stays_out
                ));
            }
            Rename(r) if card(self, &r.id) => {
                let card = self.describe_card(r.id);
                self.fate_log(format!("rename {card} to {}", r.card_name));
            }
            ImageChange(c) if card(self, &c.id) => {
                let card = self.describe_card(c.id);
                self.fate_log(format!("image change {card} to {}", c.card_name));
            }
            _ => {}
        }
    }
}
