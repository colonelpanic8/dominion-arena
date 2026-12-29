//! Card data from `GET /api/cards`, looked up by name.

use dominion_protocol::api::CardInfo;
use std::collections::{BTreeSet, HashMap};

pub const LANDSCAPE_KINDS: [&str; 7] = [
    "event", "landmark", "project", "way", "ally", "trait", "prophecy",
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardDb {
    cards: Vec<CardInfo>,
    by_name: HashMap<String, usize>,
    by_key: HashMap<String, usize>,
    piles: HashMap<String, Vec<usize>>,
}

fn key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

impl CardDb {
    pub fn new(cards: Vec<CardInfo>) -> CardDb {
        let mut by_name = HashMap::with_capacity(cards.len());
        let mut by_key = HashMap::with_capacity(cards.len());
        let mut piles: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, c) in cards.iter().enumerate() {
            by_name.insert(c.name.clone(), i);
            by_key.insert(key(&c.name), i);
            if c.kind == "card" {
                let pile = c.pile.as_deref().unwrap_or(&c.name);
                piles.entry(pile.to_string()).or_default().push(i);
            }
        }
        CardDb {
            cards,
            by_name,
            by_key,
            piles,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    pub fn all(&self) -> &[CardInfo] {
        &self.cards
    }

    /// The cards there is something to show of: not those of an unreleased set known only
    /// by name and types.
    pub fn revealed(&self) -> impl Iterator<Item = &CardInfo> {
        self.cards
            .iter()
            .filter(|c| !c.unimplemented || !c.text.is_empty())
    }

    fn index_of(&self, name: &str) -> Option<usize> {
        self.by_name
            .get(name)
            .copied()
            .or_else(|| self.by_key.get(&key(name)).copied())
    }

    /// Looks a card up by name, ignoring case, spaces and punctuation.
    pub fn get(&self, name: &str) -> Option<&CardInfo> {
        self.index_of(name).map(|i| &self.cards[i])
    }

    /// Where a card comes in the server's list: by set as released, as dominion.games
    /// orders its cards (unknown cards last).
    pub fn order(&self, name: &str) -> usize {
        self.index_of(name).unwrap_or(usize::MAX)
    }

    /// Possible cards in the same pile, whether named by its top, randomizer or a member.
    pub fn pile_members(&self, name: &str) -> Vec<&CardInfo> {
        let Some(card) = self.get(name) else {
            return vec![];
        };
        let pile = card.pile.as_deref().unwrap_or(&card.name);
        self.piles
            .get(pile)
            .map(|indices| indices.iter().map(|&i| &self.cards[i]).collect())
            .unwrap_or_default()
    }

    /// Whether the pile `name` belongs to contains more than one distinct card.
    pub fn has_multiple_pile_members(&self, name: &str) -> bool {
        let Some(card) = self.get(name) else {
            return false;
        };
        let pile = card.pile.as_deref().unwrap_or(&card.name);
        self.piles.get(pile).is_some_and(|v| v.len() > 1)
    }

    /// The card's text as a tooltip: name, types, cost and official text.
    pub fn tooltip(&self, name: &str) -> String {
        let Some(c) = self.get(name) else {
            return String::new();
        };
        let mut head = format!("{} — {}", c.name, c.types.join(" - "));
        if let Some(cost) = &c.cost {
            let mut parts = vec![];
            if cost.coins > 0 || (cost.potions == 0 && cost.debt == 0) {
                parts.push(format!("${}", cost.coins));
            }
            if cost.potions > 0 {
                parts.push(format!("{}P", cost.potions));
            }
            if cost.debt > 0 {
                parts.push(format!("{}D", cost.debt));
            }
            let mut cost = parts.join(" ");
            if c.variable_cost {
                cost.push('*');
            }
            if c.overpay {
                cost.push('+');
            }
            head.push_str(&format!(" ({cost})"));
        }
        let text = c.text.replace("\n---\n", "\n—————\n");
        format!("{head}\n{text}")
    }

    fn names(&self, keep: impl Fn(&CardInfo) -> bool) -> Vec<String> {
        let mut names: Vec<String> = self
            .cards
            .iter()
            .filter(|c| keep(c))
            .map(|c| c.name.clone())
            .collect();
        names.sort();
        names
    }

    /// Kingdom cards a game can be set up with.
    pub fn kingdom_names(&self) -> Vec<String> {
        self.names(|c| c.kingdom && !c.removed)
    }

    /// Events, Landmarks, Projects, Ways, Allies, Traits and Prophecies.
    pub fn landscape_names(&self) -> Vec<String> {
        self.names(|c| LANDSCAPE_KINDS.contains(&c.kind.as_str()) && !c.removed)
    }

    /// Everything a "name a card" decision accepts.
    pub fn nameable(&self) -> Vec<String> {
        self.names(|c| c.kind == "card")
    }

    /// The sets a random kingdom can be dealt from.
    pub fn sets(&self) -> Vec<String> {
        self.cards
            .iter()
            .filter(|c| c.kingdom && !c.removed)
            .map(|c| c.set.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// The card a "name a card" answer names, if `input` is one.
    pub fn card_name(&self, input: &str) -> Option<&str> {
        self.get(input)
            .filter(|c| c.kind == "card")
            .map(|c| c.name.as_str())
    }
}
