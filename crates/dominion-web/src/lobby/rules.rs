//! A table without the UI: the rules its host edits (dominion.games' Kingdom Options and
//! Game Options) to and from the server's `TableSpec`, the kingdom as text, the card
//! selector's search, and the seats as the host changes them.

use crate::cards::{CardDb, LANDSCAPE_KINDS};
use dominion_protocol::api::{CardInfo, DealRequest, DealSlot, Dealt};
use dominion_protocol::lobby::{
    Clock, FeaturedPool, FeaturedPreset, Pool, PoolCatalog, PoolDefinition, SeatEdit, SeatKind,
    TableInfo, TableSeat, TableSpec, UndoRule,
};
use dominion_protocol::matches::MatchSettings;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_PLAYERS: usize = 6;
pub const KINGDOM_SLOTS: usize = 10;
/// Landscape slots and required landscapes together.
pub const MAX_LANDSCAPES: usize = 4;

/// The expansions as dominion.games orders them, with the file name of their symbol.
/// "Deprecated" holds the cards removed in second editions (only in the card selector).
pub const EXPANSIONS: [(&str, &str); 17] = [
    ("Base", "base"),
    ("Intrigue", "intrigue"),
    ("Seaside", "seaside"),
    ("Alchemy", "alchemy"),
    ("Prosperity", "prosperity"),
    ("Cornucopia & Guilds", "cornucopia-guilds"),
    ("Hinterlands", "hinterlands"),
    ("Dark Ages", "dark-ages"),
    ("Adventures", "adventures"),
    ("Empires", "empires"),
    ("Nocturne", "nocturne"),
    ("Renaissance", "renaissance"),
    ("Menagerie", "menagerie"),
    ("Allies", "allies"),
    ("Plunder", "plunder"),
    ("Rising Sun", "rising-sun"),
    ("Promos", "promos"),
];
pub const DEPRECATED: &str = "Deprecated";

/// The white symbol of an expansion (or of [`DEPRECATED`]) in the asset cache.
pub fn expansion_icon(set: &str) -> String {
    let file = EXPANSIONS
        .iter()
        .find(|(s, _)| *s == set)
        .map(|(_, f)| f.to_string())
        .unwrap_or_else(|| {
            set.to_lowercase()
                .replace([' ', '&'], "-")
                .replace("--", "-")
        });
    format!("images/elements/{file}-small-white.png")
}

/// The expansions a kingdom can be dealt from, in dominion.games' order.
pub fn expansions(db: &CardDb) -> Vec<String> {
    let have: BTreeSet<&str> = db
        .all()
        .iter()
        .filter(|c| c.kingdom && !c.removed)
        .map(|c| c.set.as_str())
        .collect();
    let mut out: Vec<String> = EXPANSIONS
        .iter()
        .filter(|(s, _)| have.contains(s))
        .map(|(s, _)| s.to_string())
        .collect();
    for s in have {
        if !out.iter().any(|o| o == s) {
            out.push(s.to_string());
        }
    }
    out
}

/// Those of `sets` with Kingdom cards a second edition removed.
pub fn sets_with_removed(db: &CardDb, sets: &[String]) -> Vec<String> {
    (sets.iter())
        .filter(|s| {
            (db.all().iter()).any(|c| c.set == **s && c.kingdom && c.removed && !c.unimplemented)
        })
        .cloned()
        .collect()
}

/// Colonies and Shelters: chosen at setup, or forced either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ternary {
    #[default]
    Random,
    Yes,
    No,
}

impl Ternary {
    /// dominion.games' order: Random, Yes, No.
    pub fn cycle(self) -> Ternary {
        match self {
            Ternary::Random => Ternary::Yes,
            Ternary::Yes => Ternary::No,
            Ternary::No => Ternary::Random,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Ternary::Random => "Random",
            Ternary::Yes => "Yes",
            Ternary::No => "No",
        }
    }

    pub fn value(self) -> Option<bool> {
        match self {
            Ternary::Random => None,
            Ternary::Yes => Some(true),
            Ternary::No => Some(false),
        }
    }

    pub fn of(value: Option<bool>) -> Ternary {
        match value {
            None => Ternary::Random,
            Some(true) => Ternary::Yes,
            Some(false) => Ternary::No,
        }
    }
}

/// What a landscape slot may be dealt, as in the server's deal.
pub const SLOT_KINDS: [&str; 5] = ["Event", "Landmark", "Project", "Way", "Trait"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandscapeSlot {
    /// Bit `i` set: it may be a `SLOT_KINDS[i]`.
    pub kinds: u8,
    /// It may stay empty.
    pub empty: bool,
}

impl LandscapeSlot {
    pub const ANY: LandscapeSlot = LandscapeSlot {
        kinds: (1 << SLOT_KINDS.len()) - 1,
        empty: true,
    };
    pub const NO_WAY: LandscapeSlot = LandscapeSlot {
        kinds: ((1 << SLOT_KINDS.len()) - 1) & !(1 << 3),
        empty: true,
    };

    pub fn takes(&self, i: usize) -> bool {
        self.kinds & (1 << i) != 0
    }

    /// What it may be, as dominion.games' tooltip says it: "Event, Way or empty".
    pub fn describe(&self) -> String {
        let mut parts: Vec<&str> = (0..SLOT_KINDS.len())
            .filter(|&i| self.takes(i))
            .map(|i| SLOT_KINDS[i])
            .collect();
        if self.empty {
            parts.push("empty");
        }
        match parts.split_last() {
            None => String::new(),
            Some((last, [])) => last.to_string(),
            Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        }
    }

    pub fn deal(&self) -> DealSlot {
        DealSlot {
            kinds: (0..SLOT_KINDS.len())
                .filter(|&i| self.takes(i))
                .map(|i| SLOT_KINDS[i].to_lowercase())
                .collect(),
            optional: self.empty,
        }
    }

    pub fn from_deal(slot: &DealSlot) -> LandscapeSlot {
        let kinds = (0..SLOT_KINDS.len())
            .filter(|&i| {
                slot.kinds
                    .iter()
                    .any(|k| k.eq_ignore_ascii_case(SLOT_KINDS[i]))
            })
            .fold(0, |bits, i| bits | (1 << i));
        LandscapeSlot {
            kinds,
            empty: slot.optional,
        }
    }

    /// Toggles a kind (or, with `None`, whether it may stay empty). Returns `false` when
    /// nothing would be left, which removes the slot on dominion.games.
    pub fn toggle(&mut self, kind: Option<usize>) -> bool {
        match kind {
            Some(i) => self.kinds ^= 1 << i,
            None => self.empty = !self.empty,
        }
        self.kinds != 0
    }
}

/// A Kingdom slot that isn't left to chance, or is left to one set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pick {
    Card(String),
    /// A random Kingdom pile from this set.
    FromSet(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableRules {
    #[serde(default)]
    pub pool: Option<Pool>,
    pub randomize_order: bool,
    pub kingdom: Vec<Pick>,
    pub landscapes: Vec<String>,
    pub slots: Vec<LandscapeSlot>,
    /// The expansions random cards come from.
    pub sets: BTreeSet<String>,
    /// Those of `sets` whose cards removed in second editions are dealt too.
    #[serde(default)]
    pub removed_from: BTreeSet<String>,
    pub colonies: Ternary,
    pub shelters: Ternary,
    /// The Banned cards list applies.
    pub respect_banned: bool,
    /// Blank: none.
    pub turn_limit: String,
    /// The game counts for ratings, when its players can play for them.
    pub rated: bool,
    /// Signed-in people may watch the game.
    pub watchable: bool,
    /// A player who has left, or takes too long, forfeits.
    pub timed: bool,
    /// A chess clock: a player whose time runs out forfeits.
    #[serde(default)]
    pub clock: Option<Clock>,
    /// Whether players may take back answers.
    #[serde(default = "no_undo")]
    pub undo: UndoRule,
    /// Cards some of the kingdom is dealt from first.
    #[serde(default)]
    pub featured: Featured,
    pub match_settings: Option<MatchSettings>,
}

fn no_undo() -> UndoRule {
    UndoRule::Off
}

/// The featured pool as the host edits it: no cards, no pool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Featured {
    /// The preset the pool is, until its cards are edited.
    #[serde(default)]
    pub preset: Option<String>,
    pub cards: Vec<String>,
    /// Kingdom slots dealt from the pool.
    pub kingdom: u8,
    /// Landscape slots dealt from the pool.
    pub landscapes: u8,
}

impl Default for Featured {
    fn default() -> Featured {
        Featured {
            preset: None,
            cards: vec![],
            kingdom: FeaturedPool::KINGDOM,
            landscapes: FeaturedPool::LANDSCAPES,
        }
    }
}

/// What a featured pool may hold: implemented Kingdom piles, and landscapes a slot is dealt.
pub fn featurable(c: &CardInfo) -> bool {
    !c.unimplemented && (c.kingdom || SLOT_KINDS.iter().any(|k| k.eq_ignore_ascii_case(&c.kind)))
}

impl Featured {
    pub fn has(&self, name: &str) -> bool {
        self.cards.iter().any(|c| c == name)
    }

    /// Makes the pool `preset`: its cards and counts.
    pub fn apply_preset(&mut self, preset: &FeaturedPreset) {
        *self = Featured {
            preset: Some(preset.name.clone()),
            cards: preset.cards.clone(),
            kingdom: preset.kingdom,
            landscapes: preset.landscapes,
        };
    }

    /// Adds a card the pool may hold. Whether it did.
    pub fn add(&mut self, db: &CardDb, name: &str) -> bool {
        match db.get(name) {
            Some(c) if featurable(c) && !self.has(&c.name) => {
                self.cards.push(c.name.clone());
                self.preset = None;
                true
            }
            _ => false,
        }
    }

    /// Adds every card of `set` the pool may hold but those removed in second editions.
    /// How many it added.
    pub fn add_set(&mut self, db: &CardDb, set: &str) -> usize {
        let mut cards: Vec<&CardInfo> = (db.all().iter())
            .filter(|c| c.set == set && !c.removed && featurable(c))
            .collect();
        cards.sort_by(|a, b| card_order(db, a, b));
        let names: Vec<String> = cards.iter().map(|c| c.name.clone()).collect();
        names.iter().filter(|n| self.add(db, n)).count()
    }

    pub fn remove(&mut self, name: &str) {
        if self.has(name) {
            self.cards.retain(|c| c != name);
            self.preset = None;
        }
    }

    pub fn clear(&mut self) {
        self.cards.clear();
        self.preset = None;
    }

    /// Applies a typed line: comma-separated set names (all of a set's cards) and card
    /// names (each the best match). Returns what matched nothing.
    pub fn apply_text(&mut self, db: &CardDb, text: &str) -> Vec<String> {
        let sets = expansions(db);
        let all: Vec<&CardInfo> = db.all().iter().filter(|c| featurable(c)).collect();
        let mut unknown = vec![];
        for part in split_list(text) {
            if let Some(set) = sets.iter().find(|s| s.eq_ignore_ascii_case(&part)) {
                self.add_set(db, set);
                continue;
            }
            // Studies come with Learning cards. A fuzzy match can turn Hunting into Hunting Party.
            if kind(db, &part) == "study" {
                continue;
            }
            let found = search(db, &all, &part)
                .into_iter()
                .find(|c| c.name.eq_ignore_ascii_case(&part))
                .or_else(|| search(db, &all, &part).into_iter().next());
            match found {
                Some(c) => {
                    let name = c.name.clone();
                    self.add(db, &name);
                }
                None => unknown.push(part),
            }
        }
        unknown
    }

    /// The pool's Kingdom piles and landscapes.
    pub fn counts(&self, db: &CardDb) -> (usize, usize) {
        let count = |f: fn(&CardInfo) -> bool| {
            (self.cards.iter())
                .filter(|n| db.get(n).is_some_and(f))
                .count()
        };
        (count(|c| c.kingdom), count(is_landscape))
    }

    /// What tells the host the pool deals fewer than its counts ask.
    pub fn shortfall(&self, db: &CardDb) -> Option<String> {
        if self.cards.is_empty() {
            return None;
        }
        let (piles, landscapes) = self.counts(db);
        let short = |have: usize, want: u8, one: &str, many: &str| {
            let what = if have == 1 { one } else { many };
            (have < usize::from(want)).then(|| format!("{have} {what}"))
        };
        let parts: Vec<String> = [
            short(piles, self.kingdom, "Kingdom pile", "Kingdom piles"),
            short(landscapes, self.landscapes, "landscape", "landscapes"),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!parts.is_empty()).then(|| {
            format!(
                "The pool has only {}: only those are dealt from it.",
                parts.join(" and ")
            )
        })
    }

    fn spec(&self, slots: usize) -> Result<Option<FeaturedPool>, String> {
        if self.cards.is_empty() && self.preset.is_none() {
            return Ok(None);
        }
        if usize::from(self.kingdom) > KINGDOM_SLOTS {
            return Err(format!(
                "At most {KINGDOM_SLOTS} Kingdom slots can be dealt from the featured pool."
            ));
        }
        if usize::from(self.landscapes) > slots {
            return Err(format!(
                "The kingdom has {slots} landscape slots: at most that many can be dealt from \
                 the featured pool."
            ));
        }
        Ok(Some(FeaturedPool {
            preset: self.preset.clone(),
            cards: self.cards.clone(),
            kingdom: Some(self.kingdom),
            landscapes: Some(self.landscapes),
        }))
    }

    fn of(spec: Option<&FeaturedPool>) -> Featured {
        spec.map_or_else(Featured::default, |f| Featured {
            preset: f.preset.clone(),
            cards: f.cards.clone(),
            kingdom: f.kingdom.unwrap_or(FeaturedPool::KINGDOM),
            landscapes: f.landscapes.unwrap_or(FeaturedPool::LANDSCAPES),
        })
    }
}

fn pool_sets(pool: &PoolDefinition, all: &[String]) -> BTreeSet<String> {
    let sets = &pool.sets;
    (all.iter())
        .filter(|s| sets.is_empty() || sets.contains(s))
        .cloned()
        .collect()
}

impl TableRules {
    /// A new table's rules: every expansion, the default landscape slots.
    pub fn new(sets: &[String]) -> TableRules {
        TableRules::from_spec(&TableSpec::default(), sets)
    }

    /// The rules a table has on the server. `all` is every expansion: the ones random
    /// cards come from when the spec names none.
    pub fn from_spec(spec: &TableSpec, all: &[String]) -> TableRules {
        let cards = spec.kingdom.iter().cloned().map(Pick::Card);
        let from_sets = spec.from_sets.iter().cloned().map(Pick::FromSet);
        TableRules {
            pool: spec.pool,
            randomize_order: spec.randomize_order,
            kingdom: cards.chain(from_sets).collect(),
            landscapes: spec.landscapes.clone(),
            slots: match &spec.slots {
                Some(slots) => slots.iter().map(LandscapeSlot::from_deal).collect(),
                None => vec![LandscapeSlot::ANY, LandscapeSlot::NO_WAY],
            },
            sets: if spec.sets.is_empty() {
                all
            } else {
                &spec.sets
            }
            .iter()
            .cloned()
            .collect(),
            removed_from: spec.removed_from.iter().cloned().collect(),
            colonies: Ternary::of(spec.colonies),
            shelters: Ternary::of(spec.shelters),
            respect_banned: spec.respect_banned,
            turn_limit: spec.turn_limit.map(|n| n.to_string()).unwrap_or_default(),
            rated: spec.rated,
            watchable: spec.watchable,
            timed: spec.timed,
            clock: spec.clock,
            undo: spec.undo,
            featured: Featured::of(spec.featured.as_ref()),
            match_settings: spec.match_settings,
        }
    }

    /// These rules as the server keeps them, or why they can't be sent. Every expansion
    /// of `all` being on is sent as none named, which means the same.
    pub fn spec(&self, all: &[String]) -> Result<TableSpec, String> {
        if self.sets.is_empty() && self.kingdom.len() < KINGDOM_SLOTS {
            return Err("Choose at least one expansion to deal random cards from.".into());
        }
        let every = self.sets.len() == all.len() && all.iter().all(|s| self.sets.contains(s));
        Ok(TableSpec {
            pool: self.pool,
            sets: if every {
                vec![]
            } else {
                self.sets.iter().cloned().collect()
            },
            kingdom: self
                .required_piles()
                .iter()
                .map(|s| s.to_string())
                .collect(),
            from_sets: self
                .kingdom
                .iter()
                .filter_map(|p| match p {
                    Pick::FromSet(s) => Some(s.clone()),
                    Pick::Card(_) => None,
                })
                .collect(),
            removed_from: self.removed_from.iter().cloned().collect(),
            landscapes: self.landscapes.clone(),
            slots: Some(self.slots.iter().map(LandscapeSlot::deal).collect()),
            respect_banned: self.respect_banned,
            colonies: self.colonies.value(),
            shelters: self.shelters.value(),
            turn_limit: parse_number::<u32>(&self.turn_limit, "The turn limit")?,
            randomize_order: self.randomize_order,
            rated: self.rated,
            watchable: self.watchable,
            timed: self.timed,
            clock: self.clock,
            undo: self.undo,
            featured: self.featured.spec(self.slots.len())?,
            match_settings: self.match_settings,
        })
    }

    /// Back to ten random slots, the default landscape slots, Random and Random, and
    /// every expansion's current cards ("Clear Selection").
    pub fn clear_selection(&mut self, sets: &[String]) {
        self.pool = None;
        self.kingdom.clear();
        self.landscapes.clear();
        self.slots = vec![LandscapeSlot::ANY, LandscapeSlot::NO_WAY];
        self.colonies = Ternary::Random;
        self.shelters = Ternary::Random;
        self.sets = sets.iter().cloned().collect();
        self.removed_from.clear();
    }

    pub fn required_piles(&self) -> Vec<&str> {
        self.kingdom
            .iter()
            .filter_map(|p| match p {
                Pick::Card(c) => Some(c.as_str()),
                Pick::FromSet(_) => None,
            })
            .collect()
    }

    pub fn landscape_count(&self) -> usize {
        self.landscapes.len() + self.slots.len()
    }

    pub fn has(&self, name: &str) -> bool {
        self.landscapes.iter().any(|l| l == name) || self.required_piles().contains(&name)
    }

    /// Whether a card can be added: a Kingdom pile while a slot is free, a landscape
    /// while fewer than [`MAX_LANDSCAPES`] are set, and nothing already in.
    pub fn can_add(&self, db: &CardDb, name: &str) -> bool {
        let Some(c) = db.get(name) else {
            return false;
        };
        if self.has(&c.name) {
            return false;
        }
        if is_landscape(c) {
            let replaces = ONLY_ONE.contains(&c.kind.as_str())
                && self.landscapes.iter().any(|l| kind(db, l) == c.kind);
            replaces || self.landscape_count() < MAX_LANDSCAPES
        } else {
            c.kingdom && self.kingdom.len() < KINGDOM_SLOTS
        }
    }

    /// Adds a Kingdom pile or landscape if it can be added. A game has one Ally and one
    /// Prophecy, so either replaces one of its kind.
    pub fn add(&mut self, db: &CardDb, name: &str) -> bool {
        if !self.can_add(db, name) {
            return false;
        }
        let c = db.get(name).expect("can_add found it");
        if is_landscape(c) {
            if ONLY_ONE.contains(&c.kind.as_str()) {
                self.landscapes.retain(|l| kind(db, l) != c.kind);
            }
            self.landscapes.push(c.name.clone());
        } else {
            self.kingdom.push(Pick::Card(c.name.clone()));
        }
        true
    }

    pub fn add_from_set(&mut self, set: &str) -> bool {
        if self.kingdom.len() >= KINGDOM_SLOTS {
            return false;
        }
        self.kingdom.push(Pick::FromSet(set.to_string()));
        true
    }

    pub fn remove(&mut self, name: &str) {
        self.kingdom.retain(|p| p != &Pick::Card(name.to_string()));
        self.landscapes.retain(|l| l != name);
    }

    pub fn remove_pick(&mut self, i: usize) {
        if i < self.kingdom.len() {
            self.kingdom.remove(i);
        }
    }

    pub fn add_slot(&mut self) {
        if self.landscape_count() < MAX_LANDSCAPES {
            self.slots.push(LandscapeSlot::ANY);
        }
    }

    /// A click on one expansion: on, or off unless it is the last one.
    pub fn toggle_set(&mut self, set: &str) {
        if self.sets.contains(set) {
            if self.sets.len() > 1 {
                self.sets.remove(set);
                self.removed_from.remove(set);
            }
        } else {
            self.sets.insert(set.to_string());
        }
    }

    /// Whether `set`'s removed cards are dealt too. Turning them on turns `set` on.
    pub fn toggle_removed(&mut self, set: &str) {
        if !self.removed_from.remove(set) {
            self.sets.insert(set.to_string());
            self.removed_from.insert(set.to_string());
        }
    }

    /// Those of `with_removed` that are on, each dealing its removed cards too.
    pub fn include_removed(&mut self, with_removed: &[String]) {
        self.removed_from = (with_removed.iter())
            .filter(|s| self.sets.contains(*s))
            .cloned()
            .collect();
    }

    /// Deals from `pool`'s expansions of `all`, and no others.
    pub fn deal_from(&mut self, pool: &PoolDefinition, all: &[String]) {
        self.clear_selection(all);
        self.featured.clear();
        self.pool = Some(pool.id);
        self.sets = pool_sets(pool, all);
    }

    pub fn random_deal(&self, pools: &PoolCatalog, all: &[String]) -> bool {
        self.kingdom.is_empty()
            && self.landscapes.is_empty()
            && self.slots == [LandscapeSlot::ANY, LandscapeSlot::NO_WAY]
            && self.removed_from.is_empty()
            && self.featured.cards.is_empty()
            && self.featured.preset.is_none()
            && self.colonies == Ternary::Random
            && self.shelters == Ternary::Random
            && pools.active().any(|p| self.deals_from(p, all))
    }

    pub fn apply_pool_rules(&mut self, pools: &PoolCatalog, all: &[String], admin: bool) {
        if self.pool.is_some_and(|id| {
            !pools
                .active()
                .any(|p| p.id == id && self.deals_from(p, all))
        }) {
            self.pool = None;
        }
        if !admin && !self.random_deal(pools, all) {
            self.rated = false;
            self.pool = None;
        }
    }

    pub fn deals_from(&self, pool: &PoolDefinition, all: &[String]) -> bool {
        self.sets == pool_sets(pool, all)
    }

    /// "All": none when any is on, else every one.
    pub fn toggle_all_sets(&mut self, all: &[String]) {
        if self.sets.is_empty() {
            self.sets = all.iter().cloned().collect();
        } else {
            self.sets.clear();
            self.removed_from.clear();
        }
    }

    /// The kingdom as dominion.games writes it under the cards: the chosen cards
    /// (Kingdom piles by cost then name, then landscapes) in lower case, then Shelters and
    /// Colonies when they aren't Random.
    pub fn kingdom_code(&self, db: &CardDb) -> String {
        let mut cards: Vec<&CardInfo> = self
            .required_piles()
            .into_iter()
            .chain(self.landscapes.iter().map(String::as_str))
            .filter_map(|n| db.get(n))
            .collect();
        cards.sort_by(|a, b| card_order(db, a, b));
        let mut parts: Vec<String> = cards.iter().map(|c| c.name.to_lowercase()).collect();
        match self.shelters {
            Ternary::Yes => parts.push("Shelters".into()),
            Ternary::No => parts.push("No Shelters".into()),
            Ternary::Random => {}
        }
        match self.colonies {
            Ternary::Yes => parts.push("Colonies".into()),
            Ternary::No => parts.push("No Colonies".into()),
            Ternary::Random => {}
        }
        parts.join(", ")
    }

    /// Applies a line typed into the card selector: comma-separated card names (each
    /// the best match for what was typed), and Colonies, No Colonies, Shelters, No
    /// Shelters. Returns what matched nothing.
    pub fn apply_text(&mut self, db: &CardDb, text: &str) -> Vec<String> {
        let mut unknown = vec![];
        for part in split_list(text) {
            match part.to_lowercase().as_str() {
                "colonies" => self.colonies = Ternary::Yes,
                "no colonies" => self.colonies = Ternary::No,
                "shelters" => self.shelters = Ternary::Yes,
                "no shelters" => self.shelters = Ternary::No,
                _ => {
                    let name = part.split('(').next().unwrap_or_default().trim();
                    // A played game's kingdom names its Studies, which their Learning cards bring.
                    if kind(db, name) == "study" {
                        continue;
                    }
                    let all: Vec<&CardInfo> = db.all().iter().filter(|c| selectable(c)).collect();
                    let found = search(db, &all, name)
                        .into_iter()
                        .find(|c| c.name.eq_ignore_ascii_case(name))
                        .or_else(|| search(db, &all, name).into_iter().next());
                    match found {
                        Some(c) => {
                            let name = c.name.clone();
                            self.add(db, &name);
                        }
                        None => unknown.push(part),
                    }
                }
            }
        }
        unknown
    }

    /// What `POST /api/deal` is asked for: these rules for `players` seats, with
    /// `banned` when the table respects the list.
    pub fn deal_request(
        &self,
        all: &[String],
        players: usize,
        banned: &[String],
    ) -> Result<DealRequest, String> {
        let spec = self.spec(all)?;
        Ok(DealRequest {
            players: players as u8,
            sets: spec.sets,
            kingdom: spec.kingdom,
            from_sets: spec.from_sets,
            removed_from: spec.removed_from,
            landscapes: spec.landscapes,
            slots: spec.slots,
            banned: if self.respect_banned {
                banned.to_vec()
            } else {
                vec![]
            },
            featured: spec.featured,
            seed: None,
        })
    }

    /// Replaces the random Kingdom slots and landscape slots with what was dealt for
    /// them, so the table shows the kingdom it will start with. The pool has been dealt.
    pub fn take_deal(&mut self, dealt: &Dealt) {
        self.kingdom = dealt.kingdom.iter().cloned().map(Pick::Card).collect();
        self.landscapes = dealt.landscapes.clone();
        self.slots.clear();
        self.featured.clear();
    }
}

const ONLY_ONE: [&str; 2] = ["ally", "prophecy"];

fn kind(db: &CardDb, name: &str) -> String {
    db.get(name).map(|c| c.kind.clone()).unwrap_or_default()
}

pub fn is_landscape(c: &CardInfo) -> bool {
    LANDSCAPE_KINDS.contains(&c.kind.as_str())
}

/// What the card selector offers: Kingdom piles and landscapes.
pub fn selectable(c: &CardInfo) -> bool {
    !c.unimplemented && (c.kingdom || is_landscape(c))
}

/// The set a card is listed under in the card selector.
pub fn listed_set(c: &CardInfo) -> &str {
    if c.removed { DEPRECATED } else { &c.set }
}

fn cost_key(db: &CardDb, c: &CardInfo) -> (u32, u32, u32) {
    let key = |c: &CardInfo| c.cost.map(|c| (c.coins, c.potions, c.debt));
    key(c)
        .or_else(|| {
            db.all()
                .iter()
                .filter(|m| m.pile.as_deref() == Some(c.name.as_str()))
                .filter_map(key)
                .min()
        })
        .unwrap_or_default()
}

/// dominion.games' card order: Kingdom cards before landscapes, then by cost ($, then
/// Potions, then Debt), then by name.
pub fn card_order(db: &CardDb, a: &CardInfo, b: &CardInfo) -> std::cmp::Ordering {
    is_landscape(a)
        .cmp(&is_landscape(b))
        .then_with(|| cost_key(db, a).cmp(&cost_key(db, b)))
        .then_with(|| a.name.cmp(&b.name))
}

/// The cards of one listed set (or all of them), in dominion.games' order.
pub fn set_cards<'a>(db: &'a CardDb, set: Option<&str>) -> Vec<&'a CardInfo> {
    let mut cards: Vec<&CardInfo> = db
        .all()
        .iter()
        .filter(|c| selectable(c) && set.is_none_or(|s| listed_set(c) == s))
        .collect();
    cards.sort_by(|a, b| card_order(db, a, b));
    cards
}

/// How well a name matches what was typed, as the card selector ranks it (lower is
/// better): the name itself, its initials, a Way's last word, a prefix, then (from four
/// letters) any part.
pub fn match_rank(name: &str, query: &str, way: bool) -> Option<u8> {
    let name = name.to_lowercase();
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    if name == q {
        return Some(1);
    }
    let initials: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .collect();
    if initials == q {
        return Some(2);
    }
    if way && let Some(last) = name.split_whitespace().last() {
        if last == q {
            return Some(3);
        }
        if last.starts_with(&q) {
            return Some(4);
        }
    }
    if name.starts_with(&q) {
        return Some(4);
    }
    if q.chars().count() > 3 && name.contains(&q) {
        return Some(5);
    }
    None
}

/// `cards` matching `query`, best first (then in card order).
pub fn search<'a>(db: &CardDb, cards: &[&'a CardInfo], query: &str) -> Vec<&'a CardInfo> {
    let mut found: Vec<(u8, &CardInfo)> = cards
        .iter()
        .filter_map(|c| match_rank(&c.name, query, c.kind == "way").map(|r| (r, *c)))
        .collect();
    found.sort_by(|(ra, a), (rb, b)| ra.cmp(rb).then_with(|| card_order(db, a, b)));
    found.into_iter().map(|(_, c)| c).collect()
}

/// Comma-separated parts, keeping commas inside parentheses.
fn split_list(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut depth = 0i32;
    for ch in text.chars() {
        match ch {
            ',' if depth == 0 => out.push(std::mem::take(&mut cur)),
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            _ => cur.push(ch),
        }
    }
    out.push(cur);
    out.into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// A whole number field: empty is `None`.
pub fn parse_number<T: std::str::FromStr>(text: &str, what: &str) -> Result<Option<T>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    t.parse()
        .map(Some)
        .map_err(|_| format!("{what} must be a whole number."))
}

/// Where a table is, as dominion.games' Tables tab says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableStatus {
    New,
    Running,
    PostGame,
}

impl TableStatus {
    pub const ALL: [TableStatus; 3] = [
        TableStatus::New,
        TableStatus::Running,
        TableStatus::PostGame,
    ];

    pub fn of(table: &TableInfo) -> TableStatus {
        match (&table.game, &table.last_game) {
            _ if super::match_running(table).is_some() => TableStatus::Running,
            (Some(_), _) => TableStatus::Running,
            (None, Some(_)) => TableStatus::PostGame,
            (None, None) => TableStatus::New,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TableStatus::New => "New",
            TableStatus::Running => "Running",
            TableStatus::PostGame => "Post-game",
        }
    }
}

/// A table's seats as the host sends them back: every seated player kept, by name.
pub fn seat_edits(seats: &[TableSeat]) -> Vec<SeatEdit> {
    seats
        .iter()
        .map(|seat| match seat.kind {
            SeatKind::Open => SeatEdit::Open,
            SeatKind::Player => match &seat.user {
                Some(user) => SeatEdit::Player(user.name.clone()),
                None => SeatEdit::Open,
            },
            SeatKind::Token => SeatEdit::Token(seat.name.clone().unwrap_or_default()),
            SeatKind::Agent => match &seat.user {
                Some(user) => SeatEdit::Agent(dominion_protocol::lobby::AgentSelection::new(
                    user.name.clone(),
                    seat.options,
                )),
                None => SeatEdit::Open,
            },
        })
        .collect()
}

/// A name for a new token seat that no seat at the table has: `stem` and a number.
pub fn free_seat_name(seats: &[TableSeat], stem: &str) -> String {
    let taken = |name: &str| {
        seats.iter().any(|seat| {
            let held = seat.name.as_deref();
            let held = held.or(seat.user.as_ref().map(|u| u.name.as_str()));
            held.is_some_and(|h| h.eq_ignore_ascii_case(name))
        })
    };
    (1..)
        .map(|n| format!("{stem} {n}"))
        .find(|name| !taken(name))
        .unwrap_or_default()
}

/// What a table that isn't playing waits for, as told to `me`: its empty slots to be
/// taken, then `me` to be ready, then the others, then a host watching to start it.
pub fn waiting_for(table: &TableInfo, me: &str) -> Option<String> {
    if table.game.is_some() || super::match_running(table).is_some() {
        return None;
    }
    let what = match table.spec.match_settings {
        Some(_) => "match",
        None => "game",
    };
    let open = (table.seats.iter())
        .filter(|s| s.kind == SeatKind::Open)
        .count();
    match open {
        0 => {}
        1 => return Some("Waiting for someone to take the empty slot.".into()),
        n => return Some(format!("Waiting for players to take the {n} empty slots.")),
    }
    let unready: Vec<&str> = (table.seats.iter())
        .filter(|s| s.kind == SeatKind::Player && !s.ready)
        .filter_map(|s| s.user.as_ref().map(|u| u.name.as_str()))
        .collect();
    let others: Vec<&str> = unready.iter().copied().filter(|n| *n != me).collect();
    let host_sits = (table.seats.iter()).any(|s| {
        s.kind == SeatKind::Player && s.user.as_ref().is_some_and(|u| u.name == table.host)
    });
    match (others.as_slice(), unready.len() > others.len()) {
        ([], false) if host_sits || table.host_ready => None,
        ([], false) if table.host == me => Some(format!("The {what} starts when you start it.")),
        ([], false) => Some(format!("Waiting for {} to start the {what}.", table.host)),
        ([], true) => Some(format!("The {what} starts when you are ready.")),
        (_, true) => Some(format!("The {what} starts when everyone is ready.")),
        (others, false) => Some(format!("Waiting for {} to be ready.", others.join(", "))),
    }
}
