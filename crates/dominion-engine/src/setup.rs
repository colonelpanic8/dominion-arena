//! Game configuration and setup.

use crate::cards::{self, Ext};
use crate::chance::{Among, Site};
use crate::event::Event;
use crate::game::{CardDeck, Pile, Player, Turn, Zone};
use crate::{
    Card, CardId, Game, Kind, Note, PileId, PileKind, PileStructure, PlayerId, Set, Types,
};
use rand::SeedableRng;
use rand::seq::{IndexedRandom, SliceRandom};
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::ops::RangeInclusive;
use thiserror::Error;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameConfig {
    pub players: u8,
    /// Kingdom piles, each named by its card, top card (split piles) or randomizer
    /// (Knights, Castles, Augurs, ...). Usually 10.
    pub kingdom: Vec<Card>,
    /// Events, Landmarks, Projects, Ways, Traits and other landscapes in the game. An Ally
    /// or Prophecy is added automatically when the kingdom needs one and none is given; a
    /// game has one of each at most.
    pub landscapes: Vec<Card>,
    pub seed: u64,
    /// End the game once this many turns have been taken in total.
    pub turn_limit: Option<u32>,
    /// Use Platinum and Colony. `None` follows the usual rule (a random Kingdom card is
    /// from Prosperity).
    pub colonies: Option<bool>,
    /// Use Shelters instead of starting Estates. `None` follows the usual rule (a random
    /// Kingdom card is from Dark Ages).
    pub shelters: Option<bool>,
    /// Choices setup otherwise makes at random, by the card that makes them: the unused
    /// Kingdom card Young Witch (its Bane), Ferryman, Way of the Mouse, Riverboat and
    /// Approaching Army add; the Black Market deck (top first); Druid's three Boons; and
    /// the Kingdom pile Obelisk or each Trait goes on. Any card the rules allow can be
    /// configured, including the removed cards a random choice never adds. The Ally and
    /// Prophecy are chosen by listing them in `landscapes`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub setup_choices: BTreeMap<Card, Vec<Card>>,
    /// Kingdom piles and landscapes nothing adds to the game at random: not the choices
    /// above, the Ally or Prophecy, or Divine Wind's new kingdom.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<Card>,
    /// The pool the kingdom was dealt around ([`DealRules::featured`]), kept with the game.
    /// Setup only checks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub featured: Option<FeaturedPool>,
    /// Every player's starting deck in the order they draw it, instead of a shuffled one:
    /// their first hand, then their second. It is all the cards they start with, whatever
    /// Shelters, Heirlooms and the like make those. Later shuffles stay random.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening: Option<Vec<Card>>,
}

impl GameConfig {
    pub fn new(players: u8, kingdom: Vec<Card>, seed: u64) -> GameConfig {
        GameConfig {
            players,
            kingdom,
            landscapes: vec![],
            seed,
            turn_limit: None,
            colonies: None,
            shelters: None,
            setup_choices: BTreeMap::new(),
            excluded: vec![],
            featured: None,
            opening: None,
        }
    }

    /// This config with everything setup would decide at random decided as its seed has it:
    /// Platinum and Colony, Shelters, the Ally or Prophecy and every setup choice. Under
    /// another seed it makes the same game, shuffled differently.
    pub fn settled(&self) -> Result<GameConfig, SetupError> {
        let game = build_with(self.clone(), Some(crate::chance::Chance::default()))?;
        let chance = game.chance.expect("the chance it was built with");
        let mut config = game.config;
        config.colonies = Some(chance.colonies);
        config.shelters = Some(chance.shelters);
        for (site, cards) in chance.drawn {
            match site {
                Site::Choice(by) if !cards.is_empty() => {
                    config.setup_choices.insert(by, cards);
                }
                Site::Ally | Site::Prophecy => config.landscapes.extend(cards),
                _ => {}
            }
        }
        Ok(config)
    }

    /// Deals a random kingdom from `sets`: 10 Kingdom piles plus up to two landscapes,
    /// dealt from one shuffled stack of randomizers, as in the rulebook.
    pub fn random(players: u8, sets: &[Set], seed: u64) -> GameConfig {
        GameConfig::deal(
            players,
            &DealRules {
                sets: sets.to_vec(),
                ..DealRules::default()
            },
            seed,
        )
    }

    /// Deals a kingdom by `rules`: the piles and landscapes they require, then those of the
    /// featured pool, then one shuffled stack of randomizers from `rules.sets` fills the
    /// rest up to 10 Kingdom piles, a landscape going to a free slot that takes its kind as
    /// it comes up.
    pub fn deal(players: u8, rules: &DealRules, seed: u64) -> GameConfig {
        let mut rng = ChaCha8Rng::seed_from_u64(seed ^ 0x9e37_79b9_7f4a_7c15);
        let mut stack: Vec<Card> = Card::ALL
            .iter()
            .copied()
            .filter(|c| {
                (rules.sets.contains(&c.set()) || rules.from_sets.contains(&c.set()))
                    && (!c.def().removed || rules.removed_from.contains(&c.set()))
                    && !c.def().unimplemented
            })
            .filter(|c| c.def().kingdom || SLOT_KINDS.contains(&c.kind()))
            .collect();
        stack.shuffle(&mut rng);
        let mut config = GameConfig::new(players, rules.kingdom.clone(), seed);
        config.landscapes = rules.landscapes.clone();
        let free = |c: &Card, config: &GameConfig| {
            !rules.banned.contains(c)
                && !config.kingdom.contains(c)
                && !config.landscapes.contains(c)
        };
        for &set in &rules.from_sets {
            if let Some(&card) = stack
                .iter()
                .find(|c| c.def().kingdom && c.set() == set && free(c, &config))
            {
                config.kingdom.push(card);
            }
        }
        let slots = rules.slots.as_deref().unwrap_or(&DEFAULT_SLOTS);
        let mut dealt: Vec<Card> = vec![];
        if let Some(featured) = &rules.featured {
            config.featured = Some(featured.clone());
            let mut pool = featured.cards.clone();
            pool.shuffle(&mut rng);
            let mut piles = usize::from(featured.kingdom);
            let mut landscapes = featured.landscapes;
            for card in pool {
                if !free(&card, &config) || dealt.contains(&card) {
                    continue;
                }
                if card.def().kingdom {
                    if piles > 0 && config.kingdom.len() < KINGDOM_PILES {
                        config.kingdom.push(card);
                        piles -= 1;
                    }
                } else if landscapes > 0 {
                    dealt.push(card);
                    if assign(&dealt, slots, false) {
                        landscapes -= 1;
                    } else {
                        dealt.pop();
                    }
                }
            }
        }
        for card in stack {
            let full = config.kingdom.len() >= KINGDOM_PILES;
            if full && assign(&dealt, slots, true) {
                break;
            }
            if !rules.sets.contains(&card.set()) || !free(&card, &config) || dealt.contains(&card) {
                continue;
            }
            if card.def().kingdom {
                if !full {
                    config.kingdom.push(card);
                }
            } else {
                dealt.push(card);
                if !assign(&dealt, slots, false) {
                    dealt.pop();
                }
            }
        }
        config.landscapes.extend(dealt);
        config
    }
}

/// Kingdom piles in a dealt kingdom.
pub const KINGDOM_PILES: usize = 10;

/// The landscapes a slot can be dealt.
pub const SLOT_KINDS: [Kind; 5] = [
    Kind::Event,
    Kind::Landmark,
    Kind::Project,
    Kind::Way,
    Kind::Trait,
];

/// A slot's `kinds` taking every landscape a slot can.
pub const ANY_SLOT_KIND: u8 = (1 << SLOT_KINDS.len()) - 1;

/// The rulebook's two slots: any landscape, then any but a Way; either may stay empty.
/// Together: up to two landscapes, at most one of them a Way.
pub const DEFAULT_SLOTS: [LandscapeSlot; 2] = [
    LandscapeSlot {
        kinds: ANY_SLOT_KIND,
        optional: true,
    },
    LandscapeSlot {
        kinds: ANY_SLOT_KIND & !(1 << 3),
        optional: true,
    },
];

/// Cards a dealt kingdom features: up to `kingdom` of its Kingdom piles and `landscapes`
/// of its landscapes (in slots that take them) are dealt from the pool, besides the
/// required ones, before the rest is dealt as usual.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeaturedPool {
    /// Kingdom piles (by card, top card or randomizer) and landscapes a slot can take.
    pub cards: Vec<Card>,
    pub kingdom: u8,
    pub landscapes: u8,
    /// The preset it was made from, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
}

impl FeaturedPool {
    pub const KINGDOM: u8 = 3;
    pub const LANDSCAPES: u8 = 1;

    /// A pool of `cards` dealing the default counts.
    pub fn new(cards: Vec<Card>) -> FeaturedPool {
        FeaturedPool {
            cards,
            kingdom: Self::KINGDOM,
            landscapes: Self::LANDSCAPES,
            preset: None,
        }
    }

    /// The cards of `set` a pool can hold, but for those removed in second editions.
    pub fn of_set(set: Set) -> impl Iterator<Item = Card> {
        Card::in_set(set).filter(|&c| FeaturedPool::takes(c) && !c.def().removed)
    }

    /// Whether a pool can hold `card`: an implemented Kingdom pile, or a landscape a slot
    /// can be dealt.
    pub fn takes(card: Card) -> bool {
        !card.def().unimplemented && (card.def().kingdom || SLOT_KINDS.contains(&card.kind()))
    }

    /// Refuses a pool no kingdom can be dealt around. The deal checks the landscapes
    /// against its slots.
    pub fn check(&self) -> Result<(), SetupError> {
        if self.cards.is_empty() {
            return Err(SetupError::EmptyPool);
        }
        if usize::from(self.kingdom) > KINGDOM_PILES {
            return Err(SetupError::FeaturedPiles(self.kingdom));
        }
        for (i, &card) in self.cards.iter().enumerate() {
            if card.def().unimplemented {
                return Err(SetupError::Unimplemented(card));
            }
            if !FeaturedPool::takes(card) {
                return Err(SetupError::NotFeaturable(card));
            }
            if self.cards[..i].contains(&card) {
                return Err(SetupError::Duplicate(card));
            }
        }
        Ok(())
    }
}

/// What a kingdom is dealt from and must contain.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DealRules {
    /// Sets the random piles and landscapes come from.
    pub sets: Vec<Set>,
    /// Kingdom piles the kingdom must have.
    pub kingdom: Vec<Card>,
    /// One random Kingdom pile from each of these sets, whether or not it is in `sets`.
    pub from_sets: Vec<Set>,
    /// Those of `sets` and `from_sets` whose cards removed in second editions are dealt too.
    #[serde(default)]
    pub removed_from: Vec<Set>,
    /// Landscapes the game must have, besides the slots.
    pub landscapes: Vec<Card>,
    /// Slots for random landscapes; `None` is [`DEFAULT_SLOTS`].
    pub slots: Option<Vec<LandscapeSlot>>,
    /// Never dealt at random.
    pub banned: Vec<Card>,
    /// Cards some of the kingdom is dealt from first.
    #[serde(default)]
    pub featured: Option<FeaturedPool>,
}

/// A place for one random landscape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandscapeSlot {
    /// Bit `i` set: it takes `SLOT_KINDS[i]`.
    pub kinds: u8,
    /// It may stay empty; otherwise the deal goes on until it is filled.
    pub optional: bool,
}

impl LandscapeSlot {
    pub fn takes(&self, kind: Kind) -> bool {
        SLOT_KINDS
            .iter()
            .position(|&k| k == kind)
            .is_some_and(|i| self.kinds & (1 << i) != 0)
    }
}

/// Whether `cards` go to different slots that take them, leaving no slot that must be
/// filled empty when `fill` is set.
fn assign(cards: &[Card], slots: &[LandscapeSlot], fill: bool) -> bool {
    fn go(cards: &[Card], slots: &[LandscapeSlot], used: &mut Vec<bool>, fill: bool) -> bool {
        let Some((first, rest)) = cards.split_first() else {
            return !fill || slots.iter().zip(used.iter()).all(|(s, &u)| u || s.optional);
        };
        for i in 0..slots.len() {
            if !used[i] && slots[i].takes(first.kind()) {
                used[i] = true;
                if go(rest, slots, used, fill) {
                    return true;
                }
                used[i] = false;
            }
        }
        false
    }
    go(cards, slots, &mut vec![false; slots.len()], fill)
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SetupError {
    #[error("Dominion supports 2 to 6 players, got {0}")]
    PlayerCount(u8),
    #[error("{0} is not a Kingdom pile")]
    NotKingdom(Card),
    #[error("{0} is not implemented and can't be in a game")]
    Unimplemented(Card),
    #[error("{0} is not a landscape")]
    NotLandscape(Card),
    #[error("{0} appears more than once")]
    Duplicate(Card),
    #[error("a game has one Ally and one Prophecy at most, got {0} and {1}")]
    OnlyOne(Card, Card),
    #[error("{choice} is not a legal setup choice for {by}")]
    InvalidChoice { by: Card, choice: Card },
    #[error("wrong number of setup choices for {0}")]
    ChoiceCount(Card),
    #[error("a setup choice is given for {0}, which makes none in this game")]
    UnusedChoice(Card),
    #[error("a game has at most {MAX_PILES} piles, Supply and non-Supply")]
    TooManyPiles,
    #[error("the opening must be the {} cards each player starts with: {}", .0.len(), names(.0))]
    Opening(Vec<Card>),
    #[error("a featured pool names at least one card")]
    EmptyPool,
    #[error(
        "{0} can't be featured: a pool holds Kingdom piles, Events, Landmarks, Projects, Ways \
         and Traits"
    )]
    NotFeaturable(Card),
    #[error(
        "a kingdom has {KINGDOM_PILES} Kingdom piles, too few to deal {0} from a featured pool"
    )]
    FeaturedPiles(u8),
}

fn names(cards: &[Card]) -> String {
    let names: Vec<&str> = cards.iter().map(|c| c.name()).collect();
    names.join(", ")
}

/// The most piles setup makes: what joins mid-game (Divine Wind's new Kingdom piles and
/// the piles they need) must still fit in a [`PileId`].
pub(crate) const MAX_PILES: usize = 128;

/// Number of copies a Victory pile starts with.
pub(crate) fn victory_pile_size(players: usize) -> usize {
    if players == 2 { 8 } else { 12 }
}

/// Number of copies the Province pile starts with.
pub(crate) fn province_pile_size(players: usize) -> usize {
    match players {
        2 => 8,
        3 | 4 => 12,
        5 => 15,
        _ => 18,
    }
}

/// Builds the starting position without running anything.
pub(crate) fn build(config: GameConfig) -> Result<Game, SetupError> {
    build_with(config, None)
}

/// Like [`build`], keeping what `chance` keeps of chance from the start.
pub(crate) fn build_with(
    config: GameConfig,
    chance: Option<crate::chance::Chance>,
) -> Result<Game, SetupError> {
    let n = config.players;
    if !(2..=6).contains(&n) {
        return Err(SetupError::PlayerCount(n));
    }
    if let Some(featured) = &config.featured {
        featured.check()?;
    }
    for (i, card) in config.kingdom.iter().enumerate() {
        if card.def().unimplemented {
            return Err(SetupError::Unimplemented(*card));
        }
        if !card.def().kingdom {
            return Err(SetupError::NotKingdom(*card));
        }
        if config.kingdom[..i].contains(card) {
            return Err(SetupError::Duplicate(*card));
        }
    }
    for (i, card) in config.landscapes.iter().enumerate() {
        if !card.kind().is_landscape() {
            return Err(SetupError::NotLandscape(*card));
        }
        if card.def().unimplemented {
            return Err(SetupError::Unimplemented(*card));
        }
        if config.landscapes[..i].contains(card) {
            return Err(SetupError::Duplicate(*card));
        }
        let kind = card.kind();
        if matches!(kind, Kind::Ally | Kind::Prophecy)
            && let Some(other) = config.landscapes[..i].iter().find(|l| l.kind() == kind)
        {
            return Err(SetupError::OnlyOne(*other, *card));
        }
    }

    let mut rng = ChaCha8Rng::seed_from_u64(config.seed);
    let colonies = config.colonies.unwrap_or_else(|| {
        config
            .kingdom
            .choose(&mut rng)
            .is_some_and(|c| c.set() == Set::Prosperity)
    });
    let shelters = config.shelters.unwrap_or_else(|| {
        config
            .kingdom
            .choose(&mut rng)
            .is_some_and(|c| c.set() == Set::DarkAges)
    });

    let mut g = Game {
        rng,
        cards: vec![],
        zones: vec![],
        masks: BTreeMap::new(),
        players: vec![
            Player {
                journey_face_up: true,
                ..Player::default()
            };
            n as usize
        ],
        piles: vec![],
        trash: vec![],
        turn: Turn::new(PlayerId(0)),
        landscapes: config.landscapes.clone(),
        boons: CardDeck::default(),
        hexes: CardDeck::default(),
        artifacts: vec![],
        prophecy: None,
        trade_route_mat: 0,
        lasting: vec![],
        next_lasting: 0,
        extra_turns: VecDeque::new(),
        ending: None,
        final_round: VecDeque::new(),
        gains: vec![],
        last_gain: None,
        trashing: vec![],
        plays: vec![],
        leaving: vec![],
        last_shuffle: vec![],
        shuffle_placed: vec![],
        holds: vec![],
        moved: vec![],
        clock: 0,
        last_put: Default::default(),
        emptied_depth: 0,
        quiet_turns: 0,
        chose_nothing: vec![],
        ext: Ext::default(),
        coins_as_cards: None,
        stack: vec![],
        pending: None,
        log: vec![],
        scribe: Default::default(),
        outcome: None,
        trace: None,
        journal: None,
        verb: None,
        chance: chance.map(|c| {
            Box::new(crate::chance::Chance {
                colonies,
                shelters,
                ..c
            })
        }),
        config,
    };

    let n = n as usize;
    let victory = victory_pile_size(n);
    let provinces = province_pile_size(n);
    // Five and six players use two sets of base Treasures.
    let sets = if n > 4 { 2 } else { 1 };
    let mut basics = vec![
        (Card::Copper, 60 * sets - 7 * n),
        (Card::Silver, 40 * sets),
        (Card::Gold, 30 * sets),
    ];
    if colonies {
        basics.push((Card::Platinum, 12));
    }
    basics.extend([
        (Card::Estate, victory),
        (Card::Duchy, victory),
        (Card::Province, provinces),
    ]);
    if colonies {
        basics.push((Card::Colony, victory));
    }
    basics.push((Card::Curse, 10 * (n - 1)));
    for (card, size) in basics {
        add_pile(&mut g, card, size, true);
    }
    for card in g.config.kingdom.clone() {
        if g.piles.len() >= MAX_PILES {
            return Err(SetupError::TooManyPiles);
        }
        add_kingdom_pile(&mut g, card);
    }

    let s = complete(&mut g, Mark::default());
    if let Some(err) = s.error {
        return Err(err);
    }
    if g.piles.len() > MAX_PILES {
        return Err(SetupError::TooManyPiles);
    }
    if let Some(&by) = g
        .config
        .setup_choices
        .keys()
        .find(|by| !s.made.contains(by))
    {
        return Err(SetupError::UnusedChoice(by));
    }

    let estates = if shelters {
        vec![Card::Hovel, Card::Necropolis, Card::OvergrownEstate]
    } else {
        vec![Card::Estate; 3]
    };
    let mut coppers_dealt = 0;
    for p in 0..n {
        let p = PlayerId(p as u8);
        let mut deck = vec![Card::Copper; 7];
        deck.extend(estates.iter().copied());
        cards::modify_starting_deck(&g, p, &mut deck);
        coppers_dealt += deck.iter().filter(|&&c| c == Card::Copper).count();
        for card in deck {
            g.create(card, Zone::Deck(p));
        }
        let mut cards = std::mem::take(&mut g.players[p.index()].deck);
        g.shuffle_for(Site::Deck(p), &mut cards);
        if let Some(opening) = g.config.opening.as_deref().filter(|_| !g.given_chance()) {
            cards = in_order(&g, &cards, opening)?;
        }
        g.players[p.index()].deck = cards;
        for _ in 0..g.hand_size() {
            let top = g.players[p.index()].deck.pop().expect("a starting hand");
            g.zones[top.index()] = Zone::Hand(p);
            g.players[p.index()].hand.push(top);
        }
    }
    // Starting Coppers something replaced (Heirlooms, Inherited) stay in the pile.
    if let Some(copper) = g.supply_pile(Card::Copper) {
        for _ in coppers_dealt..7 * n {
            g.create(Card::Copper, Zone::Pile(copper));
        }
        g.piles[copper.index()].structure = Some(PileStructure::new(
            PileKind::Stacked,
            &vec![Card::Copper; g.pile(copper).cards.len()],
        ));
    }
    Ok(g)
}

/// The starting deck `cards` (listed bottom first, as decks are kept) so that it is drawn
/// in `opening`'s order.
fn in_order(g: &Game, cards: &[CardId], opening: &[Card]) -> Result<Vec<CardId>, SetupError> {
    let mut left = cards.to_vec();
    let mut deck = Vec::with_capacity(left.len());
    for &card in opening.iter().rev() {
        match left.iter().position(|&c| g.printed(c) == card) {
            Some(i) => deck.push(left.remove(i)),
            None => return Err(SetupError::Opening(sorted(g, cards))),
        }
    }
    if left.is_empty() {
        Ok(deck)
    } else {
        Err(SetupError::Opening(sorted(g, cards)))
    }
}

fn sorted(g: &Game, cards: &[CardId]) -> Vec<Card> {
    let mut cards: Vec<Card> = cards.iter().map(|&c| g.printed(c)).collect();
    cards.sort_by_key(|c| c.name());
    cards
}

/// Where the cards, piles, landscapes and Artifacts in the game ended at some point, so
/// that setup can tell what joined since.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Mark {
    cards: usize,
    piles: usize,
    landscapes: usize,
    artifacts: usize,
}

pub(crate) fn mark(g: &Game) -> Mark {
    Mark {
        cards: g.cards.len(),
        piles: g.piles.len(),
        landscapes: g.landscapes.len(),
        artifacts: g.artifacts.len(),
    }
}

/// Setup in progress: what joined the game, and the configured choices made.
#[derive(Debug, Default)]
pub(crate) struct Setup {
    joined: Vec<Card>,
    made: Vec<Card>,
    error: Option<SetupError>,
}

impl Setup {
    /// Whether a copy of `card` (or the landscape `card`) joined the game in this setup.
    pub(crate) fn joined(&self, card: Card) -> bool {
        self.joined.contains(&card)
    }

    /// The cards and landscapes that joined the game in this setup.
    pub(crate) fn joined_cards(&self) -> &[Card] {
        &self.joined
    }

    /// The choice `by` makes among `candidates`, every card the rules allow: the configured
    /// one, or a random one.
    pub(crate) fn choose(&mut self, g: &mut Game, by: Card, candidates: Vec<Card>) -> Option<Card> {
        self.choose_n(g, by, candidates, 1..=1).pop()
    }

    /// Like [`Setup::choose_n`], with only the candidates `random` accepts chosen at random.
    pub(crate) fn choose_or_random(
        &mut self,
        g: &mut Game,
        by: Card,
        candidates: Vec<Card>,
        n: RangeInclusive<usize>,
        random: impl Fn(Card) -> bool,
    ) -> Vec<Card> {
        let free: Vec<Card> = (candidates.iter().copied())
            .filter(|&c| random(c) && !never_free(g, c))
            .collect();
        let from = Among {
            pool: (free.iter().copied())
                .filter(|&c| !never_at_random(g, c))
                .collect(),
            legal: free.clone(),
            free,
        };
        self.pick(g, by, &candidates, from, n)
    }

    /// Like [`Setup::choose`], with a random choice made among the candidates `prefer`
    /// accepts, or among all of them when none of those is free.
    pub(crate) fn choose_preferring(
        &mut self,
        g: &mut Game,
        by: Card,
        candidates: Vec<Card>,
        prefer: impl Fn(Card) -> bool,
    ) -> Option<Card> {
        let among = |barred: &dyn Fn(Card) -> bool| {
            let open = candidates.iter().copied().filter(|&c| !barred(c));
            let (preferred, rest): (Vec<Card>, Vec<Card>) = open.partition(|&c| prefer(c));
            match preferred.is_empty() {
                true => rest,
                false => preferred,
            }
        };
        let from = Among {
            pool: among(&|c| never_at_random(g, c)),
            free: among(&|c| never_free(g, c)),
            legal: (candidates.iter().copied())
                .filter(|&c| !never_free(g, c))
                .collect(),
        };
        self.pick(g, by, &candidates, from, 1..=1).pop()
    }

    /// Rejects the configured choice `choice` of `by`, which breaks a rule between choices.
    pub(crate) fn reject(&mut self, by: Card, choice: Card) {
        self.error
            .get_or_insert(SetupError::InvalidChoice { by, choice });
    }

    /// The different cards `by` chooses among `candidates`: the configured ones (as many as
    /// `n` allows), or as many as possible up to `n.end()` at random.
    pub(crate) fn choose_n(
        &mut self,
        g: &mut Game,
        by: Card,
        candidates: Vec<Card>,
        n: RangeInclusive<usize>,
    ) -> Vec<Card> {
        self.choose_or_random(g, by, candidates, n, |_| true)
    }

    /// The configured choice of `by` if it is among `legal`, or random cards from `from`.
    fn pick(
        &mut self,
        g: &mut Game,
        by: Card,
        legal: &[Card],
        from: Among,
        n: RangeInclusive<usize>,
    ) -> Vec<Card> {
        self.made.push(by);
        if let Some(chosen) = g.config.setup_choices.get(&by).cloned() {
            let err = if let Some(&c) = chosen.iter().find(|c| c.def().unimplemented) {
                Some(SetupError::Unimplemented(c))
            } else if n.contains(&chosen.len()) {
                chosen
                    .iter()
                    .enumerate()
                    .find(|&(i, c)| !legal.contains(c) || chosen[..i].contains(c))
                    .map(|(_, &choice)| SetupError::InvalidChoice { by, choice })
            } else {
                Some(SetupError::ChoiceCount(by))
            };
            match err {
                None => return chosen,
                Some(err) => {
                    self.error.get_or_insert(err);
                }
            }
        }
        if g.chose_nothing.contains(&by) {
            return vec![];
        }
        let (mut pool, most) = (from.pool.clone(), *n.end());
        let some = !from.free.is_empty();
        // Exclusions can leave too few only of what isn't in the game yet.
        let least = match from.legal.iter().any(|&c| excludable(g, c)) {
            true => 0,
            false => most.min(from.free.len()),
        };
        let chosen = g.chance_among(Site::Choice(by), from, least..=most, move |g| {
            g.rng_shuffle(&mut pool);
            pool.truncate(most);
            pool
        });
        if some && chosen.is_empty() {
            g.chose_nothing.push(by);
        }
        chosen
    }
}

/// Whether the game's config keeps `card`, or the pile it is from, from being added at
/// random.
pub(crate) fn excluded(g: &Game, card: Card) -> bool {
    let home = card.def().pile.unwrap_or(card);
    g.config.excluded.iter().any(|&c| c == card || c == home)
}

/// Whether a config could keep `card` from being added at random: a Kingdom card or
/// landscape whose pile isn't in the game.
fn excludable(g: &Game, card: Card) -> bool {
    let home = card.def().pile.unwrap_or(card);
    g.home_pile(card).is_none() && (home.def().kingdom || card.kind().is_landscape())
}

/// Those of `cards` the config doesn't exclude, or all of them when it excludes every one.
pub(crate) fn preferred(g: &Game, cards: Vec<Card>) -> Vec<Card> {
    match cards.iter().all(|&c| excluded(g, c)) {
        true => cards,
        false => cards.into_iter().filter(|&c| !excluded(g, c)).collect(),
    }
}

/// Whether a random choice may not add `card`: it adds no card removed in a second edition
/// (as no random kingdom has one) and none the config excludes, and a card configured for
/// another choice isn't free for it.
fn never_at_random(g: &Game, card: Card) -> bool {
    never_free(g, card) || g.home_pile(card).is_none() && excluded(g, card)
}

/// Whether a random choice couldn't add `card` even if the config excluded nothing.
fn never_free(g: &Game, card: Card) -> bool {
    g.home_pile(card).is_none()
        && (card.def().removed
            || g.config
                .setup_choices
                .values()
                .flatten()
                .any(|&r| r == card))
}

/// Completes setup for whatever joined the game since `since` (everything, at the start):
/// runs every set's `ensure` until nothing changes, then their `setup` once.
pub(crate) fn complete(g: &mut Game, since: Mark) -> Setup {
    let footprint = |g: &Game| {
        (
            g.cards.len(),
            g.piles.len(),
            g.landscapes.len(),
            g.artifacts.len(),
            g.boons.draw.len(),
            g.hexes.draw.len(),
            g.prophecy.is_some(),
        )
    };
    let notes = cards::notes(g);
    let mut s = Setup::default();
    for pass in 0.. {
        assert!(pass < 32, "setup does not settle");
        let before = footprint(g);
        cards::ensure(g, &mut s);
        if footprint(g) == before {
            break;
        }
    }
    let mut joined: Vec<Card> = g.cards[since.cards..]
        .iter()
        .chain(&g.landscapes[since.landscapes..])
        .copied()
        .collect();
    joined.sort();
    joined.dedup();
    s.joined = joined;
    let logging = g.logging();
    if logging {
        log_joined(g, since, &notes);
    }
    cards::setup(g, &mut s);
    if logging {
        g.sync_log(None);
    }
    s
}

/// Logs what joined the game during play, before what its setup gives: the new piles,
/// landscapes and Artifacts, cards setup put elsewhere, and the public state it made.
fn log_joined(g: &mut Game, since: Mark, notes: &[Note]) {
    for i in since.piles..g.piles.len() {
        let pile = &g.piles[i];
        // A holder no one sees as a pile (Riverboat's card) is told by its note.
        if !pile.removed {
            let (count, supply) = (pile.cards.len(), pile.in_supply);
            g.emit(Event::PileAdded {
                pile: PileId(i as u8),
                count,
                supply,
            });
        }
    }
    let added: Vec<Card> = g.landscapes[since.landscapes..]
        .iter()
        .copied()
        .chain(g.artifacts[since.artifacts..].iter().map(|&(c, _)| c))
        .collect();
    for card in added {
        g.emit(Event::Added { card, to: None });
    }
    for i in since.cards..g.cards.len() {
        let id = CardId(i as u32);
        match g.zone(id) {
            Zone::Pile(p) if p.index() >= since.piles => {}
            zone if g.is_public(id) => g.emit(Event::Added {
                card: g.cards[i],
                to: Some(zone),
            }),
            _ => {}
        }
    }
    for note in cards::notes(g) {
        if !notes.contains(&note) {
            g.emit(Event::Noted { note });
        }
    }
}

/// Whether a card matching `pred` is in the game, anywhere, or a landscape matches it.
pub(crate) fn in_game(g: &Game, pred: impl Fn(Card) -> bool) -> bool {
    g.cards.iter().chain(&g.landscapes).any(|&c| pred(c))
}

/// Whether neither a copy of the Kingdom card `card` nor its pile is in the game.
pub(crate) fn unused(g: &Game, card: Card) -> bool {
    let home = |c: Card| c.def().pile.unwrap_or(c);
    let name = home(card);
    !g.piles.iter().any(|p| p.card == name) && !g.cards.iter().any(|&c| home(c) == name)
}

/// Adds the Kingdom pile named `card` to the Supply.
pub(crate) fn add_kingdom_pile(g: &mut Game, card: Card) -> PileId {
    let id = PileId(g.piles.len().try_into().expect("setup bounds the piles"));
    if !cards::build_kingdom_pile(g, card) {
        let size = if card.is(Types::VICTORY) {
            victory_pile_size(g.num_players())
        } else {
            10
        };
        add_pile(g, card, size, true);
    }
    id
}

/// Adds a pile of `size` copies of `card`.
pub(crate) fn add_pile(g: &mut Game, card: Card, size: usize, in_supply: bool) -> PileId {
    let structure = PileStructure::new(PileKind::Stacked, &vec![card; size]);
    add_pile_of(g, card, &vec![card; size], in_supply, Some(structure))
}

/// Adds a pile named `name` holding `cards`, listed top first.
pub(crate) fn add_mixed_pile(g: &mut Game, name: Card, cards: &[Card], in_supply: bool) -> PileId {
    add_pile_of(g, name, cards, in_supply, None)
}

/// The pile has its recipe before its cards come into the game.
fn add_pile_of(
    g: &mut Game,
    name: Card,
    cards: &[Card],
    in_supply: bool,
    structure: Option<PileStructure>,
) -> PileId {
    let mut pile = Pile::new(name, in_supply);
    pile.structure = structure;
    let id = g.add_pile(pile);
    for &card in cards.iter().rev() {
        g.create(card, Zone::Pile(id));
    }
    id
}

/// Adds a known stack, listed top first, and records its public setup recipe.
pub(crate) fn add_stacked_pile(
    g: &mut Game,
    name: Card,
    cards: &[Card],
    in_supply: bool,
) -> PileId {
    let structure = PileStructure::new(PileKind::Stacked, cards);
    add_pile_of(g, name, cards, in_supply, Some(structure))
}

pub(crate) fn add_rotating_pile(
    g: &mut Game,
    name: Card,
    cards: &[Card],
    in_supply: bool,
) -> PileId {
    let structure = PileStructure::new(PileKind::Rotating, cards);
    add_pile_of(g, name, cards, in_supply, Some(structure))
}

/// Shuffles a public pool, optionally taking only a random sample of it.
pub(crate) fn add_shuffled_pile(
    g: &mut Game,
    name: Card,
    mut pool: Vec<Card>,
    size: usize,
    in_supply: bool,
) -> PileId {
    let mut structure = PileStructure::new(PileKind::Shuffled, &pool);
    structure.sample_size = (size < pool.len()).then_some(size as u32);
    let want = size.min(pool.len());
    let drawing = pool.clone();
    let fits = |out: &[Card]| {
        let mut left = drawing.clone();
        out.len() == want
            && out.iter().all(|c| match left.iter().position(|l| l == c) {
                Some(i) => {
                    left.remove(i);
                    true
                }
                None => false,
            })
    };
    let pool = g.chance_of(Site::Pile(name), fits, drawing.clone(), move |g| {
        g.rng_shuffle(&mut pool);
        pool.truncate(want);
        pool
    });
    add_pile_of(g, name, &pool, in_supply, Some(structure))
}
