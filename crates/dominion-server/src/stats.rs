//! Advanced Dominion statistics: per-game activity extraction from `dominion_engine::Game`
//! and aggregation over the history read model (`PastGame`) into global meta, card
//! analytics, board-conditional metrics, and player/agent playstyle profiles.

use dominion_engine::{Card, Counter, Event as LogEvent, Game, Kind, PlayerId, TrashedFrom, Types};
use dominion_protocol::lobby::{PastGame, PastPlayer, PlayedBy, SeatAgent, UserRef, Venue};
use dominion_protocol::stats::{
    AltVpGroup, AltVpStats, BoardTagInfo, BoardTerm, CardStat, FilterRecord, FilterRecords,
    GameShapeStats, GlobalStats, PlayerCardStat, PlayerComparisonRow, PlayerStats, PlaystyleStats,
    StatsQuery, TypeShare, UsageStats, Versus, VersusBucket, VersusCard, VersusGame, VersusOutcome,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

mod actions;
mod economy;
pub(crate) mod flow;

/// Version stored alongside each serialized [`GameActivity`] in `game_stats`. Bump when
/// changing what [`extract`] writes so old rows are re-indexed and never mixed with current
/// rows.
pub const STATS_VERSION: i32 = 5;

/// Compact per-game activity extracted from an engine [`Game`] at game end (or backfilled
/// from a saved snapshot). Stored in SQLite so stats queries never re-read game files.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameActivity {
    /// Whether individual turns can be published in History.
    #[serde(default)]
    pub watchable: bool,
    pub seats: Vec<SeatActivity>,
}

/// One seat's recorded activity over a single game.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeatActivity {
    pub seat: u8,
    /// Cards and landscapes bought (`Event::Bought` + `Event::BoughtLandscape`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bought: BTreeMap<String, u32>,
    /// Cards gained (`Event::Gained`, which includes bought cards plus non-buy gains).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gained: BTreeMap<String, u32>,
    /// Cards and landscapes bought during turns 1 and 2.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opening: Vec<String>,
    /// Cards played (`Event::Played`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub played: BTreeMap<String, u32>,
    /// Total times a Way was used (`Event::UsedWay`).
    #[serde(default)]
    pub ways_used: u32,
    /// Times each specific Way was used (`Event::UsedWay`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ways_used_by: BTreeMap<String, u32>,
    /// Own cards trashed during this player's own turn (excludes opponent-attack trashes
    /// like Swindler/Knights and cards trashed directly from the Supply or a pile).
    #[serde(default)]
    pub trashed: u32,
    /// Starting junk trashed on this player's own turn (Copper, Estate, Curse, Ruins, Shelters).
    #[serde(default)]
    pub trashed_junk: u32,
    /// Total cards owned at game end.
    #[serde(default)]
    pub final_deck: u32,
    /// Shuffles performed (`Event::Shuffled`).
    #[serde(default)]
    pub shuffles: u32,
    /// Total Action cards played.
    #[serde(default)]
    pub actions_played: u32,
    /// Action cards played on each of this seat's turns (Turn 1 at index 0, Turn 2 at index 1, ...).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions_by_turn: Vec<u32>,
    #[serde(default)]
    pub output: Vec<dominion_protocol::stats::TurnOutput>,
    #[serde(default)]
    pub off_turn_gains: u32,
    /// Maximum Action cards played in a single turn.
    #[serde(default)]
    pub peak_actions_turn: u32,
    /// Maximum buys in a single turn.
    #[serde(default)]
    pub peak_buys_turn: u32,
    /// Number of turns with at least 2 buys.
    #[serde(default)]
    pub multi_buy_turns: u32,
    /// Number of turns where the seat gained >= 18 VP (3 Provinces' worth of Victory cards + VP tokens).
    #[serde(default)]
    pub megaturns: u32,
    /// Turn number of the seat's first Province or Colony gained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_province_turn: Option<u32>,
    /// Turn number of the seat's first Duchy gained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_duchy_turn: Option<u32>,
    /// VP tokens held at game end.
    #[serde(default)]
    pub vp_tokens: i32,
    /// VP each card name or landscape scored at game end, VP tokens aside
    /// ([`Game::score_parts`]). Sources scoring 0 are left out.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub scored: BTreeMap<String, i32>,
}

impl SeatActivity {
    /// VP tokens plus what alternative VP sources scored (see [`alt_vp_class`]).
    pub fn alt_vp(&self) -> i32 {
        let idx = card_index();
        self.vp_tokens
            + self
                .scored
                .iter()
                .filter(|(name, _)| {
                    idx.get(name)
                        .is_some_and(|c| idx.tags.get(&c).is_some_and(|b| b & TAG_ALT_VP != 0))
                })
                .map(|(_, vp)| vp)
                .sum::<i32>()
    }

    /// The seat's whole score.
    pub fn score(&self) -> i32 {
        self.vp_tokens + self.scored.values().sum::<i32>()
    }
}

/// Extracts [`GameActivity`] from a finished (or in-progress) engine [`Game`].
pub fn extract(game: &Game) -> GameActivity {
    let n = game.num_players();
    let seats: Vec<SeatActivity> = (0..n)
        .map(|i| {
            let p = PlayerId(i as u8);
            SeatActivity {
                seat: i as u8,
                final_deck: game.player(p).owned().count() as u32,
                vp_tokens: game.player(p).vp_tokens,
                scored: game
                    .score_parts(p)
                    .into_iter()
                    .filter(|part| part.vp != 0)
                    .map(|part| (part.card.name().to_string(), part.vp))
                    .collect(),
                ..SeatActivity::default()
            }
        })
        .collect();

    extract_log(seats, game.log())
}

fn extract_log(mut seats: Vec<SeatActivity>, log: &[LogEvent]) -> GameActivity {
    let n = seats.len();
    let mut current_turn = vec![0u32; n];
    let mut turn_owner: Option<usize> = None;
    let mut turn_actions = 0u32;
    let mut turn_buys = 0u32;
    let mut turn_vp_gained = 0i32;

    let flush_turn = |owner: Option<usize>,
                      actions: &mut u32,
                      buys: &mut u32,
                      vp: &mut i32,
                      seats: &mut [SeatActivity]| {
        if let Some(idx) = owner
            && let Some(s) = seats.get_mut(idx)
        {
            s.output.last_mut().unwrap().vp = *vp as u32;
            s.actions_by_turn.push(*actions);
            s.peak_actions_turn = s.peak_actions_turn.max(*actions);
            s.peak_buys_turn = s.peak_buys_turn.max(*buys);
            if *buys >= 2 {
                s.multi_buy_turns += 1;
            }
            if *vp >= 18 {
                s.megaturns += 1;
            }
        }
        *actions = 0;
        *buys = 0;
        *vp = 0;
    };

    for event in log {
        match event {
            LogEvent::TurnStart { player, turn, .. } => {
                flush_turn(
                    turn_owner,
                    &mut turn_actions,
                    &mut turn_buys,
                    &mut turn_vp_gained,
                    &mut seats,
                );
                let idx = player.index();
                if idx < n {
                    seats[idx].output.push(Default::default());
                    current_turn[idx] = *turn;
                    turn_owner = Some(idx);
                } else {
                    turn_owner = None;
                }
            }
            LogEvent::Bought { player, card } | LogEvent::BoughtLandscape { player, card } => {
                let idx = player.index();
                if let Some(s) = seats.get_mut(idx) {
                    let name = card.name().to_string();
                    *s.bought.entry(name.clone()).or_insert(0) += 1;
                    if current_turn[idx] > 0 && current_turn[idx] <= 2 {
                        s.opening.push(name);
                    }
                    if turn_owner == Some(idx) {
                        turn_buys += 1;
                    }
                }
            }
            LogEvent::Gained { player, card, .. } => {
                let idx = player.index();
                if let Some(s) = seats.get_mut(idx) {
                    *s.gained.entry(card.name().to_string()).or_insert(0) += 1;
                    if turn_owner == Some(idx) {
                        s.output
                            .last_mut()
                            .unwrap()
                            .gained
                            .push(card.name().to_string());
                    } else if turn_owner.is_some() {
                        s.off_turn_gains += 1;
                    }
                    if turn_owner == Some(idx)
                        && matches!(card, Card::Province | Card::Colony)
                        && s.first_province_turn.is_none()
                    {
                        s.first_province_turn = Some(s.output.len() as u32);
                    }
                    let t = current_turn[idx];
                    if t > 0 && *card == Card::Duchy && s.first_duchy_turn.is_none() {
                        s.first_duchy_turn = Some(t);
                    }
                    if turn_owner == Some(idx) && card.def().vp > 0 {
                        turn_vp_gained += i32::from(card.def().vp);
                    }
                }
            }
            LogEvent::Played { player, card } => {
                let idx = player.index();
                if let Some(s) = seats.get_mut(idx) {
                    *s.played.entry(card.name().to_string()).or_insert(0) += 1;
                    if card.is(Types::ACTION) {
                        s.actions_played += 1;
                        if turn_owner == Some(idx) {
                            turn_actions += 1;
                        }
                    }
                }
            }
            LogEvent::UsedWay { player, way, .. } => {
                if let Some(s) = seats.get_mut(player.index()) {
                    s.ways_used += 1;
                    *s.ways_used_by.entry(way.name().to_string()).or_insert(0) += 1;
                }
            }
            LogEvent::Trashed { player, card, from } => {
                // Only credit deck trashing to the player on their own turn so opponent
                // attacks (Swindler, Knights, Thief, Pirate Ship, etc.) don't inflate
                // the victim's trashing metrics.
                if matches!(from, Some(TrashedFrom::Supply | TrashedFrom::Pile))
                    || turn_owner != Some(player.index())
                {
                    continue;
                }
                if let Some(s) = seats.get_mut(player.index()) {
                    s.trashed += 1;
                    s.output.last_mut().unwrap().trashed += 1;
                    if is_junk(*card) {
                        s.trashed_junk += 1;
                    }
                }
            }
            LogEvent::Shuffled { player } => {
                if let Some(s) = seats.get_mut(player.index()) {
                    s.shuffles += 1;
                }
            }
            LogEvent::Counter {
                player: Some(player),
                counter: Counter::VpTokens,
                delta,
                ..
            } if turn_owner == Some(player.index()) && *delta > 0 => {
                turn_vp_gained += *delta;
            }
            _ => {}
        }
    }
    flush_turn(
        turn_owner,
        &mut turn_actions,
        &mut turn_buys,
        &mut turn_vp_gained,
        &mut seats,
    );

    GameActivity {
        seats,
        watchable: false,
    }
}

fn is_junk(card: Card) -> bool {
    matches!(card, Card::Copper | Card::Estate | Card::Curse)
        || card.is(Types::RUINS | Types::SHELTER)
}

/// All recognized board tags `(id, label)`.
pub const BOARD_TAGS: &[(&str, &str)] = &[
    ("trashing", "Trashing"),
    ("plus-buy", "+Buy"),
    ("village", "Village"),
    ("curser", "Curser"),
    ("alt-vp", "Alt VP"),
    ("alt-vp-bounded", "Bounded alt VP"),
    ("alt-vp-unbounded", "Unbounded alt VP"),
    ("colonies", "Colonies"),
    ("shelters", "Shelters"),
    ("landscapes", "Landscapes"),
];

const TAG_TRASHING: u8 = 1 << 0;
const TAG_PLUS_BUY: u8 = 1 << 1;
const TAG_VILLAGE: u8 = 1 << 2;
const TAG_CURSER: u8 = 1 << 3;
const TAG_ALT_VP_BOUNDED: u8 = 1 << 4;
const TAG_ALT_VP_UNBOUNDED: u8 = 1 << 5;
const TAG_ALT_VP: u8 = TAG_ALT_VP_BOUNDED | TAG_ALT_VP_UNBOUNDED;

#[derive(Clone)]
struct CardMeta {
    kind: String,
    set: String,
    cost: String,
    types: Vec<String>,
    basic: bool,
    buyable: bool,
}

/// Precomputed O(1) lookup tables over the static card catalog, initialized once.
struct CardIndex {
    /// By the exact name games are recorded with, which needs no normalizing.
    by_exact: HashMap<&'static str, Card>,
    by_name: HashMap<String, Card>,
    pile_members: HashMap<Card, Vec<Card>>,
    pile_of: HashMap<Card, Card>,
    tags: HashMap<Card, u8>,
    meta: HashMap<Card, CardMeta>,
    potion_cost: HashMap<Card, bool>,
}

fn normalize_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn card_index() -> &'static CardIndex {
    static INDEX: OnceLock<CardIndex> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut by_exact = HashMap::with_capacity(Card::ALL.len());
        let mut by_name = HashMap::with_capacity(Card::ALL.len());
        let mut pile_members: HashMap<Card, Vec<Card>> = HashMap::with_capacity(Card::ALL.len());
        let mut pile_of: HashMap<Card, Card> = HashMap::with_capacity(Card::ALL.len());
        let mut tags = HashMap::with_capacity(Card::ALL.len());
        let mut meta = HashMap::with_capacity(Card::ALL.len());

        for &c in Card::ALL {
            by_name.insert(normalize_name(c.name()), c);
            by_exact.insert(c.name(), c);
            if let Some(pile) = c.def().pile {
                pile_members.entry(pile).or_default().push(c);
                pile_of.insert(c, pile);
            } else if c.kind() == Kind::Card {
                pile_of.insert(c, c);
            }
            if c.kind() == Kind::Card {
                let entry = pile_members.entry(c).or_default();
                if !entry.contains(&c) {
                    entry.push(c);
                }
            }
            tags.insert(c, compute_card_tag_bits(c));
            meta.insert(c, build_card_meta(c));
        }

        // Propagate member tags & potion costs to their pile randomizers/top cards.
        let mut potion_cost = HashMap::with_capacity(Card::ALL.len());
        for &c in Card::ALL {
            let mut bits = tags.get(&c).copied().unwrap_or(0);
            let mut has_potion = c.cost().is_some_and(|cost| cost.potions > 0);
            if let Some(members) = pile_members.get(&c) {
                for &m in members {
                    bits |= tags.get(&m).copied().unwrap_or(0);
                    has_potion |= m.cost().is_some_and(|cost| cost.potions > 0);
                }
            }
            tags.insert(c, bits);
            potion_cost.insert(c, has_potion);
        }

        // Heirlooms, starting cards and side piles (Pasture, Demesne) score for the card
        // that brings them.
        let alt_vp: Vec<(Card, u8)> = Card::ALL
            .iter()
            .map(|&c| {
                let related = c.related();
                let bits = related
                    .heirloom
                    .iter()
                    .chain(related.piles)
                    .chain(related.starting)
                    .fold(0, |bits, r| bits | tags.get(r).copied().unwrap_or(0));
                (c, bits & TAG_ALT_VP)
            })
            .collect();
        for (c, bits) in alt_vp {
            *tags.entry(c).or_default() |= bits;
        }

        // Cards sharing a normalized name resolve as `by_name` has them.
        for (name, card) in &mut by_exact {
            *card = by_name[&normalize_name(name)];
        }

        CardIndex {
            by_exact,
            by_name,
            pile_members,
            pile_of,
            tags,
            meta,
            potion_cost,
        }
    })
}

impl CardIndex {
    fn get(&self, name: &str) -> Option<Card> {
        (self.by_exact.get(name))
            .or_else(|| self.by_name.get(&normalize_name(name)))
            .copied()
    }

    fn members(&self, card: Card) -> &[Card] {
        self.pile_members
            .get(&card)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn pile_key(&self, card: Card) -> Card {
        self.pile_of.get(&card).copied().unwrap_or(card)
    }

    fn card_meta(&self, name: &str) -> CardMeta {
        self.get(name)
            .and_then(|c| self.meta.get(&c).cloned())
            .unwrap_or_else(|| CardMeta {
                kind: "Card".into(),
                set: String::new(),
                cost: String::new(),
                types: vec![],
                basic: false,
                buyable: true,
            })
    }
}

fn build_card_meta(card: Card) -> CardMeta {
    let (kind, buyable) = match card.kind() {
        Kind::Card | Kind::Randomizer => ("Card", true),
        Kind::Event => ("Event", true),
        Kind::Project => ("Project", true),
        Kind::Way => ("Way", true),
        Kind::Landmark => ("Landmark", false),
        Kind::Ally => ("Ally", false),
        Kind::Trait => ("Trait", false),
        Kind::Prophecy => ("Prophecy", false),
        Kind::Study => ("Study", false),
        Kind::Boon => ("Boon", false),
        Kind::Hex => ("Hex", false),
        Kind::State => ("State", false),
        Kind::Artifact => ("Artifact", false),
    };
    CardMeta {
        kind: kind.into(),
        set: card.set().to_string(),
        cost: card.cost().map(|c| c.to_string()).unwrap_or_default(),
        types: card.type_names().into_iter().map(str::to_string).collect(),
        basic: card.is_basic(),
        buyable,
    }
}

fn compute_card_tag_bits(c: Card) -> u8 {
    let mut bits = 0u8;
    if card_has_trashing(c) {
        bits |= TAG_TRASHING;
    }
    if card_has_plus_buy(c) {
        bits |= TAG_PLUS_BUY;
    }
    if card_has_village(c) {
        bits |= TAG_VILLAGE;
    }
    if card_has_curser(c) {
        bits |= TAG_CURSER;
    }
    match alt_vp_class(c) {
        Some(AltVp::Bounded) => bits |= TAG_ALT_VP_BOUNDED,
        Some(AltVp::Unbounded) => bits |= TAG_ALT_VP_UNBOUNDED,
        None => {}
    }
    bits
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AltVp {
    /// Its total is capped by a pile or a pool fixed at setup.
    Bounded,
    /// A repeatable VP token source that can keep scoring until the game ends.
    Unbounded,
}

/// Whether `c` scores VP other than the basic Victory cards and Curses. Penalties
/// (Wall, Wolf Den, Bandit Fort, Miserable) are not alternative VP.
fn alt_vp_class(c: Card) -> Option<AltVp> {
    match c {
        Card::Monument
        | Card::Bishop
        | Card::Goons
        | Card::Collection
        | Card::ChariotRace
        | Card::Plunder
        | Card::Temple
        | Card::WildHunt
        | Card::FarmersMarket
        | Card::Conquest
        | Card::Wedding
        | Card::Tomb => Some(AltVp::Unbounded),
        // Tokens from a Landmark's pool, or capped by the piles they need.
        Card::Aqueduct
        | Card::Arena
        | Card::Basilica
        | Card::Baths
        | Card::Battlefield
        | Card::Colonnade
        | Card::DefiledShrine
        | Card::Labyrinth
        | Card::MountainPass
        | Card::Emporium
        | Card::Groundskeeper
        | Card::Sacrifice
        | Card::Ritual
        | Card::Triumph
        | Card::Dominate
        | Card::SaltTheEarth
        | Card::Investment
        // Scored at the end from what players own.
        | Card::Fountain
        | Card::Keep
        | Card::Museum
        | Card::Obelisk
        | Card::Orchard
        | Card::Palace
        | Card::Tower
        | Card::TriumphalArch
        | Card::PlateauShepherds => Some(AltVp::Bounded),
        _ if c.kind() == Kind::Card
            && !c.is_basic()
            && c.is(Types::VICTORY)
            && !c.is(Types::SHELTER) =>
        {
            Some(AltVp::Bounded)
        }
        _ => None,
    }
}

/// True when `c` lets a player trash cards from their own deck/hand/discard/play (not
/// reacting to being trashed, not only trashing itself, not trashing from the Supply or
/// opponents' decks).
fn card_has_trashing(c: Card) -> bool {
    if matches!(
        c.kind(),
        Kind::Landmark | Kind::Boon | Kind::Hex | Kind::State
    ) {
        return false;
    }
    let text = c.text().to_ascii_lowercase();
    if !text.contains("trash") {
        return false;
    }
    // Split into sentences/lines and inspect each clause independently so reactions like
    // "When you trash this..." or opponent-attack sentences don't create false positives.
    for sentence in text.split(['\n', '.']) {
        let s = sentence.trim();
        if !s.contains("trash") {
            continue;
        }
        if s.starts_with("when you trash this")
            || s.starts_with("when this is trashed")
            || s.contains("from the supply")
            || s.contains("from the trash")
            || s.contains("in the trash")
            || s.contains("to the trash")
            || s.contains("each other player")
            || s.contains("other players")
            || s.contains("another player")
            || s.contains("they trash")
            || s.contains("he trashes")
            || s.contains("you may trash this")
            || s.starts_with("trash this")
        {
            continue;
        }
        // Positive patterns for genuine deck-thinning / trashing own cards.
        let deck_trash_patterns = [
            "trash a card",
            "trash up to",
            "trash any number",
            "trash and/or discard",
            "trash a copper",
            "trash an estate",
            "trash a treasure",
            "trash an action",
            "trash a victory",
            "trash a non-",
            "trash 2 cards",
            "trash two cards",
            "trash 1 of them",
            "trash one of them",
            "trash one",
            "trash either",
            "trash the top",
            "trash the revealed",
            "trash it or discard",
            "discard or trash",
            "trash or discard",
            "trash all",
            "trash your hand",
            "trash cards from",
            "trash a different",
            "trash a card from",
            "trash any of them",
            "trash the rest",
            "trash the other",
            "trash each",
            "trash as many",
        ];
        if deck_trash_patterns.iter().any(|p| s.contains(p)) {
            return true;
        }
    }
    false
}

fn card_has_plus_buy(c: Card) -> bool {
    if c.def().plus.buys > 0 {
        return true;
    }
    let text = c.text();
    text.contains("+1 Buy")
        || text.contains("+2 Buy")
        || text.contains("+3 Buy")
        || text.contains("+4 Buy")
}

fn card_has_village(c: Card) -> bool {
    if c.def().plus.actions >= 2 {
        return true;
    }
    let text = c.text();
    text.contains("+2 Actions")
        || text.contains("+3 Actions")
        || text.contains("+4 Actions")
        || text.contains("+1 Villager")
        || text.contains("+2 Villagers")
}

/// True when `c` can inflict Curses on opponents (excludes self-curse cards like Cursed
/// Gold or Cursed Village).
fn card_has_curser(c: Card) -> bool {
    let text = c.text().to_ascii_lowercase();
    if !text.contains("curse") {
        return false;
    }
    if text.contains("each other player gains a curse")
        || text.contains("each other player may") && text.contains("gains a curse")
    {
        return true;
    }
    if !c.is(Types::ATTACK) {
        return false;
    }
    // Check sentences mentioning opponents / attacks gaining a Curse.
    text.split(['\n', '.']).any(|s| {
        let s = s.trim();
        s.contains("curse")
            && (s.contains("each other player")
                || s.contains("they gain a curse")
                || s.contains("gains a curse")
                || s.contains("exiles a curse"))
    })
}

/// Returns every board tag applying to `game`.
pub fn board_tags_of(game: &PastGame) -> Vec<&'static str> {
    let idx = card_index();
    let mut bits = 0u8;
    for name in game.kingdom.iter().chain(&game.landscapes) {
        if let Some(c) = idx.get(name) {
            bits |= idx.tags.get(&c).copied().unwrap_or(0);
        }
    }
    let mut tags = Vec::with_capacity(BOARD_TAGS.len());
    if bits & TAG_TRASHING != 0 {
        tags.push("trashing");
    }
    if bits & TAG_PLUS_BUY != 0 {
        tags.push("plus-buy");
    }
    if bits & TAG_VILLAGE != 0 {
        tags.push("village");
    }
    if bits & TAG_CURSER != 0 {
        tags.push("curser");
    }
    if bits & TAG_ALT_VP != 0 {
        tags.push("alt-vp");
    }
    if bits & TAG_ALT_VP_BOUNDED != 0 {
        tags.push("alt-vp-bounded");
    }
    if bits & TAG_ALT_VP_UNBOUNDED != 0 {
        tags.push("alt-vp-unbounded");
    }
    if has_colonies(game) {
        tags.push("colonies");
    }
    if has_shelters(game) {
        tags.push("shelters");
    }
    if !game.landscapes.is_empty() {
        tags.push("landscapes");
    }
    tags
}

fn has_colonies(game: &PastGame) -> bool {
    game.others
        .iter()
        .any(|o| o.eq_ignore_ascii_case("Colony") || o.eq_ignore_ascii_case("Platinum"))
}

fn has_shelters(game: &PastGame) -> bool {
    game.others.iter().any(|o| {
        o.eq_ignore_ascii_case("Shelters")
            || o.eq_ignore_ascii_case("Necropolis")
            || o.eq_ignore_ascii_case("Hovel")
            || o.eq_ignore_ascii_case("Overgrown Estate")
    })
}

fn has_potion(game: &PastGame) -> bool {
    let idx = card_index();
    game.others.iter().any(|o| o.eq_ignore_ascii_case("Potion"))
        || game.kingdom.iter().any(|name| {
            idx.get(name)
                .and_then(|c| idx.potion_cost.get(&c).copied())
                .unwrap_or(false)
        })
}

fn has_buyable_or_usable_landscape(game: &PastGame) -> bool {
    let idx = card_index();
    game.landscapes.iter().any(|name| {
        idx.get(name)
            .is_some_and(|c| matches!(c.kind(), Kind::Event | Kind::Project | Kind::Way))
    })
}

fn basic_cards_for(game: &PastGame) -> Vec<Card> {
    let mut basics = vec![
        Card::Copper,
        Card::Silver,
        Card::Gold,
        Card::Estate,
        Card::Duchy,
        Card::Province,
        Card::Curse,
    ];
    if has_colonies(game) {
        basics.push(Card::Platinum);
        basics.push(Card::Colony);
    }
    if has_potion(game) {
        basics.push(Card::Potion);
    }
    basics
}

fn board_has_card(game: &PastGame, target: &str) -> bool {
    let target = target.trim();
    if target.is_empty() {
        return true;
    }
    let idx = card_index();
    let resolved = idx.get(target);
    let matches_name = |name: &str| {
        name.eq_ignore_ascii_case(target) || (resolved.is_some() && idx.get(name) == resolved)
    };
    game.kingdom.iter().any(|k| matches_name(k))
        || game.landscapes.iter().any(|l| matches_name(l))
        || game.others.iter().any(|o| matches_name(o))
        || resolved.is_some_and(|c| basic_cards_for(game).contains(&c))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EndingKind {
    ThreePile,
    Province,
    Colony,
    Resign,
    Timeout,
    Other,
}

fn classify_ending(game: &PastGame) -> EndingKind {
    let r = game.reason.to_ascii_lowercase();
    if r.contains("timeout") {
        return EndingKind::Timeout;
    }
    if r.contains("resign") || r.contains("abandon") || game.players.iter().any(|p| p.resigned) {
        return EndingKind::Resign;
    }
    if r.contains("turn") || r.contains("stall") {
        return EndingKind::Other;
    }
    if r.contains("pile") {
        return EndingKind::ThreePile;
    }
    if r.contains("colon") {
        return EndingKind::Colony;
    }
    if r.contains("provinc") {
        return EndingKind::Province;
    }
    // Fallback from emptied piles when reason wasn't explicit.
    if game
        .emptied
        .iter()
        .any(|p| p.eq_ignore_ascii_case("Colony"))
    {
        return EndingKind::Colony;
    }
    if game
        .emptied
        .iter()
        .any(|p| p.eq_ignore_ascii_case("Province"))
    {
        return EndingKind::Province;
    }
    let threshold = if game.players.len() >= 5 { 4 } else { 3 };
    if game.emptied.len() >= threshold {
        return EndingKind::ThreePile;
    }
    EndingKind::Other
}

/// Only games that ended on a natural Dominion end condition (Provinces, Colonies, or
/// 3-pile) feed turn-length, VP-margin, and close-game averages. Turn-limit, stalled,
/// resigned, and timed-out games are excluded.
fn is_decided(kind: EndingKind) -> bool {
    matches!(
        kind,
        EndingKind::ThreePile | EndingKind::Province | EndingKind::Colony
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Win,
    Tie,
    Loss,
}

/// Consistent seat outcome & fractional win credit across 2p, 3p, and 4p games:
/// sole 1st = Win (1.0), shared 1st among `k` players = Tie (`1.0 / k`), else Loss (0.0).
fn seat_outcome(players: &[PastPlayer], me: &PastPlayer) -> (Outcome, f64) {
    if me.rank != 1 {
        return (Outcome::Loss, 0.0);
    }
    let winners = players.iter().filter(|p| p.rank == 1).count().max(1);
    if winners == 1 {
        (Outcome::Win, 1.0)
    } else {
        (Outcome::Tie, 1.0 / winners as f64)
    }
}

/// Expected score for `my_rating` against `opp_rating` on the standard 400-point Elo/Glicko
/// logistic curve (used for 2p rating-adjusted card lift).
fn expected_score_2p(my_rating: f64, opp_rating: f64) -> f64 {
    1.0 / (1.0 + 10.0_f64.powf((opp_rating - my_rating) / 400.0))
}

fn mean(sum: f64, count: u32) -> Option<f64> {
    (count > 0).then(|| sum / f64::from(count))
}

fn mean_u64(sum: u64, count: u32) -> Option<f64> {
    (count > 0).then(|| sum as f64 / f64::from(count))
}

fn ratio(num: u32, den: u32) -> Option<f64> {
    (den > 0).then(|| f64::from(num) / f64::from(den))
}

/// Running accumulator for [`GameShapeStats`].
#[derive(Default)]
struct ShapeAcc {
    stats: GameShapeStats,
    score_sum: f64,
    turns_sum: f64,
    turns_n: u32,
    win_turns_sum: f64,
    win_turns_n: u32,
    loss_turns_sum: f64,
    loss_turns_n: u32,
    vp_sum: f64,
    vp_n: u32,
    vp_diff_sum: f64,
    vp_diff_n: u32,
    win_margin_sum: f64,
    win_margin_n: u32,
    loss_margin_sum: f64,
    loss_margin_n: u32,
}

impl ShapeAcc {
    fn add_global(&mut self, game: &PastGame) {
        self.stats.games += 1;
        let ending = classify_ending(game);
        self.count_ending(ending);

        if game.players.len() == 2 {
            let p0 = game.players.iter().find(|p| p.seat == 0);
            let p1 = game.players.iter().find(|p| p.seat == 1);
            if let (Some(p0), Some(p1)) = (p0, p1) {
                self.stats.first_seat_games += 1;
                self.stats.second_seat_games += 1;
                let (o0, _) = seat_outcome(&game.players, p0);
                let (o1, _) = seat_outcome(&game.players, p1);
                if o0 == Outcome::Win {
                    self.stats.first_seat_wins += 1;
                }
                if o1 == Outcome::Win {
                    self.stats.second_seat_wins += 1;
                }
            }
        }

        if is_decided(ending) && !game.players.is_empty() {
            self.stats.decided_games += 1;
            let avg_t = game.players.iter().map(|p| f64::from(p.turns)).sum::<f64>()
                / game.players.len() as f64;
            self.turns_sum += avg_t;
            self.turns_n += 1;

            let avg_v = game.players.iter().map(|p| f64::from(p.vp)).sum::<f64>()
                / game.players.len() as f64;
            self.vp_sum += avg_v;
            self.vp_n += 1;

            if game.players.len() >= 2 {
                let mut vps: Vec<i32> = game.players.iter().map(|p| p.vp).collect();
                vps.sort_unstable_by(|a, b| b.cmp(a));
                let margin = vps[0] - vps[1];
                self.vp_diff_sum += f64::from(margin);
                self.vp_diff_n += 1;
                if margin <= 6 {
                    self.stats.close_games += 1;
                }
            }
        }
    }

    fn add_player(&mut self, game: &PastGame, me: &PastPlayer) {
        self.stats.games += 1;
        let ending = classify_ending(game);
        self.count_ending(ending);
        let (outcome, score) = seat_outcome(&game.players, me);
        self.score_sum += score;
        match outcome {
            Outcome::Win => self.stats.wins += 1,
            Outcome::Tie => self.stats.ties += 1,
            Outcome::Loss => self.stats.losses += 1,
        }

        if ending == EndingKind::ThreePile {
            match outcome {
                Outcome::Win => self.stats.three_pile_wins += 1,
                Outcome::Loss => self.stats.three_pile_losses += 1,
                Outcome::Tie => {}
            }
        }
        if ending == EndingKind::Resign {
            if me.resigned {
                self.stats.resigned_by_self += 1;
            } else if game.players.iter().any(|p| p.seat != me.seat && p.resigned) {
                self.stats.resigned_by_opponent += 1;
            }
        }

        if game.players.len() == 2 {
            if me.seat == 0 {
                self.stats.first_seat_games += 1;
                if outcome == Outcome::Win {
                    self.stats.first_seat_wins += 1;
                }
            } else if me.seat == 1 {
                self.stats.second_seat_games += 1;
                if outcome == Outcome::Win {
                    self.stats.second_seat_wins += 1;
                }
            }
        }

        if is_decided(ending) {
            self.stats.decided_games += 1;
            self.turns_sum += f64::from(me.turns);
            self.turns_n += 1;
            match outcome {
                Outcome::Win => {
                    self.win_turns_sum += f64::from(me.turns);
                    self.win_turns_n += 1;
                }
                Outcome::Loss => {
                    self.loss_turns_sum += f64::from(me.turns);
                    self.loss_turns_n += 1;
                }
                Outcome::Tie => {}
            }

            self.vp_sum += f64::from(me.vp);
            self.vp_n += 1;

            if let Some(best_opp) = game
                .players
                .iter()
                .filter(|p| p.seat != me.seat)
                .map(|p| p.vp)
                .max()
            {
                let diff = me.vp - best_opp;
                self.vp_diff_sum += f64::from(diff);
                self.vp_diff_n += 1;
                match outcome {
                    Outcome::Win => {
                        self.win_margin_sum += f64::from(diff);
                        self.win_margin_n += 1;
                    }
                    Outcome::Loss => {
                        self.loss_margin_sum += f64::from(diff);
                        self.loss_margin_n += 1;
                    }
                    Outcome::Tie => {}
                }
                if diff.abs() <= 6 {
                    self.stats.close_games += 1;
                    if outcome == Outcome::Win {
                        self.stats.close_wins += 1;
                    }
                }
            }
        }
    }

    fn count_ending(&mut self, ending: EndingKind) {
        match ending {
            EndingKind::ThreePile => self.stats.three_pile_games += 1,
            EndingKind::Province => self.stats.province_endings += 1,
            EndingKind::Colony => self.stats.colony_endings += 1,
            EndingKind::Resign => self.stats.resign_endings += 1,
            EndingKind::Timeout => self.stats.timeout_endings += 1,
            EndingKind::Other => self.stats.other_endings += 1,
        }
    }

    fn finish(mut self) -> (GameShapeStats, f64) {
        self.stats.avg_turns = mean(self.turns_sum, self.turns_n);
        self.stats.avg_win_turns = mean(self.win_turns_sum, self.win_turns_n);
        self.stats.avg_loss_turns = mean(self.loss_turns_sum, self.loss_turns_n);
        self.stats.avg_vp = mean(self.vp_sum, self.vp_n);
        self.stats.avg_vp_diff = mean(self.vp_diff_sum, self.vp_diff_n);
        self.stats.avg_win_margin = mean(self.win_margin_sum, self.win_margin_n);
        self.stats.avg_loss_margin = mean(self.loss_margin_sum, self.loss_margin_n);
        let score_rate = mean(self.score_sum, self.stats.games).unwrap_or(0.0);
        (self.stats, score_rate)
    }
}

const TYPE_BUCKETS: &[(&str, Option<Types>)] = &[
    ("Action", Some(Types::ACTION)),
    ("Treasure", Some(Types::TREASURE)),
    ("Victory", Some(Types::VICTORY)),
    ("Attack", Some(Types::ATTACK)),
    ("Duration", Some(Types::DURATION)),
    ("Reaction", Some(Types::REACTION)),
    ("Night", Some(Types::NIGHT)),
    ("Landscape", None),
];

/// Running accumulator for [`PlaystyleStats`].
#[derive(Default)]
struct PlaystyleAcc {
    detailed_games: u32,
    seat_games: u32,
    kingdom_bought: u64,
    distinct_kingdom_piles: u64,
    total_bought: u64,
    total_gained: u64,
    silver_gold: u64,
    base_treasures: u64,
    actions_bought: u64,
    trashed: u64,
    trashed_junk: u64,
    final_deck: u64,
    shuffles: u64,
    actions: actions::Actions,
    economy: economy::Accumulator,
    matchups: actions::Matchups,
    multi_buy_turns: u64,
    megaturn_games: u32,
    first_prov_sum: u64,
    first_prov_n: u32,
    first_duchy_sum: u64,
    first_duchy_n: u32,
    landscape_eligible_seats: u32,
    landscape_used_seats: u32,
    type_counts: [u64; 8],
    alt_vp_bounded: AltVpAcc,
    alt_vp_unbounded: AltVpAcc,
}

#[derive(Default)]
struct AltVpAcc {
    seat_games: u32,
    alt_vp: i64,
    vp_tokens: i64,
    total_vp: i64,
    scoring_seats: u32,
    leader_games: u32,
    leader_score: f64,
}

impl AltVpAcc {
    fn add(
        &mut self,
        game: &PastGame,
        player: &PastPlayer,
        act: &GameActivity,
        seat: &SeatActivity,
    ) {
        let alt_vp = seat.alt_vp();
        self.seat_games += 1;
        self.alt_vp += i64::from(alt_vp);
        self.vp_tokens += i64::from(seat.vp_tokens);
        self.total_vp += i64::from(seat.score());
        if alt_vp > 0 {
            self.scoring_seats += 1;
        }
        let best_other = act
            .seats
            .iter()
            .filter(|s| s.seat != seat.seat)
            .map(SeatActivity::alt_vp)
            .max();
        if alt_vp > 0 && best_other.is_some_and(|other| alt_vp > other) {
            self.leader_games += 1;
            self.leader_score += seat_outcome(&game.players, player).1;
        }
    }

    fn finish(self) -> AltVpGroup {
        let n = self.seat_games;
        AltVpGroup {
            seat_games: n,
            alt_vp_per_game: mean(self.alt_vp as f64, n),
            vp_tokens_per_game: mean(self.vp_tokens as f64, n),
            alt_vp_share: (self.total_vp > 0).then(|| self.alt_vp as f64 / self.total_vp as f64),
            scoring_rate: ratio(self.scoring_seats, n),
            leader_win_rate: mean(self.leader_score, self.leader_games),
            leader_games: self.leader_games,
        }
    }
}

/// The kind of alt VP a board offers: unbounded if any source is.
fn board_alt_vp(game: &PastGame) -> Option<AltVp> {
    let idx = card_index();
    let bits = game
        .kingdom
        .iter()
        .chain(&game.landscapes)
        .filter_map(|name| idx.get(name))
        .fold(0, |bits, c| bits | idx.tags.get(&c).copied().unwrap_or(0));
    if bits & TAG_ALT_VP_UNBOUNDED != 0 {
        Some(AltVp::Unbounded)
    } else if bits & TAG_ALT_VP_BOUNDED != 0 {
        Some(AltVp::Bounded)
    } else {
        None
    }
}

impl PlaystyleAcc {
    fn add_game_mark(&mut self) {
        self.detailed_games += 1;
    }

    fn add_seat(
        &mut self,
        game: &PastGame,
        player: &PastPlayer,
        act: &GameActivity,
        seat: &SeatActivity,
    ) {
        let idx = card_index();
        let decided = is_decided(classify_ending(game));
        if decided {
            match board_alt_vp(game) {
                Some(AltVp::Bounded) => self.alt_vp_bounded.add(game, player, act, seat),
                Some(AltVp::Unbounded) => self.alt_vp_unbounded.add(game, player, act, seat),
                None => {}
            }
        }
        self.seat_games += 1;
        let mut distinct_piles: BTreeSet<Card> = BTreeSet::new();
        let mut used_landscape = seat.ways_used > 0;

        for (name, &count) in &seat.bought {
            let count_u64 = u64::from(count);
            self.total_bought += count_u64;
            if let Some(card) = idx.get(name) {
                if card.kind().is_landscape() {
                    self.type_counts[7] += count_u64;
                    if count > 0 {
                        used_landscape = true;
                    }
                } else {
                    if !card.is_basic() {
                        self.kingdom_bought += count_u64;
                        distinct_piles.insert(idx.pile_key(card));
                    }
                    if matches!(card, Card::Silver | Card::Gold) {
                        self.silver_gold += count_u64;
                    }
                    if matches!(
                        card,
                        Card::Copper | Card::Silver | Card::Gold | Card::Platinum
                    ) {
                        self.base_treasures += count_u64;
                    }
                    if card.is(Types::ACTION) {
                        self.actions_bought += count_u64;
                    }
                    for (i, (_, flag)) in TYPE_BUCKETS.iter().enumerate() {
                        if let Some(ty) = flag
                            && card.is(*ty)
                        {
                            self.type_counts[i] += count_u64;
                        }
                    }
                }
            }
        }
        self.distinct_kingdom_piles += distinct_piles.len() as u64;
        for &count in seat.gained.values() {
            self.total_gained += u64::from(count);
        }
        self.trashed += u64::from(seat.trashed);
        self.trashed_junk += u64::from(seat.trashed_junk);
        self.final_deck += u64::from(seat.final_deck);
        self.shuffles += u64::from(seat.shuffles);
        self.actions.add(game, player, seat);
        self.economy.add(seat);
        self.multi_buy_turns += u64::from(seat.multi_buy_turns);
        if seat.megaturns > 0 {
            self.megaturn_games += 1;
        }
        if decided {
            if let Some(t) = seat.first_province_turn {
                self.first_prov_sum += u64::from(t);
                self.first_prov_n += 1;
            }
            if let Some(t) = seat.first_duchy_turn {
                self.first_duchy_sum += u64::from(t);
                self.first_duchy_n += 1;
            }
        }
        if has_buyable_or_usable_landscape(game) {
            self.landscape_eligible_seats += 1;
            if used_landscape {
                self.landscape_used_seats += 1;
            }
        }
    }

    fn finish(self) -> PlaystyleStats {
        let sg = self.seat_games;
        let type_shares = if sg > 0 {
            TYPE_BUCKETS
                .iter()
                .enumerate()
                .map(|(i, (label, _))| {
                    let count = self.type_counts[i];
                    TypeShare {
                        label: (*label).to_string(),
                        count,
                        per_game: count as f64 / f64::from(sg),
                        share: if self.total_bought > 0 {
                            count as f64 / self.total_bought as f64
                        } else {
                            0.0
                        },
                    }
                })
                .collect()
        } else {
            vec![]
        };

        let mut stats = PlaystyleStats {
            detailed_games: self.detailed_games,
            seat_games: sg,
            kingdom_bought_per_game: mean_u64(self.kingdom_bought, sg),
            distinct_kingdom_piles_per_game: mean_u64(self.distinct_kingdom_piles, sg),
            total_bought_per_game: mean_u64(self.total_bought, sg),
            total_gained_per_game: mean_u64(self.total_gained, sg),
            kingdom_buy_share: (self.total_bought > 0)
                .then(|| self.kingdom_bought as f64 / self.total_bought as f64),
            silver_gold_per_game: mean_u64(self.silver_gold, sg),
            base_treasures_per_game: mean_u64(self.base_treasures, sg),
            actions_bought_per_game: mean_u64(self.actions_bought, sg),
            action_to_money_ratio: (self.silver_gold > 0)
                .then(|| self.actions_bought as f64 / self.silver_gold as f64),
            trashed_per_game: mean_u64(self.trashed, sg),
            junk_trashed_per_game: mean_u64(self.trashed_junk, sg),
            final_deck_size: mean_u64(self.final_deck, sg),
            shuffles_per_game: mean_u64(self.shuffles, sg),
            multi_buy_turns_per_game: mean_u64(self.multi_buy_turns, sg),
            megaturn_rate: ratio(self.megaturn_games, sg),
            avg_first_province_turn: mean_u64(self.first_prov_sum, self.first_prov_n),
            avg_first_duchy_turn: mean_u64(self.first_duchy_sum, self.first_duchy_n),
            landscape_use_rate: ratio(self.landscape_used_seats, self.landscape_eligible_seats),
            type_shares,
            alt_vp: AltVpStats {
                bounded: self.alt_vp_bounded.finish(),
                unbounded: self.alt_vp_unbounded.finish(),
            },
            action_matchups: self.matchups.finish(),
            economy: self.economy.finish(),
            ..Default::default()
        };
        self.actions.finish(&mut stats);
        stats
    }
}

/// Counts buys/uses, gains, and opening buys for `board_card` (handling split/mixed pile
/// members and per-Way activations).
fn seat_card_counts(seat: &SeatActivity, board_card: &str) -> (u32, u32, bool) {
    let idx = card_index();
    let Some(c) = idx.get(board_card) else {
        let bought = seat.bought.get(board_card).copied().unwrap_or(0);
        let gained = seat.gained.get(board_card).copied().unwrap_or(0);
        let opened = seat
            .opening
            .iter()
            .any(|o| o.eq_ignore_ascii_case(board_card));
        return (bought, gained, opened);
    };
    if c.kind() == Kind::Way {
        let uses = seat.ways_used_by.get(c.name()).copied().unwrap_or(0);
        return (uses, uses, false);
    }
    let members = idx.members(c);
    if members.len() <= 1 {
        let name = c.name();
        let bought = seat.bought.get(name).copied().unwrap_or(0);
        let gained = seat.gained.get(name).copied().unwrap_or(0);
        let opened = seat.opening.iter().any(|o| o == name);
        return (bought, gained, opened);
    }
    let mut bought = seat.bought.get(c.name()).copied().unwrap_or(0);
    let mut gained = seat.gained.get(c.name()).copied().unwrap_or(0);
    let mut opened = seat.opening.iter().any(|o| o == c.name());
    for &m in members {
        if m == c {
            continue;
        }
        let name = m.name();
        bought += seat.bought.get(name).copied().unwrap_or(0);
        gained += seat.gained.get(name).copied().unwrap_or(0);
        opened |= seat.opening.iter().any(|o| o == name);
    }
    (bought, gained, opened)
}

/// Whether `board_card` matches any emptied Supply pile in `game.emptied`, resolving
/// split/mixed piles (e.g. `Knights` matching `Dame Anna`, `Castles` matching `King's Castle`).
fn pile_was_emptied(game: &PastGame, board_card: &str) -> bool {
    let idx = card_index();
    let target = idx.get(board_card);
    game.emptied.iter().any(|e| {
        if e.eq_ignore_ascii_case(board_card) {
            return true;
        }
        let (Some(tc), Some(ec)) = (target, idx.get(e)) else {
            return false;
        };
        ec == tc || idx.pile_key(ec) == tc || idx.pile_key(tc) == idx.pile_key(ec)
    })
}

#[derive(Default)]
struct CardAcc {
    board_games: u32,
    detailed_board_games: u32,
    emptied_games: u32,
    turns_sum: f64,
    turns_n: u32,
    three_pile_games: u32,
    seats_total: u32,
    bought_seats: u32,
    gained_seats: u32,
    bought_sum: u64,
    gained_sum: u64,
    opening_seats: u32,
    bought_score_sum: f64,
    skipped_seats: u32,
    skipped_score_sum: f64,
    rating_lift_sum: f64,
    rating_lift_games: u32,
    more_copies_games: u32,
    more_copies_score_sum: f64,
}

/// What every card on a game's board counts alike.
struct GameFacts<'a> {
    game: &'a PastGame,
    three_pile: bool,
    /// The seats' average turns, in a game that ended on its own.
    avg_turns: Option<f64>,
    /// Each recorded seat's activity and score, once the game's log is indexed.
    seats: Option<Vec<(&'a PastPlayer, &'a SeatActivity, f64)>>,
}

impl<'a> GameFacts<'a> {
    fn new(game: &'a PastGame, activity: Option<&'a GameActivity>) -> Self {
        let ending = classify_ending(game);
        let players = &game.players;
        GameFacts {
            game,
            three_pile: ending == EndingKind::ThreePile,
            avg_turns: (is_decided(ending) && !players.is_empty()).then(|| {
                players.iter().map(|p| f64::from(p.turns)).sum::<f64>() / players.len() as f64
            }),
            seats: activity.map(|act| {
                (players.iter())
                    .filter_map(|p| {
                        let seat = act.seats.iter().find(|s| s.seat == p.seat)?;
                        Some((p, seat, seat_outcome(players, p).1))
                    })
                    .collect()
            }),
        }
    }
}

impl CardAcc {
    fn add_game(&mut self, card_name: &str, buyable: bool, facts: &GameFacts<'_>) {
        let game = facts.game;
        self.board_games += 1;
        if facts.three_pile {
            self.three_pile_games += 1;
        }
        if pile_was_emptied(game, card_name) {
            self.emptied_games += 1;
        }
        if let Some(turns) = facts.avg_turns {
            self.turns_sum += turns;
            self.turns_n += 1;
        }

        let Some(seats) = &facts.seats else {
            return;
        };
        self.detailed_board_games += 1;
        if !buyable {
            return;
        }

        let mut seat_gained: Vec<(u8, u32, f64)> = Vec::with_capacity(game.players.len());
        for &(player, seat, score) in seats {
            let (bought, gained, opened) = seat_card_counts(seat, card_name);
            self.seats_total += 1;
            self.bought_sum += u64::from(bought);
            self.gained_sum += u64::from(gained);
            if bought > 0 {
                self.bought_seats += 1;
                self.bought_score_sum += score;
                if game.players.len() == 2
                    && let Some((my_r, _)) = player.rating
                    && let Some(opp_r) = game
                        .players
                        .iter()
                        .find(|p| p.seat != player.seat)
                        .and_then(|p| p.rating.map(|(r, _)| r))
                {
                    self.rating_lift_sum += score - expected_score_2p(my_r, opp_r);
                    self.rating_lift_games += 1;
                }
            } else {
                self.skipped_seats += 1;
                self.skipped_score_sum += score;
            }
            if gained > 0 {
                self.gained_seats += 1;
            }
            if opened {
                self.opening_seats += 1;
            }
            let qty = gained.max(bought);
            seat_gained.push((player.seat, qty, score));
        }

        if game.players.len() == 2 && seat_gained.len() == 2 {
            let (_, q0, s0) = seat_gained[0];
            let (_, q1, s1) = seat_gained[1];
            if q0 != q1 {
                self.more_copies_games += 1;
                self.more_copies_score_sum += if q0 > q1 { s0 } else { s1 };
            }
        }
    }

    fn finish(self, name: String) -> CardStat {
        let meta = card_index().card_meta(&name);
        let buyable = meta.buyable;
        CardStat {
            card: name,
            kind: meta.kind,
            set: meta.set,
            cost: meta.cost,
            types: meta.types,
            basic: meta.basic,
            buyable,
            board_games: self.board_games,
            detailed_board_games: self.detailed_board_games,
            emptied_games: self.emptied_games,
            avg_game_turns: mean(self.turns_sum, self.turns_n),
            three_pile_rate: ratio(self.three_pile_games, self.board_games),
            bought_seat_rate: buyable
                .then(|| ratio(self.bought_seats, self.seats_total))
                .flatten(),
            gained_seat_rate: buyable
                .then(|| ratio(self.gained_seats, self.seats_total))
                .flatten(),
            avg_bought: buyable
                .then(|| mean_u64(self.bought_sum, self.seats_total))
                .flatten(),
            avg_gained: buyable
                .then(|| mean_u64(self.gained_sum, self.seats_total))
                .flatten(),
            opening_rate: buyable
                .then(|| ratio(self.opening_seats, self.seats_total))
                .flatten(),
            win_rate_when_bought: buyable
                .then(|| mean(self.bought_score_sum, self.bought_seats))
                .flatten(),
            win_rate_when_skipped: buyable
                .then(|| mean(self.skipped_score_sum, self.skipped_seats))
                .flatten(),
            bought_seats: self.bought_seats,
            rating_lift_when_bought: buyable
                .then(|| mean(self.rating_lift_sum, self.rating_lift_games))
                .flatten(),
            rating_lift_games: self.rating_lift_games,
            more_copies_win_rate: buyable
                .then(|| mean(self.more_copies_score_sum, self.more_copies_games))
                .flatten(),
            more_copies_games: self.more_copies_games,
        }
    }
}

/// Canonical board cards/landscapes/basics present in `game`, paired with `buyable`.
fn board_entries(game: &PastGame) -> Vec<(&str, bool)> {
    let idx = card_index();
    let named = game.kingdom.iter().chain(&game.landscapes).map(|name| {
        idx.get(name).map_or((name.as_str(), true), |c| {
            (c.name(), idx.meta.get(&c).is_none_or(|m| m.buyable))
        })
    });
    let basics = basic_cards_for(game).into_iter().map(|c| (c.name(), true));
    let mut out: Vec<(&str, bool)> =
        Vec::with_capacity(game.kingdom.len() + game.landscapes.len() + 10);
    for entry in named.chain(basics) {
        if !out.iter().any(|(name, _)| *name == entry.0) {
            out.push(entry);
        }
    }
    out
}

fn matches_game(game: &PastGame, query: &StatsQuery) -> bool {
    query.venue.is_none_or(|v| v == game.venue)
        && (!query.rated || game.rated)
        && (query.series || game.series.is_none())
        && query
            .players
            .is_none_or(|n| game.players.len() == usize::from(n))
}

/// The board criteria shared by every filter option. Resolve card names and
/// derive tags once per game, even when computing alternate player records.
struct Board<'a> {
    game: &'a PastGame,
    tags: Vec<&'static str>,
}

impl<'a> Board<'a> {
    fn new(game: &'a PastGame, cards: &[BoardTerm]) -> Option<Self> {
        if game.voided.is_some()
            || !cards
                .iter()
                .all(|t| t.admits(board_has_card(game, &t.name)))
        {
            return None;
        }
        Some(Self {
            game,
            tags: board_tags_of(game),
        })
    }

    fn matches_tags(&self, terms: &[BoardTerm], except: Option<&str>) -> bool {
        terms.iter().all(|t| {
            except.is_some_and(|id| t.same(id)) || t.admits(self.tags.iter().any(|id| t.same(id)))
        })
    }
}

/// A tag's count and score both require that tag in place of its current term.
fn board_tag_stats<'a>(
    boards: impl Iterator<Item = (&'a Board<'a>, Option<f64>)>,
    terms: &[BoardTerm],
) -> Vec<BoardTagInfo> {
    let mut counts = vec![(0, None); BOARD_TAGS.len()];
    for (board, score) in boards {
        for (i, &(id, _)) in BOARD_TAGS.iter().enumerate() {
            if board.tags.contains(&id) && board.matches_tags(terms, Some(id)) {
                let (games, total) = &mut counts[i];
                *games += 1;
                if let Some(score) = score {
                    *total.get_or_insert(0.0) += score;
                }
            }
        }
    }
    BOARD_TAGS
        .iter()
        .zip(counts)
        .map(|(&(id, label), (games, total))| BoardTagInfo {
            id: id.into(),
            label: label.into(),
            games,
            win_rate: total.and_then(|sum| mean(sum, games)),
        })
        .collect()
}

fn filter_records(
    boards: &[(&Board<'_>, &PastPlayer)],
    query: &StatsQuery,
    official: bool,
) -> FilterRecords {
    let with = |change: &dyn Fn(&mut StatsQuery)| {
        let mut q = query.clone();
        change(&mut q);
        let mut games = 0;
        let mut score = 0.0;
        for &(board, me) in boards {
            if matches_game(board.game, &q) && board.matches_tags(&q.tags, None) {
                games += 1;
                score += seat_outcome(&board.game.players, me).1;
            }
        }
        FilterRecord {
            games,
            win_rate: mean(score, games),
        }
    };
    let venues = if official {
        Vec::new()
    } else {
        [None, Some(Venue::Arena), Some(Venue::Official)]
            .into_iter()
            .map(|v| (v, with(&|q| q.venue = v)))
            .collect()
    };
    FilterRecords {
        venues,
        players: [None, Some(2), Some(3), Some(4)]
            .into_iter()
            .map(|n| (n, with(&|q| q.players = n)))
            .collect(),
        rated: with(&|q| q.rated = true),
        all_boards: with(&|q| q.tags.clear()),
    }
}

/// One comparison row's tallies, and what played it.
type PlayerAcc = (ShapeAcc, PlaystyleAcc, Option<SeatAgent>);

fn add_usage(usage: &mut UsageStats, game: &PastGame, seat: Option<u8>) {
    let mut seen = BTreeSet::new();
    for row in &game.usage {
        if seat.is_some_and(|s| s != row.seat) {
            continue;
        }
        let group = usage.models.entry(row.model.clone()).or_default();
        if seen.insert((row.seat, row.model.as_str())) {
            group.games += 1;
        }
        group.totals.merge(row.totals);
        group.batching.merge(&row.batching);
        usage.all.totals.merge(row.totals);
        usage.all.batching.merge(&row.batching);
    }
    if !seen.is_empty() {
        usage.all.games += 1;
    }
}

/// [`GlobalStats::cards`] over the games [`compute_summary`] counts.
pub fn compute_cards(
    games: &[PastGame],
    activities: &HashMap<String, GameActivity>,
    query: &StatsQuery,
) -> Vec<CardStat> {
    let mut cards: HashMap<&str, CardAcc> = HashMap::new();
    let boards = (games.iter())
        .filter(|g| matches_game(g, query))
        .filter_map(|g| Board::new(g, &query.cards));
    for board in boards.filter(|b| b.matches_tags(&query.tags, None)) {
        let facts = GameFacts::new(board.game, activities.get(&board.game.id));
        for (card, buyable) in board_entries(board.game) {
            (cards.entry(card).or_default()).add_game(card, buyable, &facts);
        }
    }
    let mut rows: Vec<CardStat> = cards
        .into_iter()
        .map(|(name, acc)| acc.finish(name.to_string()))
        .collect();
    rows.sort_by(|a, b| {
        b.board_games
            .cmp(&a.board_games)
            .then_with(|| a.card.cmp(&b.card))
    });
    rows
}

/// Computes [`GlobalStats`] over `PastGame`s from the history read model plus cached
/// [`GameActivity`] keyed by `game.id`, all but the cards ([`compute_cards`]).
pub fn compute_summary(
    games: &[PastGame],
    activities: &HashMap<String, GameActivity>,
    query: &StatsQuery,
    lookup: impl Fn(&str) -> Option<(UserRef, Option<SeatAgent>, Option<f64>)>,
) -> GlobalStats {
    let base: Vec<_> = games
        .iter()
        .filter(|g| matches_game(g, query))
        .filter_map(|g| Board::new(g, &query.cards))
        .collect();
    let board_tags = board_tag_stats(base.iter().map(|b| (b, None)), &query.tags);

    let mut usage = UsageStats::default();
    let mut overview = ShapeAcc::default();
    let mut playstyle = PlaystyleAcc::default();
    // Per account, and for an agent account per model it played under.
    let mut by_player: HashMap<(String, Option<String>), PlayerAcc> = HashMap::new();

    for board in base.iter().filter(|b| b.matches_tags(&query.tags, None)) {
        let game = board.game;
        let activity = activities.get(&game.id);
        overview.add_global(game);
        add_usage(&mut usage, game, None);

        if let Some(act) = activity {
            playstyle.add_game_mark();
            playstyle.matchups.add(game, act, None);
            for player in &game.players {
                if let Some(seat) = act.seats.iter().find(|s| s.seat == player.seat) {
                    playstyle.add_seat(game, player, act, seat);
                }
            }
        }

        // Per-account comparison stats (skipping duplicate accounts in one game and
        // seats where someone else took over the model's seat).
        let mut seen_accounts: BTreeSet<String> = BTreeSet::new();
        for player in &game.players {
            let Some(account) = player.account.as_deref() else {
                continue;
            };
            let key = account.to_ascii_lowercase();
            if !seen_accounts.insert(key.clone()) {
                continue;
            }
            let entry = by_player.entry((key, player.model_key())).or_default();
            entry.0.add_player(game, player);
            if let PlayedBy::Agent(a) = &player.played_by {
                match &mut entry.2 {
                    None => entry.2 = Some(a.clone()),
                    Some(existing) => {
                        if (existing.name.is_none() || existing.name == existing.model)
                            && a.name.is_some()
                            && a.name != a.model
                        {
                            existing.name.clone_from(&a.name);
                        }
                        if existing.program.is_none() && a.program.is_some() {
                            existing.program.clone_from(&a.program);
                        }
                        if existing.effort.is_none() && a.effort.is_some() {
                            existing.effort.clone_from(&a.effort);
                        }
                        if existing.supplements.is_empty() && !a.supplements.is_empty() {
                            existing.supplements.clone_from(&a.supplements);
                        }
                    }
                }
            }
            if let Some(act) = activity
                && let Some(seat) = act.seats.iter().find(|s| s.seat == player.seat)
            {
                entry.1.add_game_mark();
                entry.1.add_seat(game, player, act, seat);
            }
        }
    }

    // The model each account played its latest game under, over every game whatever the
    // filters: its rating goes with that model's row.
    let mut latest: HashMap<String, (u64, Option<String>)> = HashMap::new();
    for game in games {
        for player in &game.players {
            let Some(account) = player.account.as_deref() else {
                continue;
            };
            let at = latest.entry(account.to_ascii_lowercase()).or_default();
            if game.ended >= at.0 {
                *at = (game.ended, player.model_key());
            }
        }
    }
    let mut players: Vec<PlayerComparisonRow> = by_player
        .into_iter()
        .filter_map(|((key, model), (shape, style, seen_agent))| {
            let (user, fallback_agent, rating) = lookup(&key)?;
            let now = (fallback_agent.as_ref())
                .and_then(SeatAgent::model_key)
                .or_else(|| latest.get(&key).and_then(|(_, m)| m.clone()));
            let rating = rating.filter(|_| now == model);
            let agent = seen_agent.or(fallback_agent.filter(|a| a.model_key() == model));
            let (shape, win_rate) = shape.finish();
            let style = style.finish();
            Some(PlayerComparisonRow {
                user,
                agent,
                rating,
                games: shape.games,
                wins: shape.wins,
                losses: shape.losses,
                ties: shape.ties,
                win_rate,
                three_pile_rate: ratio(shape.three_pile_games, shape.games),
                avg_turns: shape.avg_turns,
                avg_vp_diff: shape.avg_vp_diff,
                detailed_games: style.detailed_games,
                kingdom_bought_per_game: style.kingdom_bought_per_game,
                silver_gold_per_game: style.silver_gold_per_game,
                actions_bought_per_game: style.actions_bought_per_game,
                trashed_per_game: style.trashed_per_game,
                actions_played_per_turn: style.actions_played_per_turn,
                median_actions_played_per_turn: style.median_actions_played_per_turn,
                high_action_rate: style.high_action_rate(),
                action_progress: style.action_progress,
                engine: style.engine,
                economy: style.economy,
                action_trajectories: style.action_trajectories,
                avg_peak_actions_turn: style.avg_peak_actions_turn,
                median_peak_actions_turn: style.median_peak_actions_turn,
                max_peak_actions_turn: style.max_peak_actions_turn,
                avg_first_province_turn: style.avg_first_province_turn,
            })
        })
        .collect();
    players.sort_by(|a, b| {
        b.rating
            .partial_cmp(&a.rating)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.games.cmp(&a.games))
            .then_with(|| a.user.name.cmp(&b.user.name))
            .then_with(|| {
                let model = |p: &PlayerComparisonRow| p.agent.as_ref().and_then(|a| a.model_key());
                model(a).cmp(&model(b))
            })
    });

    GlobalStats {
        usage,
        overview: overview.finish().0,
        playstyle: playstyle.finish(),
        players,
        cards: vec![],
        board_tags,
    }
}

#[derive(Default)]
struct PlayerCardAcc {
    board_games: u32,
    board_score_sum: f64,
    bought_games: u32,
    bought_score_sum: f64,
    bought_sum: u64,
    gained_sum: u64,
    opening_games: u32,
}

/// Computes [`PlayerStats`] for an Arena account (`official == false`) or a dominion.games
/// player name (`official == true`), with field baselines computed strictly from **other**
/// players' seats under the same filters so the player never pulls the baseline toward
/// themselves.
pub fn compute_player(
    name: &str,
    official: bool,
    games: &[PastGame],
    activities: &HashMap<String, GameActivity>,
    query: &StatsQuery,
) -> PlayerStats {
    let matches_player = |p: &PastPlayer| {
        if official {
            p.name.eq_ignore_ascii_case(name)
        } else {
            p.account
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(name))
        }
    };

    let mut effective = query.clone();
    if official {
        effective.venue = Some(Venue::Official);
    }

    let boards: Vec<_> = games
        .iter()
        .filter_map(|g| Board::new(g, &effective.cards))
        .collect();
    let mut player_boards: Vec<_> = boards
        .iter()
        .filter_map(|b| {
            b.game
                .players
                .iter()
                .find(|p| matches_player(p))
                .map(|me| (b, me))
        })
        .collect();
    if effective.vs.is_some() {
        player_boards.retain(|&(b, me)| opponent_of(b.game, me, &effective).is_some());
    }
    let filters = filter_records(&player_boards, &effective, official);
    player_boards.retain(|(b, _)| matches_game(b.game, &effective));
    let board_tags = board_tag_stats(
        player_boards
            .iter()
            .map(|&(b, me)| (b, Some(seat_outcome(&b.game.players, me).1))),
        &effective.tags,
    );

    // Global baseline strictly excluding this player's own seats.
    let mut field_playstyle = PlaystyleAcc::default();
    let mut field_card_bought: HashMap<&str, (u32, u32)> = HashMap::new();
    // Against one opponent, the field is that opponent in those games.
    let field_boards: Vec<(&Board<'_>, Option<&PastPlayer>)> = match effective.vs {
        Some(_) => (player_boards.iter())
            .filter(|(b, _)| b.matches_tags(&effective.tags, None))
            .map(|&(b, me)| (b, opponent_of(b.game, me, &effective)))
            .collect(),
        None => (boards.iter())
            .filter(|b| matches_game(b.game, &effective) && b.matches_tags(&effective.tags, None))
            .map(|b| (b, None))
            .collect(),
    };
    for (board, only) in field_boards {
        let game = board.game;
        let Some(act) = activities.get(&game.id) else {
            continue;
        };
        let other_seats: Vec<(&PastPlayer, &SeatActivity)> = game
            .players
            .iter()
            .filter(|p| match only {
                Some(o) => p.seat == o.seat,
                None => !matches_player(p),
            })
            .filter_map(|p| act.seats.iter().find(|s| s.seat == p.seat).map(|s| (p, s)))
            .collect();
        if other_seats.is_empty() {
            continue;
        }
        field_playstyle.add_game_mark();
        for &(player, seat) in &other_seats {
            field_playstyle.add_seat(game, player, act, seat);
        }
        for (card_name, buyable) in board_entries(game) {
            if !buyable {
                continue;
            }
            let entry = field_card_bought.entry(card_name).or_default();
            for &(_, seat) in &other_seats {
                let (bought, _, _) = seat_card_counts(seat, card_name);
                entry.1 += 1;
                if bought > 0 {
                    entry.0 += 1;
                }
            }
        }
    }

    let mut usage = UsageStats::default();
    let mut overview = ShapeAcc::default();
    let mut playstyle = PlaystyleAcc::default();
    let mut cards: HashMap<&str, PlayerCardAcc> = HashMap::new();

    let mut versus = effective.vs.is_some().then(VersusAcc::default);
    for (board, me) in player_boards
        .into_iter()
        .filter(|(b, _)| b.matches_tags(&effective.tags, None))
    {
        let game = board.game;
        if let Some(v) = versus.as_mut()
            && let Some(opp) = opponent_of(game, me, &effective)
        {
            v.add(game, me, opp, activities.get(&game.id));
        }
        overview.add_player(game, me);
        add_usage(&mut usage, game, Some(me.seat));
        let (_, score) = seat_outcome(&game.players, me);

        if let Some(act) = activities.get(&game.id)
            && let Some(seat) = act.seats.iter().find(|s| s.seat == me.seat)
        {
            playstyle.add_game_mark();
            playstyle.add_seat(game, me, act, seat);
            playstyle.matchups.add(game, act, Some(me.seat));
            for (card_name, buyable) in board_entries(game) {
                if !buyable {
                    continue;
                }
                let (bought, gained, opened) = seat_card_counts(seat, card_name);
                let acc = cards.entry(card_name).or_default();
                acc.board_games += 1;
                acc.board_score_sum += score;
                acc.bought_sum += u64::from(bought);
                acc.gained_sum += u64::from(gained);
                if bought > 0 {
                    acc.bought_games += 1;
                    acc.bought_score_sum += score;
                }
                if opened {
                    acc.opening_games += 1;
                }
            }
        }
    }

    let idx = card_index();
    let mut card_rows: Vec<PlayerCardStat> = cards
        .into_iter()
        .map(|(card, acc)| {
            let meta = idx.card_meta(card);
            let field_bought_rate = field_card_bought.get(card).and_then(|&(b, n)| ratio(b, n));
            PlayerCardStat {
                card: card.to_string(),
                kind: meta.kind,
                set: meta.set,
                cost: meta.cost,
                types: meta.types,
                basic: meta.basic,
                buyable: meta.buyable,
                board_games: acc.board_games,
                bought_games: acc.bought_games,
                bought_rate: ratio(acc.bought_games, acc.board_games).unwrap_or(0.0),
                field_bought_rate,
                avg_bought: mean_u64(acc.bought_sum, acc.board_games).unwrap_or(0.0),
                avg_gained: mean_u64(acc.gained_sum, acc.board_games).unwrap_or(0.0),
                opening_rate: ratio(acc.opening_games, acc.board_games).unwrap_or(0.0),
                win_rate_when_bought: mean(acc.bought_score_sum, acc.bought_games),
                board_win_rate: mean(acc.board_score_sum, acc.board_games),
            }
        })
        .collect();
    card_rows.sort_by(|a, b| {
        b.board_games
            .cmp(&a.board_games)
            .then_with(|| a.card.cmp(&b.card))
    });

    let field = field_playstyle.finish();
    PlayerStats {
        usage,
        name: name.to_string(),
        overview: overview.finish().0,
        playstyle: playstyle.finish(),
        field_playstyle: (field.detailed_games > 0).then_some(field),
        cards: card_rows,
        board_tags,
        filters,
        versus: versus.and_then(VersusAcc::finish),
    }
}

/// Who played a seat, as `Matchup::key` names them: its account, else its name in the game.
fn seat_key(p: &PastPlayer) -> &str {
    p.account.as_deref().unwrap_or(&p.name)
}

/// The seat in `game` other than `me` that `query.vs` (and `vs_model`) names.
fn opponent_of<'a>(
    game: &'a PastGame,
    me: &PastPlayer,
    query: &StatsQuery,
) -> Option<&'a PastPlayer> {
    let vs = query.vs.as_deref()?;
    game.players.iter().find(|p| {
        p.seat != me.seat
            && seat_key(p).eq_ignore_ascii_case(vs)
            && (query.vs_model.as_deref())
                .is_none_or(|m| p.model_key().unwrap_or_default() == m.trim().to_lowercase())
    })
}

/// Decided games by length, the most turns any seat took: each bucket's label and last turn.
const LENGTHS: &[(&str, u32)] = &[
    ("≤ 12 turns", 12),
    ("13–15 turns", 15),
    ("16–18 turns", 18),
    ("19–21 turns", 21),
    ("22+ turns", u32::MAX),
];

const ENDINGS: &[(EndingKind, &str)] = &[
    (EndingKind::Province, "Provinces"),
    (EndingKind::Colony, "Colonies"),
    (EndingKind::ThreePile, "Three piles"),
    (EndingKind::Resign, "Resigned"),
    (EndingKind::Timeout, "Timed out"),
    (EndingKind::Other, "Other"),
];

#[derive(Default)]
struct VersusCardAcc {
    board_games: u32,
    score_sum: f64,
    detailed_games: u32,
    bought_games: u32,
    bought_sum: u64,
    opp_bought_games: u32,
    opp_bought_sum: u64,
    more_copies_games: u32,
    more_copies_mine: u32,
    more_copies_wins: u32,
}

#[derive(Default)]
struct VersusAcc {
    latest: Option<(PastPlayer, PastPlayer)>,
    opponent_usage: UsageStats,
    wins: u32,
    losses: u32,
    ties: u32,
    score_sum: f64,
    rated_games: u32,
    rated_score: f64,
    expected: f64,
    by_length: Vec<VersusBucket>,
    by_ending: Vec<VersusBucket>,
    games: Vec<VersusGame>,
    cards: HashMap<String, VersusCardAcc>,
}

fn tally(bucket: &mut VersusBucket, outcome: VersusOutcome) {
    bucket.games += 1;
    match outcome {
        VersusOutcome::Win => bucket.wins += 1,
        VersusOutcome::Loss => bucket.losses += 1,
        VersusOutcome::Tie => bucket.ties += 1,
    }
}

impl VersusAcc {
    /// Games arrive newest first.
    fn add(
        &mut self,
        game: &PastGame,
        me: &PastPlayer,
        opp: &PastPlayer,
        act: Option<&GameActivity>,
    ) {
        if self.latest.is_none() {
            self.latest = Some((me.clone(), opp.clone()));
            self.by_length = (LENGTHS.iter())
                .map(|&(label, _)| VersusBucket {
                    label: label.into(),
                    ..VersusBucket::default()
                })
                .collect();
        }
        add_usage(&mut self.opponent_usage, game, Some(opp.seat));
        // Between the two of them: ahead, behind or level, whoever else sat.
        let outcome = match me.rank.cmp(&opp.rank) {
            std::cmp::Ordering::Less => VersusOutcome::Win,
            std::cmp::Ordering::Greater => VersusOutcome::Loss,
            std::cmp::Ordering::Equal => VersusOutcome::Tie,
        };
        let score = match outcome {
            VersusOutcome::Win => 1.0,
            VersusOutcome::Loss => 0.0,
            VersusOutcome::Tie => 0.5,
        };
        match outcome {
            VersusOutcome::Win => self.wins += 1,
            VersusOutcome::Loss => self.losses += 1,
            VersusOutcome::Tie => self.ties += 1,
        }
        self.score_sum += score;
        if game.rated
            && game.players.len() == 2
            && let (Some((mine, _)), Some((theirs, _))) = (me.rating, opp.rating)
        {
            self.rated_games += 1;
            self.rated_score += score;
            self.expected += expected_score_2p(mine, theirs);
        }
        let ending = classify_ending(game);
        let turns = game.players.iter().map(|p| p.turns).max().unwrap_or(0);
        if is_decided(ending)
            && let Some(i) = LENGTHS.iter().position(|&(_, last)| turns <= last)
        {
            tally(&mut self.by_length[i], outcome);
        }
        let label = ENDINGS
            .iter()
            .find(|(k, _)| *k == ending)
            .map_or("Other", |(_, l)| l);
        match self.by_ending.iter_mut().find(|b| b.label == label) {
            Some(b) => tally(b, outcome),
            None => {
                let mut b = VersusBucket {
                    label: label.into(),
                    ..VersusBucket::default()
                };
                tally(&mut b, outcome);
                self.by_ending.push(b);
            }
        }
        self.games.push(VersusGame {
            id: game.id.clone(),
            ended: game.ended,
            outcome,
            vp: me.vp,
            opponent_vp: opp.vp,
            turns,
            reason: game.reason.clone(),
            first: me.seat < opp.seat,
            replayable: game.open || game.replayable,
            resigned: me.resigned,
            opponent_resigned: opp.resigned,
            rating: me.rating.map(|(_, after)| after),
            opponent_rating: opp.rating.map(|(_, after)| after),
        });

        let seats = act.map(|a| {
            let find = |seat| a.seats.iter().find(|s| s.seat == seat);
            (find(me.seat), find(opp.seat))
        });
        for (card, buyable) in board_entries(game) {
            if !buyable {
                continue;
            }
            let acc = self.cards.entry(card.to_owned()).or_default();
            acc.board_games += 1;
            acc.score_sum += score;
            let Some((Some(mine), Some(theirs))) = seats else {
                continue;
            };
            let (bought, gained, _) = seat_card_counts(mine, card);
            let (opp_bought, opp_gained, _) = seat_card_counts(theirs, card);
            acc.detailed_games += 1;
            acc.bought_sum += u64::from(bought);
            acc.opp_bought_sum += u64::from(opp_bought);
            acc.bought_games += u32::from(bought > 0);
            acc.opp_bought_games += u32::from(opp_bought > 0);
            if gained != opp_gained {
                acc.more_copies_games += 1;
                if gained > opp_gained {
                    acc.more_copies_mine += 1;
                    acc.more_copies_wins += u32::from(outcome == VersusOutcome::Win);
                }
            }
        }
    }

    fn finish(mut self) -> Option<Versus> {
        let (player, opponent) = self.latest?;
        let games = self.wins + self.losses + self.ties;
        let score = mean(self.score_sum, games);
        self.games.reverse();
        self.by_ending.sort_by_key(|b| {
            ENDINGS
                .iter()
                .position(|(_, l)| *l == b.label)
                .unwrap_or(usize::MAX)
        });
        let idx = card_index();
        let mut cards: Vec<VersusCard> = (self.cards.into_iter())
            .map(|(card, a)| {
                let meta = idx.card_meta(&card);
                let per = |sum: u64| mean_u64(sum, a.detailed_games).unwrap_or(0.0);
                VersusCard {
                    card,
                    kind: meta.kind,
                    set: meta.set,
                    cost: meta.cost,
                    types: meta.types,
                    basic: meta.basic,
                    board_games: a.board_games,
                    score: mean(a.score_sum, a.board_games),
                    detailed_games: a.detailed_games,
                    bought_rate: ratio(a.bought_games, a.detailed_games).unwrap_or(0.0),
                    avg_bought: per(a.bought_sum),
                    opponent_bought_rate: ratio(a.opp_bought_games, a.detailed_games)
                        .unwrap_or(0.0),
                    opponent_avg_bought: per(a.opp_bought_sum),
                    more_copies_games: a.more_copies_games,
                    more_copies_mine: a.more_copies_mine,
                    more_copies_wins: a.more_copies_wins,
                }
            })
            .collect();
        cards.sort_by(|a, b| (b.board_games.cmp(&a.board_games)).then_with(|| a.card.cmp(&b.card)));
        Some(Versus {
            opponent,
            player,
            opponent_usage: self.opponent_usage,
            p_value: binomial_p(self.wins, self.losses),
            interval: score.map(|s| wilson(s, games)),
            rated_games: self.rated_games,
            rated_score: mean(self.rated_score, self.rated_games),
            expected_score: mean(self.expected, self.rated_games),
            by_length: self.by_length,
            by_ending: self.by_ending,
            games: self.games,
            cards,
        })
    }
}

/// Two-sided exact binomial test of `wins` against `losses` at even odds: the chance of a
/// split at least this uneven.
fn binomial_p(wins: u32, losses: u32) -> Option<f64> {
    let n = wins + losses;
    if n == 0 {
        return None;
    }
    let mut ln_fact = vec![0.0f64; n as usize + 1];
    for i in 1..=n as usize {
        ln_fact[i] = ln_fact[i - 1] + (i as f64).ln();
    }
    let ln_half = (n as f64) * 0.5f64.ln();
    let pmf = |k: u32| {
        (ln_fact[n as usize] - ln_fact[k as usize] - ln_fact[(n - k) as usize] + ln_half).exp()
    };
    let observed = pmf(wins) * (1.0 + 1e-9);
    let p: f64 = (0..=n).map(pmf).filter(|&q| q <= observed).sum();
    Some(p.min(1.0))
}

/// 95% Wilson score interval of a rate `p` over `n` trials.
fn wilson(p: f64, n: u32) -> (f64, f64) {
    let n = f64::from(n);
    let z2 = 1.96f64 * 1.96;
    let denom = 1.0 + z2 / n;
    let center = (p + z2 / (2.0 * n)) / denom;
    let half = 1.96 * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt() / denom;
    ((center - half).max(0.0), (center + half).min(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`GlobalStats`] whole, as `Arena::global_stats` puts it together.
    fn compute_global(
        games: &[PastGame],
        activities: &HashMap<String, GameActivity>,
        query: &StatsQuery,
        lookup: impl Fn(&str) -> Option<(UserRef, Option<SeatAgent>, Option<f64>)>,
    ) -> GlobalStats {
        GlobalStats {
            cards: compute_cards(games, activities, query),
            ..compute_summary(games, activities, query, lookup)
        }
    }

    use dominion_agent::{Answer, Table};
    use dominion_engine::GameConfig;
    use dominion_protocol::lobby::{Arranged, UserKind};

    fn base_game(id: &str, reason: &str, emptied: &[&str], players: Vec<PastPlayer>) -> PastGame {
        PastGame {
            flow: None,
            usage: vec![],
            id: id.into(),
            venue: Venue::Arena,
            arranged: Some(Arranged::Table),
            series: None,
            match_game: None,
            official_id: None,
            open: false,
            replayable: false,
            started: 1_000,
            ended: 2_000,
            rated: true,
            pool: None,
            voided: None,
            reason: reason.into(),
            kingdom: vec![
                "Village".into(),
                "Smithy".into(),
                "Chapel".into(),
                "Market".into(),
                "Witch".into(),
                "Moat".into(),
                "Cellar".into(),
                "Workshop".into(),
                "Militia".into(),
                "Mine".into(),
            ],
            landscapes: vec!["Alms".into(), "Way of the Pig".into(), "Museum".into()],
            others: vec![],
            featured: None,
            emptied: emptied.iter().map(|s| (*s).into()).collect(),
            players,
            seed: Some(1),
            version: None,
        }
    }

    fn seat_player(
        seat: u8,
        name: &str,
        vp: i32,
        rank: u32,
        turns: u32,
        resigned: bool,
        rating: Option<(f64, f64)>,
    ) -> PastPlayer {
        PastPlayer {
            seat,
            name: name.into(),
            account: Some(name.into()),
            played_by: PlayedBy::Person,
            vp,
            rank,
            turns,
            resigned,
            rating,
            level: None,
            agent: None,
            model: None,
            held_by: None,
        }
    }

    #[test]
    fn usage_counts_each_matching_game_once_and_only_the_selected_seat() {
        use dominion_protocol::transcript::{SeatUsage, UsageRole, UsageTotals};
        let mut game = base_game(
            "g1",
            "provinces",
            &[],
            vec![
                seat_player(0, "Ada", 10, 1, 5, false, None),
                seat_player(1, "Ben", 1, 2, 5, false, None),
            ],
        );
        let row = |seat, role, output| SeatUsage {
            seat,
            role,
            batching: Default::default(),
            model: "shared".into(),
            totals: UsageTotals {
                output,
                ..Default::default()
            },
        };
        game.usage = vec![
            row(0, UsageRole::Player, 3),
            row(0, UsageRole::Analyst, 7),
            row(1, UsageRole::Player, 20),
        ];
        let mut other = game.clone();
        other.id = "g2".into();
        other.kingdom.clear();
        let mut void = game.clone();
        void.id = "g3".into();
        void.voided = Some(55);
        let mut absent = game.clone();
        absent.id = "g4".into();
        absent.usage.clear();
        let games = [game, other, void, absent];
        let q = StatsQuery {
            cards: vec![BoardTerm::has("Village")],
            ..Default::default()
        };
        let stats = compute_global(&games, &HashMap::new(), &q, |_| None);
        assert_eq!(stats.overview.games, 2);
        assert_eq!(stats.usage.all.games, 1);
        assert_eq!(stats.usage.all.totals.tokens(), 30);
        assert_eq!(stats.usage.models["shared"].games, 2);
        assert_eq!(stats.usage.models["shared"].totals.tokens(), 30);
        let player = compute_player("Ada", false, &games, &HashMap::new(), &q);
        assert_eq!(player.usage.all.games, 1);
        assert_eq!(player.usage.models["shared"].games, 1);
        assert_eq!(player.usage.models["shared"].totals.tokens(), 10);
    }

    #[test]
    fn a_matchup_counts_only_games_against_that_opponent_and_model() {
        let agent = |model: &str| SeatAgent {
            agent: "Astra High".into(),
            model: Some(model.into()),
            ..SeatAgent::default()
        };
        let game = |id: &str, ended: u64, model: &str, ada_wins: bool, turns: u32| {
            let mut astra = seat_player(
                1,
                "Astra High",
                20,
                1 + u32::from(ada_wins),
                turns,
                false,
                None,
            );
            astra.played_by = PlayedBy::Agent(agent(model));
            astra.rating = Some((1600.0, 1590.0));
            let mut ada = seat_player(0, "Ada", 30, 2 - u32::from(ada_wins), turns, false, None);
            ada.rating = Some((1600.0, 1610.0));
            let mut g = base_game(id, "provinces", &[], vec![ada, astra]);
            g.ended = ended;
            g
        };
        let mut other = game("g9", 9_000, "gpt-6.3-astra", true, 10);
        other.players[1].name = "Ben".into();
        other.players[1].account = Some("Ben".into());
        // Newest first, as the history gives them.
        let games = [
            other,
            game("g4", 4_000, "gpt-6.2-astra", true, 30),
            game("g3", 3_000, "gpt-6.3-astra", false, 20),
            game("g2", 2_000, "gpt-6.3-astra", true, 14),
            game("g1", 1_000, "gpt-6.3-astra", true, 10),
        ];
        let q = StatsQuery {
            vs: Some("astra high".into()),
            vs_model: Some("gpt-6.3-astra".into()),
            ..Default::default()
        };
        let stats = compute_player("Ada", false, &games, &HashMap::new(), &q);
        assert_eq!((stats.overview.wins, stats.overview.losses), (2, 1));
        let v = stats.versus.expect("a matchup");
        assert_eq!(v.opponent.name, "Astra High");
        let ids: Vec<_> = v.games.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["g1", "g2", "g3"]);
        let lengths: Vec<_> = (v.by_length.iter()).map(|b| (b.wins, b.losses)).collect();
        assert_eq!(lengths, [(1, 0), (1, 0), (0, 0), (0, 1), (0, 0)]);
        assert_eq!(v.rated_games, 3);
        assert_eq!(v.expected_score, Some(0.5));
        assert_eq!(v.p_value, Some(1.0));
        let village = v.cards.iter().find(|c| c.card == "Village").unwrap();
        assert_eq!(village.board_games, 3);
        assert_eq!(stats.filters.venue(None).unwrap().games, 3);
    }

    #[test]
    fn binomial_p_is_two_sided() {
        assert_eq!(binomial_p(0, 0), None);
        assert!((binomial_p(5, 0).unwrap() - 0.0625).abs() < 1e-12);
        assert!((binomial_p(38, 28).unwrap() - 0.2678).abs() < 1e-3);
    }

    #[test]
    fn an_agent_account_moved_to_another_model_is_compared_once_per_model() {
        let agent = |model: &str| SeatAgent {
            agent: "Astra High".into(),
            model: Some(model.into()),
            ..SeatAgent::default()
        };
        let game = |id: &str, model: &str, astra_rank: u32| {
            let mut astra = seat_player(1, "Astra High", 0, astra_rank, 10, false, None);
            astra.played_by = PlayedBy::Agent(agent(model));
            let ada = seat_player(0, "Ada", 0, 3 - astra_rank, 10, false, None);
            base_game(id, "provinces", &[], vec![ada, astra])
        };
        let games = [
            game("g1", "gpt-6.2-astra", 1),
            game("g2", "gpt-6.2-astra", 2),
            game("g3", "gpt-6-astra", 1),
        ];
        let lookup = |k: &str| {
            let astra = k == "astra high";
            Some((
                UserRef {
                    name: if astra { "Astra High" } else { "Ada" }.into(),
                    kind: if astra {
                        UserKind::Bot
                    } else {
                        UserKind::Registered
                    },
                    rating: Some(1500),
                    pools: vec![],
                    owner: None,
                    avatar: None,
                },
                astra.then(|| agent("gpt-6.2-astra")),
                Some(1500.0),
            ))
        };
        let recordings = [("g1", 6), ("g2", 10), ("g3", 1)]
            .into_iter()
            .map(|(id, peak)| {
                (
                    id.to_string(),
                    GameActivity {
                        watchable: true,
                        seats: vec![SeatActivity {
                            seat: 1,
                            actions_by_turn: vec![0, 0, 1, 1, 1, peak],
                            ..Default::default()
                        }],
                    },
                )
            })
            .collect();
        let global = compute_global(&games, &recordings, &StatsQuery::default(), lookup);
        let mut astra: Vec<_> = (global.players.iter())
            .filter(|p| p.user.name == "Astra High")
            .map(|p| {
                let model = p.agent.as_ref().and_then(|a| a.model.clone());
                (
                    model.unwrap(),
                    p.games,
                    p.wins,
                    p.rating,
                    p.action_progress[5].median,
                    p.high_action_rate,
                )
            })
            .collect();
        astra.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            astra,
            [
                ("gpt-6-astra".to_string(), 1, 1, None, 1., Some(0.)),
                (
                    "gpt-6.2-astra".to_string(),
                    2,
                    1,
                    Some(1500.0),
                    8.,
                    Some(1.)
                ),
            ]
        );
        let ada = global
            .players
            .iter()
            .find(|p| p.user.name == "Ada")
            .unwrap();
        assert_eq!((ada.games, ada.rating), (3, Some(1500.0)));

        // Not offered now: its rating goes with the model of its latest game.
        let mut games = games;
        games[2].ended = 3_000;
        let unoffered = |k: &str| {
            lookup(k).map(|(user, agent, rating)| {
                let agent = agent.map(|a| SeatAgent { model: None, ..a });
                (user, agent, rating)
            })
        };
        let global = compute_global(&games, &HashMap::new(), &StatsQuery::default(), unoffered);
        let rated: Vec<_> = (global.players.iter())
            .filter(|p| p.user.name == "Astra High" && p.rating.is_some())
            .filter_map(|p| p.agent.as_ref().and_then(|a| a.model.clone()))
            .collect();
        assert_eq!(rated, ["gpt-6-astra"]);
    }

    fn approx(a: Option<f64>, expected: f64) {
        let actual = a.expect("expected Some(f64)");
        assert!(
            (actual - expected).abs() < 1e-6,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn board_tag_heuristics_avoid_trashing_and_curser_false_positives() {
        // True deck trashers.
        for c in [
            Card::Chapel,
            Card::Remodel,
            Card::Moneylender,
            Card::Sentry,
            Card::Steward,
            Card::JunkDealer,
            Card::Masquerade,
            Card::Forge,
            Card::Donate,
            Card::Expand,
            Card::Salvager,
            Card::Upgrade,
            Card::Mine,
            Card::Apprentice,
            Card::Bishop,
            Card::Lookout,
            Card::TradingPost,
        ] {
            assert!(card_has_trashing(c), "{} should be tagged as trashing", c);
        }
        // Cards that merely mention "trash" without trashing the player's own deck.
        for c in [
            Card::Fortress,
            Card::Cultist,
            Card::Catacombs,
            Card::MarketSquare,
            Card::Feodum,
            Card::OvergrownEstate,
            Card::HuntingGrounds,
            Card::Lurker,
            Card::Knights,
            Card::Bandit,
            Card::Thief,
            Card::Swindler,
            Card::Saboteur,
            Card::Feast,
            Card::MiningVillage,
            Card::Embargo,
        ] {
            assert!(
                !card_has_trashing(c),
                "{} should NOT be tagged as trashing",
                c
            );
        }
        // True cursers vs self-curse cards.
        for c in [
            Card::Witch,
            Card::SeaHag,
            Card::Familiar,
            Card::Mountebank,
            Card::SwampHag,
            Card::IllGottenGains,
        ] {
            assert!(card_has_curser(c), "{} should be tagged as curser", c);
        }
        for c in [Card::CursedGold, Card::CursedVillage, Card::DefiledShrine] {
            assert!(!card_has_curser(c), "{} should NOT be tagged as curser", c);
        }
    }

    #[test]
    fn extract_captures_buys_gains_plays_and_credits_trashing_only_on_own_turn() {
        let mut cfg = GameConfig::new(
            2,
            vec![
                Card::Village,
                Card::Smithy,
                Card::Chapel,
                Card::Market,
                Card::Cellar,
                Card::Moat,
                Card::Workshop,
                Card::Militia,
                Card::Mine,
                Card::Festival,
            ],
            42,
        );
        cfg.turn_limit = Some(6);
        let mut table = Table::new("test", cfg, vec!["Ada".into(), "Bob".into()]).unwrap();

        for _ in 0..5_000 {
            if table.is_over() {
                break;
            }
            let Some(seat) = table.deciding() else {
                break;
            };
            let view = table.view(seat);
            let d = view.decision.unwrap();
            let preferred = [
                "Play Village",
                "Play Market",
                "Play Festival",
                "Play Smithy",
                "Play Copper",
                "Play Silver",
                "Buy Province",
                "Buy Duchy",
                "Buy Market",
                "Buy Village",
                "Buy Chapel",
                "Buy Silver",
            ];
            let pick = preferred
                .iter()
                .find_map(|label| {
                    d.options
                        .iter()
                        .find(|o| o.label.eq_ignore_ascii_case(label))
                        .map(|o| vec![o.index])
                })
                .unwrap_or_else(|| {
                    let min = d.min.unwrap_or(1).max(1) as usize;
                    d.options.iter().take(min).map(|o| o.index).collect()
                });
            table.answer(seat, &Answer::indices(&d.id, pick)).unwrap();
        }
        assert!(table.is_over());

        let mut act = extract(table.game());
        let recorded = table.rerecorded().unwrap();
        let supply = table
            .game()
            .piles()
            .iter()
            .filter(|p| p.in_supply)
            .map(|p| p.card.name())
            .collect();
        flow::enrich(&mut act, recorded.unwritten(), &supply);
        assert_eq!(act.seats.len(), 2);
        for s in &act.seats {
            assert!(!s.bought.is_empty(), "seat {} should have buys", s.seat);
            assert!(
                !s.opening.is_empty(),
                "seat {} should have opening buys",
                s.seat
            );
            assert!(s.final_deck > 0);
            let total_bought: u32 = s.bought.values().sum();
            let total_gained: u32 = s.gained.values().sum();
            assert!(total_gained >= total_bought);
            assert_eq!(s.output.len(), s.actions_by_turn.len());
            assert!(s.output[0].coins.is_some_and(|n| (2..=5).contains(&n)));
            assert_eq!(
                s.output.iter().filter_map(|t| t.purchased).sum::<u32>(),
                total_bought
            );
            assert_eq!(
                s.output.iter().filter_map(|t| t.supply_gains).sum::<u32>(),
                total_gained
            );
            assert_eq!(
                s.output.iter().filter_map(|t| t.net).sum::<i32>(),
                s.final_deck as i32 - 10
            );
            assert_eq!(s.score(), table.game().score(PlayerId(s.seat)));
            assert_eq!(s.alt_vp(), 0);
        }
    }

    #[test]
    fn alt_vp_boards_split_bounded_from_unbounded_scoring() {
        let board = |id: &str, kingdom: &[&str], landscapes: &[&str], players| {
            let mut g = base_game(id, "provinces-gone", &["Province"], players);
            g.kingdom = kingdom.iter().map(|&k| k.into()).collect();
            g.landscapes = landscapes.iter().map(|&l| l.into()).collect();
            g
        };
        let alt_tags = |kingdom: &[&str], landscapes: &[&str]| -> Vec<&str> {
            board_tags_of(&board("g", kingdom, landscapes, vec![]))
                .into_iter()
                .filter(|t| t.starts_with("alt-vp"))
                .collect()
        };
        let bounded = ["alt-vp", "alt-vp-bounded"];
        assert!(alt_tags(&["Village"], &["Wall", "Bandit Fort"]).is_empty());
        assert_eq!(alt_tags(&["Castles"], &[]), bounded);
        assert_eq!(alt_tags(&["Shepherd"], &[]), bounded);
        assert_eq!(alt_tags(&["Village"], &["Basilica"]), bounded);
        assert_eq!(
            alt_tags(&["Village"], &["Wedding"]),
            ["alt-vp", "alt-vp-unbounded"]
        );
        assert_eq!(
            alt_tags(&["Gardens", "Monument"], &[]),
            ["alt-vp", "alt-vp-bounded", "alt-vp-unbounded"]
        );

        let seat = |seat, tokens, scored: &[(&str, i32)]| SeatActivity {
            seat,
            vp_tokens: tokens,
            scored: scored.iter().map(|&(c, vp)| (c.into(), vp)).collect(),
            ..SeatActivity::default()
        };
        let gardens = board(
            "g1",
            &["Gardens"],
            &[],
            vec![
                seat_player(0, "Ada", 19, 1, 10, false, None),
                seat_player(1, "Ben", 18, 2, 10, false, None),
            ],
        );
        let monument = board(
            "g2",
            &["Gardens", "Monument"],
            &[],
            vec![
                seat_player(0, "Ada", 14, 1, 10, false, None),
                seat_player(1, "Ben", 13, 2, 10, false, None),
            ],
        );
        let activities = HashMap::from([
            (
                "g1".to_string(),
                GameActivity {
                    watchable: true,
                    seats: vec![
                        seat(0, 3, &[("Province", 12), ("Gardens", 4)]),
                        seat(1, 0, &[("Province", 18)]),
                    ],
                },
            ),
            (
                "g2".to_string(),
                GameActivity {
                    watchable: true,
                    seats: vec![
                        seat(0, 5, &[("Estate", 3), ("Province", 6)]),
                        seat(1, 2, &[("Province", 12), ("Curse", -1)]),
                    ],
                },
            ),
        ]);
        let games = [gardens, monument];
        let stats = compute_global(&games, &activities, &StatsQuery::default(), |_| None);
        let b = &stats.playstyle.alt_vp.bounded;
        assert_eq!(b.seat_games, 2);
        approx(b.alt_vp_per_game, 3.5);
        approx(b.alt_vp_share, 7.0 / 37.0);
        approx(b.scoring_rate, 0.5);
        assert_eq!(b.leader_games, 1);
        approx(b.leader_win_rate, 1.0);
        let u = &stats.playstyle.alt_vp.unbounded;
        assert_eq!(u.seat_games, 2);
        approx(u.alt_vp_per_game, 3.5);
        approx(u.vp_tokens_per_game, 3.5);
        approx(u.alt_vp_share, 7.0 / 27.0);
        approx(u.scoring_rate, 1.0);
        assert_eq!(u.leader_games, 1);

        let ben = compute_player("Ben", false, &games, &activities, &StatsQuery::default());
        approx(ben.playstyle.alt_vp.bounded.alt_vp_per_game, 0.0);
        approx(ben.playstyle.alt_vp.unbounded.alt_vp_per_game, 2.0);
        assert_eq!(ben.playstyle.alt_vp.unbounded.leader_games, 0);
        let field = ben.field_playstyle.unwrap();
        approx(field.alt_vp.bounded.alt_vp_per_game, 7.0);
    }

    #[test]
    fn player_filter_records_vary_one_filter_and_keep_the_others() {
        let g1 = base_game(
            "g1",
            "provinces-gone",
            &["Province"],
            vec![
                seat_player(0, "Ada", 40, 1, 15, false, None),
                seat_player(1, "Bob", 30, 2, 15, false, None),
            ],
        );
        let mut g2 = base_game(
            "g2",
            "provinces-gone",
            &["Province"],
            vec![
                seat_player(0, "Ada", 20, 2, 15, false, None),
                seat_player(1, "Bob", 30, 1, 15, false, None),
            ],
        );
        g2.kingdom[4] = "Festival".into();
        g2.rated = false;
        let mut g3 = base_game(
            "g3",
            "provinces-gone",
            &["Province"],
            vec![
                seat_player(0, "Ada", 40, 1, 15, false, None),
                seat_player(1, "Bob", 30, 2, 15, false, None),
                seat_player(2, "Cara", 20, 3, 15, false, None),
            ],
        );
        g3.venue = Venue::Official;
        let games = vec![g1, g2, g3];
        let query = StatsQuery {
            players: Some(2),
            tags: vec![BoardTerm::has("curser")],
            ..StatsQuery::default()
        };
        let ada = compute_player("Ada", false, &games, &HashMap::new(), &query);
        let f = &ada.filters;

        assert_eq!(f.all_boards.games, 2);
        approx(f.all_boards.win_rate, 0.5);
        let curser = ada.board_tags.iter().find(|t| t.id == "curser").unwrap();
        assert_eq!(curser.games, 1);
        approx(curser.win_rate, 1.0);
        let any_count = f.players(None).unwrap();
        assert_eq!(any_count.games, 2);
        approx(any_count.win_rate, 1.0);
        assert_eq!(f.players(Some(3)).unwrap().games, 1);
        assert_eq!(f.rated.games, 1);
        let official = f.venue(Some(Venue::Official)).unwrap();
        assert_eq!(official.games, 0);
        assert_eq!(official.win_rate, None);
        assert_eq!(ada.overview.games, 1);
    }

    #[test]
    fn combined_board_filters_scope_buy_data_tag_counts_and_player_records() {
        let mut arena = base_game(
            "arena",
            "provinces-gone",
            &["Province"],
            vec![
                seat_player(0, "Ada", 40, 1, 15, false, None),
                seat_player(1, "Bob", 30, 2, 15, false, None),
            ],
        );
        arena.kingdom[4] = "Festival".into();
        let variant = |id: &str| PastGame {
            id: id.into(),
            ..arena.clone()
        };
        let mut official = variant("official");
        official.venue = Venue::Official;
        let mut curser = variant("curser");
        curser.kingdom[4] = "Witch".into();
        curser.players[0].rank = 2;
        curser.players[1].rank = 1;
        let mut no_landscapes = variant("no_landscapes");
        no_landscapes.landscapes.clear();
        let mut no_chapel = variant("no_chapel");
        no_chapel.kingdom[2] = "Remodel".into();
        let mut colony = variant("colony");
        colony.others.push("Colony".into());
        let missing = variant("missing");
        let games = [
            arena,
            official,
            missing,
            curser,
            no_landscapes,
            no_chapel,
            colony,
        ];
        let activities = games
            .iter()
            .filter(|g| g.venue == Venue::Arena && g.id != "missing")
            .map(|g| {
                (
                    g.id.clone(),
                    GameActivity {
                        watchable: true,
                        seats: vec![
                            SeatActivity::default(),
                            SeatActivity {
                                seat: 1,
                                ..Default::default()
                            },
                        ],
                    },
                )
            })
            .collect();

        let query = StatsQuery {
            tags: vec![BoardTerm::has("Landscapes"), BoardTerm::lacks("curser")],
            cards: vec![BoardTerm::has("chapel"), BoardTerm::lacks("Colony")],
            ..StatsQuery::default()
        };
        let global = compute_global(&games, &activities, &query, |_| None);
        assert_eq!(global.overview.games, 3);
        assert_eq!(global.playstyle.detailed_games, 1);
        let chapel = global.cards.iter().find(|c| c.card == "Chapel").unwrap();
        assert_eq!((chapel.board_games, chapel.detailed_board_games), (3, 1));
        let ada = compute_player("Ada", false, &games, &activities, &query);
        assert_eq!(ada.overview.games, 3);
        assert_eq!(ada.playstyle.detailed_games, 1);
        assert_eq!(ada.field_playstyle.unwrap().detailed_games, 1);
        assert_eq!(ada.filters.all_boards.games, 5);
        assert_eq!(ada.filters.venue(Some(Venue::Official)).unwrap().games, 1);
        for tags in [&global.board_tags, &ada.board_tags] {
            let count = |id| tags.iter().find(|t| t.id == id).unwrap().games;
            assert_eq!(count("curser"), 1);
            assert_eq!(count("landscapes"), 3);
            assert_eq!(count("colonies"), 0);
        }
        let curser = ada.board_tags.iter().find(|t| t.id == "curser").unwrap();
        approx(curser.win_rate, 0.0);
        let query = StatsQuery {
            venue: Some(Venue::Official),
            ..query
        };
        let official = compute_global(&games, &activities, &query, |_| None);
        assert_eq!(official.overview.games, 1);
        assert_eq!(official.playstyle.detailed_games, 0);
    }

    #[test]
    fn stats_query_accepts_encoded_lists_and_legacy_names() {
        let parse = |params: &str| {
            let uri = format!("/api/stats?{params}").parse().unwrap();
            axum::extract::Query::<StatsQuery>::try_from_uri(&uri)
                .unwrap()
                .0
        };
        let q = parse("tags=trashing%2C!curser&cards=Village%20Green%2C%21Witch");
        assert_eq!(
            q.tags,
            [BoardTerm::has("trashing"), BoardTerm::lacks("curser")]
        );
        assert_eq!(
            q.cards,
            [BoardTerm::has("Village Green"), BoardTerm::lacks("Witch")]
        );
        assert_eq!(
            parse("boardTag=curser&withCard=Chapel"),
            parse("tags=curser&cards=Chapel")
        );
    }

    #[test]
    fn global_and_player_stats_handle_ways_split_piles_ties_turn_limit_and_field_exclusion() {
        // Game 1: Ada (1600) beats Bob (1400) by 3-pile, 36-30 (close), 14 turns.
        // Uses Knights split pile (emptied as "Dame Anna"), Way of the Pig, and passive Museum.
        let mut g1 = base_game(
            "g1",
            "piles-empty",
            &["Village", "Dame Anna", "Estate"],
            vec![
                seat_player(0, "Ada", 36, 1, 14, false, Some((1600.0, 1605.0))),
                seat_player(1, "Bob", 30, 2, 14, false, Some((1400.0, 1395.0))),
            ],
        );
        g1.kingdom[1] = "Knights".into();
        let a1 = GameActivity {
            watchable: true,
            seats: vec![
                SeatActivity {
                    seat: 0,
                    bought: BTreeMap::from([
                        ("Village".into(), 6),
                        ("Dame Anna".into(), 2),
                        ("Chapel".into(), 1),
                        ("Province".into(), 5),
                        ("Alms".into(), 1),
                    ]),
                    gained: BTreeMap::from([
                        ("Village".into(), 6),
                        ("Dame Anna".into(), 2),
                        ("Chapel".into(), 1),
                        ("Province".into(), 5),
                    ]),
                    opening: vec!["Chapel".into(), "Village".into()],
                    ways_used: 3,
                    ways_used_by: BTreeMap::from([("Way of the Pig".into(), 3)]),
                    trashed: 7,
                    trashed_junk: 7,
                    final_deck: 18,
                    shuffles: 6,
                    actions_played: 42,
                    peak_actions_turn: 6,
                    peak_buys_turn: 3,
                    multi_buy_turns: 4,
                    megaturns: 1,
                    first_province_turn: Some(9),
                    ..SeatActivity::default()
                },
                SeatActivity {
                    seat: 1,
                    bought: BTreeMap::from([
                        ("Silver".into(), 4),
                        ("Gold".into(), 2),
                        ("Province".into(), 3),
                        ("Duchy".into(), 2),
                    ]),
                    gained: BTreeMap::from([
                        ("Silver".into(), 4),
                        ("Gold".into(), 2),
                        ("Province".into(), 3),
                        ("Duchy".into(), 2),
                    ]),
                    opening: vec!["Silver".into()],
                    final_deck: 23,
                    actions_played: 14,
                    first_province_turn: Some(10),
                    first_duchy_turn: Some(12),
                    ..SeatActivity::default()
                },
            ],
        };

        // Game 2: 3-player game where Ada and Bob tie for 1st (rank 1 each), Cara is 3rd.
        let g2 = base_game(
            "g2",
            "provinces-gone",
            &["Province"],
            vec![
                seat_player(0, "Ada", 30, 1, 16, false, None),
                seat_player(1, "Bob", 30, 1, 16, false, None),
                seat_player(2, "Cara", 18, 3, 16, false, None),
            ],
        );

        // Game 3: Turn-limit ending -> must NOT count as decided_games!
        let g3 = base_game(
            "g3",
            "turn-limit",
            &[],
            vec![
                seat_player(0, "Ada", 3, 1, 4, false, None),
                seat_player(1, "Bob", 3, 1, 4, false, None),
            ],
        );

        // Game 4: Voided -> excluded completely.
        let mut g4 = g1.clone();
        g4.id = "g4".into();
        g4.voided = Some(9999);

        let games = vec![g1, g2, g3, g4];
        let activities = HashMap::from([("g1".into(), a1)]);

        let lookup = |k: &str| {
            let name = match k {
                "ada" => "Ada",
                "bob" => "Bob",
                _ => "Cara",
            };
            Some((
                UserRef {
                    name: name.into(),
                    kind: UserKind::Registered,
                    rating: Some(1500),
                    pools: vec![],
                    owner: None,
                    avatar: None,
                },
                None,
                Some(1500.0),
            ))
        };

        let global = compute_global(&games, &activities, &StatsQuery::default(), lookup);
        assert_eq!(global.overview.games, 3);
        // Only g1 (3-pile) and g2 (provinces-gone) are decided; g3 (turn-limit) is NOT!
        assert_eq!(global.overview.decided_games, 2);
        assert_eq!(global.overview.three_pile_games, 1);
        assert_eq!(global.overview.province_endings, 1);
        assert_eq!(global.overview.other_endings, 1);
        approx(global.overview.avg_turns, 15.0);

        // Knights split pile emptied as "Dame Anna" counts as emptied AND bought!
        let knights = global.cards.iter().find(|c| c.card == "Knights").unwrap();
        assert_eq!(knights.emptied_games, 1);
        approx(knights.bought_seat_rate, 0.5);
        approx(knights.avg_bought, 1.0);
        // Rating-adjusted lift for Knights: Ada (1600) beat Bob (1400), expected ~0.7597, lift ~+0.2403.
        assert_eq!(knights.rating_lift_games, 1);
        assert!(knights.rating_lift_when_bought.unwrap() > 0.2);

        // Way of the Pig tracks real usage (1 of 2 seats used it 3 times).
        let pig = global
            .cards
            .iter()
            .find(|c| c.card == "Way of the Pig")
            .unwrap();
        assert!(pig.buyable);
        approx(pig.bought_seat_rate, 0.5);
        approx(pig.avg_bought, 1.5);
        approx(pig.win_rate_when_bought, 1.0);

        // Passive landmark Museum has buyable == false and None for buy stats.
        let museum = global.cards.iter().find(|c| c.card == "Museum").unwrap();
        assert!(!museum.buyable);
        assert_eq!(museum.bought_seat_rate, None);
        assert_eq!(museum.win_rate_when_bought, None);

        // 3p tie counts as a Tie (0.5 win credit) for both Ada and Bob!
        let ada_row = global
            .players
            .iter()
            .find(|p| p.user.name == "Ada")
            .unwrap();
        assert_eq!(ada_row.wins, 1);
        assert_eq!(ada_row.ties, 2); // g2 3p tie + g3 2p tie
        assert_eq!(ada_row.losses, 0);
        approx(Some(ada_row.win_rate), 2.0 / 3.0);

        // Player stats for Ada: field baseline MUST exclude Ada's own seat (only Bob's seat in g1!).
        let ada = compute_player("Ada", false, &games, &activities, &StatsQuery::default());
        approx(ada.playstyle.kingdom_bought_per_game, 9.0); // 6 Village + 2 Dame Anna + 1 Chapel
        approx(
            ada.field_playstyle
                .as_ref()
                .unwrap()
                .kingdom_bought_per_game,
            0.0, // Bob bought 0 kingdom cards in g1!
        );
        let ada_village = ada.cards.iter().find(|c| c.card == "Village").unwrap();
        approx(Some(ada_village.bought_rate), 1.0);
        approx(ada_village.field_bought_rate, 0.0); // Bob didn't buy Village!
    }
    #[test]
    fn history_matches_the_selected_seat_and_board() {
        let mut g = base_game(
            "g",
            "provinces-gone",
            &["Province"],
            vec![
                seat_player(1, "Ada", 30, 1, 11, false, None),
                seat_player(0, "Bob", 28, 2, 11, false, None),
            ],
        );
        let act = GameActivity {
            watchable: true,
            seats: vec![
                SeatActivity {
                    seat: 0,
                    actions_by_turn: vec![0, 6, 7, 9],
                    ..Default::default()
                },
                SeatActivity {
                    seat: 1,
                    actions_by_turn: vec![0, 1, 0],
                    ..Default::default()
                },
            ],
        };
        let mut hidden = act.clone();
        hidden.watchable = false;
        assert!(flow::summarize(&g, Some(&hidden)).seats.is_empty());
        g.flow = Some(flow::summarize(&g, Some(&act)));
        for key in ["close", "asymmetric", "engine-punished", "low"] {
            assert!(flow::matches(&g, Some(key), Some("Ada"), None, None));
        }
        assert!(!flow::matches(
            &g,
            Some("repeated-highs"),
            Some("Ada"),
            None,
            None
        ));
        assert!(flow::matches(
            &g,
            Some("repeated-highs"),
            Some("Bob"),
            None,
            None
        ));
        assert!(!flow::matches(
            &g,
            Some("low"),
            Some("Ada"),
            None,
            Some(&StatsQuery {
                players: Some(3),
                ..Default::default()
            })
        ));
    }

    #[test]
    fn observed_turns_include_extra_and_final_turns_but_exclude_off_turn_plays() {
        let old: SeatActivity = serde_json::from_str(r#"{"seat":0,"actionsPlayed":4}"#).unwrap();
        assert!(old.actions_by_turn.is_empty());
        let turn = |player, turn| LogEvent::TurnStart {
            player: PlayerId(player),
            turn,
            number: 1,
            extra: (turn == 2).then_some(Card::Outpost),
        };
        let play = |player, card| LogEvent::Played {
            player: PlayerId(player),
            card,
        };
        let act = extract_log(
            vec![
                SeatActivity::default(),
                SeatActivity {
                    seat: 1,
                    ..Default::default()
                },
            ],
            &[
                turn(0, 1),
                play(0, Card::Copper),
                turn(1, 1),
                play(0, Card::Village),
                LogEvent::Gained {
                    player: PlayerId(0),
                    card: Card::Curse,
                    to: dominion_engine::Dest::Discard,
                },
                turn(0, 2),
                LogEvent::Gained {
                    player: PlayerId(0),
                    card: Card::Province,
                    to: dominion_engine::Dest::Discard,
                },
                play(0, Card::ThroneRoom),
                play(0, Card::Smithy),
                play(0, Card::Smithy),
            ],
        );
        assert_eq!(act.seats[0].off_turn_gains, 1);
        assert_eq!(act.seats[0].output[1].gained, ["Province"]);
        assert_eq!(act.seats[0].output[1].vp, 6);
        assert_eq!(act.seats[0].actions_played, 4);
        assert_eq!(act.seats[0].actions_by_turn, [0, 3]);
        assert_eq!(act.seats[1].actions_by_turn, [0]);
        assert_eq!(act.seats[0].peak_actions_turn, 3);
        let game = base_game(
            "g",
            "provinces-gone",
            &["Province"],
            vec![
                seat_player(0, "Ada", 1, 1, 1, false, None),
                seat_player(1, "Bob", 0, 2, 1, false, None),
            ],
        );
        let stats = compute_player(
            "Ada",
            false,
            &[game],
            &HashMap::from([("g".into(), act)]),
            &StatsQuery::default(),
        );
        approx(stats.playstyle.actions_played_per_turn, 1.5);
        approx(stats.playstyle.median_actions_played_per_turn, 1.5);
        assert_eq!(
            stats
                .playstyle
                .action_progress
                .iter()
                .map(|p| p.index)
                .collect::<Vec<_>>(),
            [3, 6]
        );
        assert_eq!(
            stats.field_playstyle.unwrap().max_peak_actions_turn,
            Some(0)
        );
    }

    #[test]
    fn progress_weights_seats_equally_and_matchups_count_each_game_once() {
        use dominion_protocol::stats::ActionPattern::*;
        let mut games = vec![];
        let mut acts = HashMap::new();
        for (i, (a, b)) in [
            (vec![0, 0, 0, 0, 0, 6], vec![0; 6]),
            (vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 64], vec![0; 6]),
            (vec![0, 0, 0, 0, 6, 2], vec![0, 0, 6, 0, 0, 0]),
            (vec![], vec![0; 6]),
        ]
        .into_iter()
        .enumerate()
        {
            let id = i.to_string();
            let mut game = base_game(
                &id,
                "provinces-gone",
                &["Province"],
                vec![
                    seat_player(0, "Ada", 4, 1, 6, false, None),
                    seat_player(1, "Bob", 4, if i == 1 { 1 } else { 2 }, 6, false, None),
                ],
            );
            game.open = i == 1;
            games.push(game);
            acts.insert(
                id,
                GameActivity {
                    watchable: true,
                    seats: vec![
                        SeatActivity {
                            seat: 1,
                            actions_by_turn: b,
                            first_province_turn: Some(5),
                            ..Default::default()
                        },
                        SeatActivity {
                            seat: 0,
                            actions_by_turn: a,
                            first_province_turn: Some(5),
                            ..Default::default()
                        },
                    ],
                },
            );
        }
        let q = StatsQuery::default();
        let stats = compute_player("Ada", false, &games, &acts, &q);
        let p = &stats.playstyle;
        let last = &p.action_progress[5];
        assert_eq!((last.n, last.q1, last.median, last.q3), (3, 4., 6., 20.));
        assert!(p.action_turns.is_empty());
        approx(p.median_actions_played_per_turn, 0.);
        approx(p.median_peak_actions_turn, 6.);
        approx(p.avg_peak_actions_turn, 76. / 3.);
        assert!((p.engine.peak_p90 - 52.4).abs() < 1e-9);
        assert_eq!(p.engine.sustained, 0);
        assert_eq!(p.max_peak_actions_turn, Some(64));
        approx(p.high_action_rate(), 1.);
        assert_eq!(p.greening_timing.before, 2);
        assert_eq!(p.greening_timing.same_turn, 1);
        assert_eq!(p.greening_timing.total(), 3);
        let field = stats.field_playstyle.unwrap();
        approx(field.high_action_rate(), 0.25);
        assert_eq!(field.greening_timing.never_reached_six, 3);
        assert_eq!(field.greening_timing.after, 1);
        assert_eq!(field.action_progress[0].n, 4);
        let surge = p
            .action_trajectories
            .iter()
            .find(|r| r.pattern == LateSurge)
            .unwrap();
        assert_eq!(surge.games, 3);
        let ex = surge.example.as_ref().unwrap();
        assert_eq!(ex.actions.last(), Some(&64));
        assert_eq!(ex.first_province_turn, Some(5));
        assert_eq!(ex.replay.as_deref(), Some("1"));
        let asym = &p.action_matchups[1];
        assert_eq!((asym.pattern, asym.games), (Asymmetric, 2));
        approx(asym.win_rate, 0.75);
        assert_eq!(asym.roles[0].games, 2);
        assert_eq!(asym.roles[1].games, 0);
        let global = compute_global(&games, &acts, &q, |_| None);
        let rows = &global.playstyle.action_matchups;
        assert_eq!(rows.iter().map(|r| r.games).sum::<u32>(), 3);
        assert_eq!(rows[1].win_rate, None);
        approx(rows[1].roles[1].win_rate, 0.25);
        assert_eq!(rows[3].roles[0].pattern, Earlier);
        approx(rows[3].roles[0].win_rate, 0.);
        approx(p.action_matchups[3].roles[1].win_rate, 1.);
    }
}
