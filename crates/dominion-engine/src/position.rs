//! Building a mid-game [`Game`] from an observed position.
//!
//! Used to reconstruct a playable rules-engine state at a phase-level turn decision
//! (Action, Buy, or Night) from an external view such as `dominion/agent-view@2`.
//!
//! Callers sampling many determinizations of the same position should build a
//! [`PositionTemplate`] once (running `setup::build` once) and call
//! [`PositionTemplate::instantiate`] per sample. [`Game::from_position`] is a single-shot
//! convenience wrapper.

use crate::cards;
use crate::frame::{Frame, Input};
use crate::game::{CardDeck, ExtraLimit, ExtraTurn, Mark, Mat, Phase, Token, Until, Zone};
use crate::setup;
use crate::{
    Card, CardId, DecisionKind, Game, GameConfig, Kind, PileId, PileKind, PileStructure, PlayerId,
    SetupError, Types,
};
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PositionError {
    #[error("setup failed: {0}")]
    Setup(#[from] SetupError),
    #[error("only Action, Buy, and Night phase decisions can be reconstructed (got {0:?})")]
    UnsupportedPhase(Phase),
    #[error("player count mismatch: config has {config}, position has {position}")]
    PlayerCount { config: u8, position: usize },
    #[error("invalid turn player {0}")]
    InvalidPlayer(PlayerId),
    #[error("unknown pile {card} (in_supply={in_supply})")]
    UnknownPile { card: Card, in_supply: bool },
    #[error("unsupported lasting effect {0}")]
    UnsupportedLasting(Card),
    #[error("untracked set-aside cards for {0}")]
    UntrackedSetAside(PlayerId),
    #[error("reconstructed game did not stop at the expected {expected:?} decision for {player}")]
    DecisionMismatch { expected: Phase, player: PlayerId },
}

/// One Supply or non-Supply pile's observed count, visible top card, and tokens.
///
/// The remaining card stack is reconstructed directly from `setup::build`'s canonical pile
/// and [`PileStructure`] rather than requiring callers to hardcode pile recipes.
#[derive(Clone, Debug)]
pub struct PilePosition {
    pub card: Card,
    pub in_supply: bool,
    pub count: usize,
    /// Visible top card when known and different from `card` (or always `Some`).
    pub top: Option<Card>,
    pub vp_tokens: i32,
    pub debt_tokens: i32,
    pub embargo: u32,
    pub trade_route: bool,
    pub tokens: Vec<(PlayerId, Token)>,
}

/// One player's non-card state (tokens, projects, states, counters), fixed across samples.
#[derive(Clone, Debug, Default)]
pub struct PlayerMeta {
    pub vp_tokens: i32,
    pub coffers: u32,
    pub villagers: u32,
    pub favors: u32,
    pub debt: u32,
    pub pirate_ship: u32,
    pub projects: Vec<Card>,
    pub states: Vec<Card>,
    pub boons_kept: Vec<Card>,
    pub minus_card: bool,
    pub minus_coin: bool,
    pub journey_face_up: bool,
    pub turns_taken: u32,
    pub extra_turns_taken: u32,
    pub skip_turns: u32,
    pub turns_skipped: u32,
    /// Adventures tokens and the pile card name each rests on.
    pub tokens: BTreeMap<Token, Option<Card>>,
}

/// One player's concrete card zones for a single determinization sample.
#[derive(Clone, Debug, Default)]
pub struct PlayerZones {
    /// Bottom first, top last.
    pub deck: Vec<Card>,
    pub hand: Vec<Card>,
    /// Bottom first, top last (top card is public).
    pub discard: Vec<Card>,
    pub in_play: Vec<Card>,
    pub set_aside: Vec<Card>,
    pub mats: BTreeMap<Mat, Vec<Card>>,
}

/// One player's full zones and metadata, for single-shot [`Game::from_position`].
#[derive(Clone, Debug, Default)]
pub struct PlayerPosition {
    pub zones: PlayerZones,
    pub meta: PlayerMeta,
}

/// An observed lasting effect to be validated and installed by its set's [`cards::SetRules`].
#[derive(Clone, Debug)]
pub struct LastingSpec {
    pub card: Card,
    pub owner: PlayerId,
    /// When the view says it ends (`None` when the producer does not distinguish, e.g.
    /// dominion.games `"official server lasting effect"`).
    pub until: Option<Until>,
    /// Cards listed on the lasting view.
    pub cards: Vec<Card>,
    /// Whether `cards` includes `card`'s own in-play copy (Arena views: `true`;
    /// dominion.games views: `false`).
    pub includes_self: bool,
    /// Optional numeric token count (`LastingView::count`, e.g. Garrison tokens).
    pub count: Option<i32>,
}

/// A queued extra turn.
#[derive(Clone, Debug)]
pub struct ExtraTurnPosition {
    pub player: PlayerId,
    pub source: Card,
    pub limit: ExtraLimit,
}

/// Static position data shared across every determinization sample of a view.
#[derive(Clone, Debug)]
pub struct BasePosition {
    pub config: GameConfig,
    pub turn_player: PlayerId,
    pub phase: Phase,
    pub extra: Option<Card>,
    pub actions: u32,
    pub buys: u32,
    pub coins: u32,
    pub potions: u32,
    /// Whether the active player has already started buying in a Buy phase. `None` infers
    /// it inside the engine by checking whether the active player holds any card whose
    /// effective types (`Game::card_types`) include `Types::TREASURE`.
    pub bought: Option<bool>,
    pub piles: Vec<PilePosition>,
    pub trash: Vec<Card>,
    pub players: Vec<PlayerMeta>,
    pub artifacts: Vec<(Card, Option<PlayerId>)>,
    pub prophecy: Option<(Card, u32)>,
    pub trade_route_mat: u32,
    pub landmark_vp: Vec<(Card, i32)>,
    pub sinister_plot: Vec<u32>,
    pub inventors_favors: Vec<(Card, u32)>,
    pub lasting: Vec<LastingSpec>,
    /// Infer simple `EndOfTurn` lasting effects from `in_play` cards on the active
    /// player's turn (needed for producers such as dominion.games that omit EOT lastings).
    pub infer_eot_from_in_play: bool,
    pub extra_turns: Vec<ExtraTurnPosition>,
}

/// Concrete hidden-card assignments for one sample from a [`PositionTemplate`].
#[derive(Clone, Debug, Default)]
pub struct SampledCards {
    pub players: Vec<PlayerZones>,
    pub boons: Option<CardDeck>,
    pub hexes: Option<CardDeck>,
}

/// Complete single-shot mid-game snapshot at a phase-level turn decision.
#[derive(Clone, Debug)]
pub struct Position {
    pub base: BasePosition,
    /// Seed for the reconstructed game's RNG (for shuffled piles and future draws).
    pub seed: u64,
    pub sample: SampledCards,
}

/// The [`CardId`]s created for each zone by [`PositionTemplate::instantiate`] /
/// [`Game::from_position`], in the exact order supplied.
#[derive(Clone, Debug, Default)]
pub struct PlacedCards {
    pub piles: BTreeMap<PileId, Vec<CardId>>,
    /// Shuffled piles with more than one card remaining, paired with whether the multiset
    /// of cards beneath the top card is publicly known (`true` for Knights / full-pool
    /// piles, `false` for sampled pools like Ruins in <6p games).
    pub shuffled_piles: Vec<(PileId, bool)>,
    pub trash: Vec<CardId>,
    pub players: Vec<PlacedPlayer>,
}

#[derive(Clone, Debug, Default)]
pub struct PlacedPlayer {
    pub deck: Vec<CardId>,
    pub hand: Vec<CardId>,
    pub discard: Vec<CardId>,
    pub in_play: Vec<CardId>,
    pub set_aside: Vec<CardId>,
    pub mats: BTreeMap<Mat, Vec<CardId>>,
}

/// A pre-built mid-game [`Game`] template (`setup::build` already run) that can cheaply
/// instantiate many independent determinization samples.
#[derive(Clone, Debug)]
pub struct PositionTemplate {
    base_game: Game,
    turn_pc: u8,
    turn_player: PlayerId,
    phase: Phase,
    extra: Option<Card>,
    actions: u32,
    buys: u32,
    coins: u32,
    potions: u32,
    bought: Option<bool>,
    /// Canonical bottom-first initial stack of each pile from `setup::build`.
    initial_piles: Vec<Vec<Card>>,
    pile_specs: Vec<(PileId, PilePosition)>,
    black_market: Option<(PileId, Vec<Card>)>,
    trash_cards: Vec<Card>,
    trash_ids: Vec<CardId>,
    lasting: Vec<LastingSpec>,
    infer_eot_from_in_play: bool,
}

impl PositionTemplate {
    /// Runs `setup::build` once and populates all static table/player metadata.
    pub fn new(base: BasePosition) -> Result<PositionTemplate, PositionError> {
        let turn_pc = match base.phase {
            Phase::Action => 2,
            Phase::Buy => 3,
            Phase::Night => 5,
            other => return Err(PositionError::UnsupportedPhase(other)),
        };
        if base.players.len() != base.config.players as usize {
            return Err(PositionError::PlayerCount {
                config: base.config.players,
                position: base.players.len(),
            });
        }
        if base.turn_player.index() >= base.players.len() {
            return Err(PositionError::InvalidPlayer(base.turn_player));
        }

        let mut g = setup::build(base.config)?;

        // Snapshot canonical initial cards of every pile (bottom first, top last) and
        // preserve setup holder pointers (Way of the Mouse, Riverboat, Black Market).
        let mouse_card = g.ext.menagerie.mouse.map(|id| g.cards[id.index()]);
        let riverboat_card = g.ext.rising_sun.riverboat.map(|id| g.cards[id.index()]);
        let initial_piles: Vec<Vec<Card>> = g
            .piles
            .iter()
            .map(|pile| pile.cards.iter().map(|&id| g.cards[id.index()]).collect())
            .collect();
        let black_market_pile = g.ext.promos.black_market;
        let holder_cards: Vec<(usize, Vec<Card>)> = g
            .piles
            .iter()
            .enumerate()
            .filter(|(i, p)| p.holder && black_market_pile != Some(PileId(*i as u8)))
            .map(|(i, _)| (i, initial_piles[i].clone()))
            .collect();
        let black_market_cards = black_market_pile.map(|pid| initial_piles[pid.index()].clone());

        // Clear all physical cards and zone lists.
        g.cards.clear();
        g.zones.clear();
        g.moved.clear();
        g.trash.clear();
        for pile in &mut g.piles {
            pile.cards.clear();
            pile.emptied = 0;
        }
        for pl in &mut g.players {
            pl.deck.clear();
            pl.hand.clear();
            pl.discard.clear();
            pl.in_play.clear();
            pl.set_aside.clear();
            pl.looking.clear();
            pl.face_up.clear();
            pl.mats.clear();
        }

        // Recreate holder pile cards and restore ext CardId pointers.
        g.ext.menagerie.mouse = None;
        g.ext.rising_sun.riverboat = None;
        for (i, cards) in holder_cards {
            let pid = PileId(i as u8);
            for card in cards {
                let id = g.create(card, Zone::Pile(pid));
                if mouse_card == Some(card) && g.ext.menagerie.mouse.is_none() {
                    g.ext.menagerie.mouse = Some(id);
                } else if riverboat_card == Some(card) && g.ext.rising_sun.riverboat.is_none() {
                    g.ext.rising_sun.riverboat = Some(id);
                }
            }
        }

        // Match observed piles to setup piles and apply pile tokens.
        let mut matched_piles = vec![false; g.piles.len()];
        let mut pile_specs = Vec::with_capacity(base.piles.len());
        for pp in base.piles {
            let pid = g
                .piles
                .iter()
                .enumerate()
                .find(|(i, p)| {
                    !matched_piles[*i]
                        && !p.holder
                        && !p.removed
                        && p.card == pp.card
                        && p.in_supply == pp.in_supply
                })
                .map(|(i, _)| PileId(i as u8))
                .ok_or(PositionError::UnknownPile {
                    card: pp.card,
                    in_supply: pp.in_supply,
                })?;
            matched_piles[pid.index()] = true;
            let pile = &mut g.piles[pid.index()];
            pile.vp_tokens = pp.vp_tokens;
            pile.debt_tokens = pp.debt_tokens;
            pile.embargo = pp.embargo;
            pile.trade_route = pp.trade_route;
            pile.tokens = pp.tokens.clone();
            if pile.in_supply && pp.count == 0 {
                pile.emptied = 1;
            }
            pile_specs.push((pid, pp));
        }

        let black_market = match (black_market_pile, black_market_cards) {
            (Some(pid), Some(cards)) if !matched_piles[pid.index()] => Some((pid, cards)),
            _ => None,
        };

        // Populate Trash (fixed across samples).
        let mut trash_ids = Vec::with_capacity(base.trash.len());
        for &card in &base.trash {
            trash_ids.push(g.create(card, Zone::Trash));
        }

        // Populate static player metadata.
        let find_pile = |g: &Game, card: Card| -> Option<PileId> {
            g.piles
                .iter()
                .position(|p| !p.holder && !p.removed && p.card == card)
                .map(|i| PileId(i as u8))
        };
        for (i, pm) in base.players.iter().enumerate() {
            let resolved_tokens: BTreeMap<Token, Option<PileId>> = pm
                .tokens
                .iter()
                .map(|(&tok, pile_card)| (tok, pile_card.and_then(|c| find_pile(&g, c))))
                .collect();
            let pl = &mut g.players[i];
            pl.vp_tokens = pm.vp_tokens;
            pl.coffers = pm.coffers;
            pl.villagers = pm.villagers;
            pl.favors = pm.favors;
            pl.debt = pm.debt;
            pl.pirate_ship = pm.pirate_ship;
            pl.projects = pm.projects.clone();
            pl.states = pm.states.clone();
            pl.boons_kept = pm.boons_kept.clone();
            pl.fates = pm.boons_kept.clone();
            pl.minus_card = pm.minus_card;
            pl.minus_coin = pm.minus_coin;
            pl.journey_face_up = pm.journey_face_up;
            pl.turns_taken = pm.turns_taken;
            pl.extra_turns_taken = pm.extra_turns_taken;
            pl.skip_turns = pm.skip_turns;
            pl.turns_skipped = pm.turns_skipped;
            pl.tokens = resolved_tokens;
        }

        // Artifacts.
        for (card, holder) in base.artifacts {
            if let Some(slot) = g.artifacts.iter_mut().find(|(c, _)| *c == card) {
                slot.1 = holder;
            } else {
                g.artifacts.push((card, holder));
            }
        }

        // Prophecy suns.
        if let Some((card, suns)) = base.prophecy {
            g.prophecy = Some((card, suns));
        }

        // Trade Route mat and per-set public state.
        g.trade_route_mat = base.trade_route_mat;
        if !base.landmark_vp.is_empty() {
            g.ext.empires.landmark_vp = base.landmark_vp;
        }
        if g.landscapes.contains(&Card::MountainPass) {
            let start_provinces = setup::province_pile_size(g.players.len());
            let current_provinces = pile_specs
                .iter()
                .find(|(_, pp)| pp.in_supply && pp.card == Card::Province)
                .map_or(0, |(_, pp)| pp.count);
            if current_provinces < start_provinces {
                g.ext.empires.province_gained = true;
            }
        }
        if !base.sinister_plot.is_empty() {
            g.ext.renaissance.plot = base.sinister_plot;
        }
        if !base.inventors_favors.is_empty() {
            g.ext.allies.inventors = base
                .inventors_favors
                .iter()
                .filter_map(|&(card, n)| find_pile(&g, card).map(|pid| (pid, n)))
                .collect();
        }

        // Restore queued extra turns.
        for et in base.extra_turns {
            g.extra_turns.push_back(ExtraTurn {
                player: et.player,
                source: et.source,
                limit: et.limit,
                lasting: None,
                id: 0,
            });
        }

        Ok(PositionTemplate {
            base_game: g,
            turn_pc,
            turn_player: base.turn_player,
            phase: base.phase,
            extra: base.extra,
            actions: base.actions,
            buys: base.buys,
            coins: base.coins,
            potions: base.potions,
            bought: base.bought,
            initial_piles,
            pile_specs,
            black_market,
            trash_cards: base.trash,
            trash_ids,
            lasting: base.lasting,
            infer_eot_from_in_play: base.infer_eot_from_in_play,
        })
    }

    /// Instantiates one playable mid-game [`Game`] from this template and a concrete
    /// hidden-card sample. Tracing is enabled on the returned game.
    pub fn instantiate(
        &self,
        sample: &SampledCards,
        rng: &mut impl Rng,
    ) -> Result<(Game, PlacedCards), PositionError> {
        let (mut g, placed) = self.place(sample, rng)?;
        g.run(Input::Start);

        match g.pending() {
            Some(d)
                if d.player == self.turn_player
                    && matches!(d.kind, DecisionKind::Turn { phase, .. } if phase == self.phase) => {
            }
            _ => {
                return Err(PositionError::DecisionMismatch {
                    expected: self.phase,
                    player: self.turn_player,
                });
            }
        }

        // Enable trace after setup so future moves during simulations update `Knowledge`.
        g.enable_trace();
        let _ = g.take_trace();

        Ok((g, placed))
    }

    /// The position with every card in place and the turn about to go on from its phase.
    pub(crate) fn place(
        &self,
        sample: &SampledCards,
        rng: &mut impl Rng,
    ) -> Result<(Game, PlacedCards), PositionError> {
        let num_players = self.base_game.players.len();
        if sample.players.len() != num_players {
            return Err(PositionError::PlayerCount {
                config: num_players as u8,
                position: sample.players.len(),
            });
        }

        let mut g = self.base_game.clone();
        g.rng = ChaCha8Rng::seed_from_u64(rng.random());

        let mut placed = PlacedCards {
            piles: BTreeMap::new(),
            shuffled_piles: Vec::new(),
            trash: self.trash_ids.clone(),
            players: vec![PlacedPlayer::default(); num_players],
        };

        // Tally accounted cards across trash and all players' zones so piles can be
        // reconstructed accurately from `setup::build`'s canonical stacks.
        let mut accounted: BTreeMap<Card, u32> = BTreeMap::new();
        for &c in &self.trash_cards {
            *accounted.entry(c).or_default() += 1;
        }

        // Populate each player's zones.
        for (i, pz) in sample.players.iter().enumerate() {
            let p = PlayerId(i as u8);
            let out = &mut placed.players[i];
            let mut place = |cards: &[Card], zone: Zone, dst: &mut Vec<CardId>| {
                dst.reserve(cards.len());
                for &card in cards {
                    *accounted.entry(card).or_default() += 1;
                    dst.push(g.create(card, zone));
                }
            };
            place(&pz.deck, Zone::Deck(p), &mut out.deck);
            place(&pz.hand, Zone::Hand(p), &mut out.hand);
            place(&pz.discard, Zone::Discard(p), &mut out.discard);
            place(&pz.in_play, Zone::InPlay(p), &mut out.in_play);
            place(&pz.set_aside, Zone::SetAside(p), &mut out.set_aside);
            for (&mat, cards) in &pz.mats {
                let mut ids = Vec::with_capacity(cards.len());
                place(cards, Zone::Mat(p, mat), &mut ids);
                out.mats.insert(mat, ids);
            }
        }

        // Populate Supply and non-Supply piles directly from setup's canonical piles.
        for (pid, pp) in &self.pile_specs {
            let initial = &self.initial_piles[pid.index()];
            let structure = g.piles[pid.index()].structure.as_ref();
            let (cards, is_shuffled) = reconstruct_pile(
                initial, structure, pp.card, pp.count, pp.top, &accounted, rng,
            );
            let known_pool = structure.is_none_or(|s| s.sample_size.is_none());
            let mut ids = Vec::with_capacity(cards.len());
            for card in cards {
                ids.push(g.create(card, Zone::Pile(*pid)));
            }
            if is_shuffled {
                placed.shuffled_piles.push((*pid, known_pool));
            }
            placed.piles.insert(*pid, ids);
        }

        if let Some((pid, cards)) = &self.black_market {
            let mut ids = Vec::with_capacity(cards.len());
            for &card in cards {
                ids.push(g.create(card, Zone::Pile(*pid)));
            }
            placed.piles.insert(*pid, ids);
        }

        // Boons / Hexes decks.
        if let Some(boons) = &sample.boons {
            g.boons = boons.clone();
        }
        if let Some(hexes) = &sample.hexes {
            g.hexes = hexes.clone();
        }

        // Restore lasting effects through each set's `SetRules`.
        let mut claimed_in_play: Vec<CardId> = Vec::new();
        let mut claimed_set_aside: Vec<CardId> = Vec::new();
        for spec in &self.lasting {
            let source = g.players[spec.owner.index()]
                .in_play
                .iter()
                .copied()
                .find(|&id| g.cards[id.index()] == spec.card && !claimed_in_play.contains(&id));

            let mut wanted_set_aside = spec.cards.clone();
            if spec.includes_self
                && source.is_some()
                && let Some(pos) = wanted_set_aside.iter().position(|&c| c == spec.card)
            {
                wanted_set_aside.remove(pos);
            }

            let mut held_cards = Vec::with_capacity(wanted_set_aside.len());
            let mut trial_claimed = claimed_set_aside.clone();
            let mut all_matched = true;
            for &sa_card in &wanted_set_aside {
                if let Some(&id) = g.players[spec.owner.index()]
                    .set_aside
                    .iter()
                    .find(|&&id| g.cards[id.index()] == sa_card && !trial_claimed.contains(&id))
                {
                    trial_claimed.push(id);
                    held_cards.push(id);
                } else {
                    all_matched = false;
                    break;
                }
            }
            if !all_matched {
                return Err(PositionError::UnsupportedLasting(spec.card));
            }

            let rec = cards::reconstruct_lasting(&g, spec, source, &held_cards)
                .ok_or(PositionError::UnsupportedLasting(spec.card))?;

            if let Some(id) = source {
                claimed_in_play.push(id);
            }
            claimed_set_aside = trial_claimed;
            let keeps = if rec.keeps_source {
                source.into_iter().collect()
            } else {
                vec![]
            };
            let id = g.add_lasting(spec.card, spec.owner, source, keeps, rec.until, rec.data);
            if !rec.holds.is_empty() {
                if rec.face_up_holds {
                    for &c in &rec.holds {
                        if !g.players[spec.owner.index()].face_up.contains(&c) {
                            g.players[spec.owner.index()].face_up.push(c);
                        }
                    }
                }
                if let Some(l) = g.lasting.iter_mut().find(|l| l.id == id) {
                    l.holds = rec.holds;
                }
            }
        }

        // For producers that omit EndOfTurn lasting effects (e.g. dominion.games), infer
        // simple in-play turn-scoped lastings from the active player's unclaimed in-play cards.
        if self.infer_eot_from_in_play {
            let active_in_play = g.players[self.turn_player.index()].in_play.clone();
            for id in active_in_play {
                if claimed_in_play.contains(&id) {
                    continue;
                }
                let card = g.card(id);
                if let Some(rec) = cards::infer_turn_lasting(&g, card, self.turn_player, id) {
                    claimed_in_play.push(id);
                    g.add_lasting(
                        card,
                        self.turn_player,
                        Some(id),
                        vec![],
                        rec.until,
                        rec.data,
                    );
                }
            }
        }

        // Reject any player with set-aside cards not claimed by a reconstructed lasting effect.
        for (i, pl) in g.players.iter().enumerate() {
            if pl
                .set_aside
                .iter()
                .any(|id| !claimed_set_aside.contains(id))
            {
                return Err(PositionError::UntrackedSetAside(PlayerId(i as u8)));
            }
        }

        // Determine whether buying has already started in Buy phase using engine card types.
        let bought = self.bought.unwrap_or_else(|| {
            self.phase == Phase::Buy
                && g.hand(self.turn_player)
                    .iter()
                    .any(|&id| g.card_types(g.card(id)).contains(Types::TREASURE))
        });

        // Configure current turn state.
        let mut turn = g.new_turn(self.turn_player);
        turn.phase = self.phase;
        turn.extra = self.extra;
        turn.actions = self.actions;
        turn.buys = self.buys;
        turn.coins = self.coins;
        turn.potions = self.potions;
        turn.bought = bought;
        turn.previous = if self.extra.is_some() {
            Some(self.turn_player)
        } else if g.players.iter().any(|pl| pl.turns_taken > 0)
            && (g.players[self.turn_player.index()].turns_taken > 1 || self.turn_player.0 > 0)
        {
            Some(g.right_of(self.turn_player))
        } else {
            None
        };

        let in_play_ids = g.players[self.turn_player.index()].in_play.clone();
        for id in in_play_ids {
            let card = g.card(id);
            let types = g.card_types(card);
            turn.played.push(card);
            turn.played_by.push(self.turn_player);
            turn.played_ids.push(id);
            turn.played_at.push(Mark::default());
            turn.played_types.push(types);
            if card.kind() == Kind::Card && !card.is(Types::DURATION) {
                turn.hand_plays += 1;
            }
        }
        g.turn = turn;

        // Initialize movement clock.
        g.moved = vec![0; g.cards.len()];
        g.clock = 0;

        // Position the effect stack at the active phase decision and run to open `pending`.
        let next = g.left_of(self.turn_player);
        g.stack = vec![
            Frame::Game { next, pc: 1 },
            Frame::Turn {
                player: self.turn_player,
                pc: self.turn_pc,
            },
        ];

        Ok((g, placed))
    }
}

/// Reconstructs a pile's bottom-first card stack from `setup::build`'s canonical pile and
/// `PileStructure`, returning `(cards, is_shuffled)`.
fn reconstruct_pile(
    initial: &[Card],
    structure: Option<&PileStructure>,
    pile_card: Card,
    count: usize,
    top: Option<Card>,
    accounted: &BTreeMap<Card, u32>,
    rng: &mut impl Rng,
) -> (Vec<Card>, bool) {
    if count == 0 {
        return (Vec::new(), false);
    }
    let top_card = top.unwrap_or(pile_card);
    let Some(structure) = structure else {
        if initial.iter().all(|&c| c == pile_card) {
            return (vec![pile_card; count], false);
        }
        return (
            reconstruct_stacked(initial, count, top_card, accounted),
            false,
        );
    };
    if structure.cards.len() <= 1 {
        let only = structure.cards.first().map_or(pile_card, |g| g.card);
        return (vec![only; count], false);
    }

    match structure.kind {
        PileKind::Shuffled => {
            let mut pool = Vec::new();
            for group in &structure.cards {
                let used = accounted.get(&group.card).copied().unwrap_or(0)
                    + u32::from(group.card == top_card);
                let left = group.count.saturating_sub(used);
                for _ in 0..left {
                    pool.push(group.card);
                }
            }
            pool.shuffle(rng);
            let mut stack: Vec<Card> = pool.into_iter().take(count.saturating_sub(1)).collect();
            while stack.len() + 1 < count {
                stack.push(top_card);
            }
            stack.push(top_card);
            (stack, count > 1)
        }
        PileKind::Stacked => (
            reconstruct_stacked(initial, count, top_card, accounted),
            false,
        ),
        PileKind::Rotating => {
            // `structure.cards` is top-first; find `top_card` and stack remaining groups
            // bottom-to-top ending with `top_card`'s group on top.
            let groups = &structure.cards;
            let top_idx = groups.iter().position(|g| g.card == top_card).unwrap_or(0);
            let mut stack = Vec::new();
            let order = (1..=groups.len()).map(|offset| (top_idx + offset) % groups.len());
            for idx in order {
                let g = &groups[idx];
                let used = accounted.get(&g.card).copied().unwrap_or(0);
                let left = g.count.saturating_sub(used);
                for _ in 0..left {
                    stack.push(g.card);
                }
            }
            if let Some(pos) = stack.iter().rposition(|&c| c == top_card) {
                stack.remove(pos);
            }
            if stack.len() + 1 > count {
                let drop = stack.len() + 1 - count;
                stack.drain(..drop);
            }
            while stack.len() + 1 < count {
                stack.push(top_card);
            }
            stack.push(top_card);
            (stack, false)
        }
    }
}

fn reconstruct_stacked(
    canonical: &[Card],
    count: usize,
    top_card: Card,
    accounted: &BTreeMap<Card, u32>,
) -> Vec<Card> {
    if canonical.len() >= count && canonical[count - 1] == top_card {
        return canonical[..count].to_vec();
    }
    let mut full_counts: BTreeMap<Card, u32> = BTreeMap::new();
    for &c in canonical {
        *full_counts.entry(c).or_default() += 1;
    }
    let mut remaining = Vec::new();
    for &c in canonical {
        let used = accounted.get(&c).copied().unwrap_or(0);
        let have = full_counts.get_mut(&c).unwrap();
        if *have > used {
            remaining.push(c);
            *have -= 1;
        }
    }
    if let Some(pos) = remaining.iter().rposition(|&c| c == top_card) {
        remaining.remove(pos);
    }
    remaining.truncate(count.saturating_sub(1));
    while remaining.len() + 1 < count {
        remaining.push(top_card);
    }
    remaining.push(top_card);
    remaining
}

impl Game {
    /// Builds a mid-game [`Game`] positioned at a phase-level turn decision (Action, Buy,
    /// or Night) and returns the created [`CardId`]s for each zone so a [`crate::Knowledge`]
    /// model can be attached. Tracing is enabled on the returned game.
    pub fn from_position(pos: Position) -> Result<(Game, PlacedCards), PositionError> {
        let template = PositionTemplate::new(pos.base)?;
        let mut rng = ChaCha8Rng::seed_from_u64(pos.seed);
        template.instantiate(&pos.sample, &mut rng)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Response;

    fn basic_piles(kingdom: &[Card], players: usize) -> Vec<PilePosition> {
        let mut cfg = GameConfig::new(players as u8, kingdom.to_vec(), 1);
        cfg.colonies = Some(false);
        cfg.shelters = Some(false);
        let g = setup::build(cfg).unwrap();
        g.piles()
            .iter()
            .filter(|p| !p.holder && !p.removed)
            .map(|p| PilePosition {
                card: p.card,
                in_supply: p.in_supply,
                count: p.cards.len(),
                top: p.cards.last().map(|&id| g.card(id)),
                vp_tokens: 0,
                debt_tokens: 0,
                embargo: 0,
                trade_route: false,
                tokens: vec![],
            })
            .collect()
    }

    fn simple_position(
        kingdom: Vec<Card>,
        phase: Phase,
        p0_zones: PlayerZones,
        lasting: Vec<LastingSpec>,
    ) -> Position {
        let piles = basic_piles(&kingdom, 2);
        let mut config = GameConfig::new(2, kingdom, 1);
        config.colonies = Some(false);
        config.shelters = Some(false);
        Position {
            base: BasePosition {
                config,
                turn_player: PlayerId(0),
                phase,
                extra: None,
                actions: 1,
                buys: 1,
                coins: 0,
                potions: 0,
                bought: Some(false),
                piles,
                trash: vec![],
                players: vec![PlayerMeta::default(), PlayerMeta::default()],
                artifacts: vec![],
                prophecy: None,
                trade_route_mat: 0,
                landmark_vp: vec![],
                sinister_plot: vec![],
                inventors_favors: vec![],
                lasting,
                infer_eot_from_in_play: false,
                extra_turns: vec![],
            },
            seed: 42,
            sample: SampledCards {
                players: vec![
                    p0_zones,
                    PlayerZones {
                        deck: vec![Card::Copper; 5],
                        hand: vec![Card::Copper; 5],
                        ..PlayerZones::default()
                    },
                ],
                boons: None,
                hexes: None,
            },
        }
    }

    /// Plays set-aside Durations and checks that reconstructing their lasting specs
    /// preserves `lasting_ends`, `holds`, `keeps`, and start-of-turn resolution.
    #[test]
    fn lasting_round_trip_covers_durations_eot_and_set_aside_cards() {
        let set_aside_cases: &[(Card, Vec<Card>)] = &[
            (Card::Haven, vec![Card::Copper]),
            (Card::Blockade, vec![Card::Silver]),
            (Card::Gear, vec![Card::Copper, Card::Estate]),
            (Card::Archive, vec![Card::Silver, Card::Gold]),
            (Card::Crypt, vec![Card::Copper, Card::Silver]),
            (Card::Research, vec![Card::Copper, Card::Estate]),
            (Card::CargoShip, vec![Card::Silver]),
            (Card::Contract, vec![Card::Village]),
            (Card::Ghost, vec![Card::Village]),
            (Card::Church, vec![Card::Copper]),
            (Card::Prince, vec![Card::Village]),
            (Card::Cage, vec![Card::Copper, Card::Silver]),
            (Card::Grotto, vec![Card::Copper]),
        ];

        for (card, held) in set_aside_cases {
            let mut kingdom = vec![Card::Village, Card::Smithy];
            if card.def().kingdom && !kingdom.contains(card) {
                kingdom.push(*card);
            }
            let mut spec_cards = vec![*card];
            spec_cards.extend_from_slice(held);
            let spec = LastingSpec {
                card: *card,
                owner: PlayerId(0),
                until: Some(Until::Removed),
                cards: spec_cards,
                includes_self: true,
                count: None,
            };
            let p0 = PlayerZones {
                deck: vec![Card::Copper; 5],
                hand: vec![Card::Copper; 5],
                in_play: vec![*card],
                set_aside: held.clone(),
                ..PlayerZones::default()
            };
            let pos = simple_position(kingdom, Phase::Buy, p0, vec![spec]);
            let (mut g, placed) =
                Game::from_position(pos).unwrap_or_else(|e| panic!("{card} failed: {e}"));
            assert_eq!(g.lasting().len(), 1, "{card} should install 1 lasting");
            let l = &g.lasting()[0];
            assert_eq!(l.card, *card);
            assert_eq!(l.keeps.len(), 1, "{card} should keep itself in play");
            assert_eq!(
                l.holds.len(),
                held.len(),
                "{card} should hold its set-aside cards"
            );
            assert_eq!(l.holds, placed.players[0].set_aside);
            // Step end of buy phase to verify cleanup respects `keeps` and `holds`.
            g.respond(Response::Move(crate::Move::EndPhase))
                .unwrap_or_else(|e| panic!("{card} end phase failed: {e}"));
            assert!(
                g.player(PlayerId(0))
                    .in_play
                    .contains(&placed.players[0].in_play[0]),
                "{card} should stay in play through cleanup"
            );
            assert_eq!(
                g.player(PlayerId(0)).set_aside.len(),
                held.len(),
                "{card} set-aside cards should stay set aside through cleanup"
            );
        }

        // Plain Durations, attack Durations, Garrison tokens, and EOT effects.
        let plain_cases: &[(Card, Until, Option<i32>)] = &[
            (Card::Caravan, Until::StartOfTurn(PlayerId(0)), None),
            (Card::Wharf, Until::StartOfTurn(PlayerId(0)), None),
            (Card::Corsair, Until::StartOfTurn(PlayerId(0)), None),
            (Card::HauntedWoods, Until::StartOfTurn(PlayerId(0)), None),
            (Card::Enchantress, Until::StartOfTurn(PlayerId(0)), None),
            (Card::Gatekeeper, Until::StartOfTurn(PlayerId(0)), None),
            (Card::Warlord, Until::StartOfTurn(PlayerId(0)), None),
            (Card::Frigate, Until::StartOfTurn(PlayerId(0)), None),
            (Card::Garrison, Until::StartOfTurn(PlayerId(0)), Some(3)),
            (Card::Bridge, Until::EndOfTurn, None),
            (Card::Quarry, Until::EndOfTurn, None),
            (Card::Merchant, Until::EndOfTurn, None),
            (Card::Inventor, Until::EndOfTurn, None),
            (Card::Highway, Until::EndOfTurn, None),
        ];
        for (card, expected_end, count) in plain_cases {
            let mut kingdom = vec![Card::Village];
            if card.def().kingdom && !kingdom.contains(card) {
                kingdom.push(*card);
            }
            let spec = LastingSpec {
                card: *card,
                owner: PlayerId(0),
                until: Some(*expected_end),
                cards: vec![*card],
                includes_self: true,
                count: *count,
            };
            let p0 = PlayerZones {
                deck: vec![Card::Copper; 5],
                hand: vec![Card::Copper; 5],
                in_play: vec![*card],
                ..PlayerZones::default()
            };
            let pos = simple_position(kingdom, Phase::Buy, p0, vec![spec]);
            let (g, _) = Game::from_position(pos).unwrap_or_else(|e| panic!("{card} failed: {e}"));
            let v = g.view(PlayerId(0));
            let lv = v.lasting();
            assert_eq!(lv.len(), 1, "{card} lasting missing");
            assert_eq!(v.lasting_ends(&lv[0]), *expected_end, "{card} end mismatch");
            assert_eq!(
                v.lasting_tokens(&lv[0]),
                count.map(|n| n as u32),
                "{card} token mismatch"
            );
        }
    }

    #[test]
    fn reconstructs_special_piles_from_setup_and_infers_bought_via_card_types() {
        let kingdom = vec![
            Card::Castles,
            Card::Encampment,
            Card::Wizards,
            Card::Knights,
            Card::Charlatan,
        ];
        let mut piles = basic_piles(&kingdom, 2);
        // Simulate 2 Castles gained (Humble Castle gone -> Small Castle on top) and
        // 6 Encampments/Plunders left (5 Plunders + 1 Encampment).
        for p in &mut piles {
            if p.card == Card::Castles {
                p.count = 7;
                p.top = Some(Card::SmallCastle);
            } else if p.card == Card::Encampment {
                p.count = 6;
                p.top = Some(Card::Encampment);
            }
        }
        let mut config = GameConfig::new(2, kingdom, 1);
        config.colonies = Some(false);
        config.shelters = Some(false);
        let pos = Position {
            base: BasePosition {
                config,
                turn_player: PlayerId(0),
                phase: Phase::Buy,
                extra: None,
                actions: 0,
                buys: 1,
                coins: 3,
                potions: 0,
                // With Charlatan in the kingdom, Curse in hand is a Treasure via
                // `game.card_types`, so `bought: None` must infer `bought = true`.
                bought: None,
                piles,
                trash: vec![],
                players: vec![PlayerMeta::default(), PlayerMeta::default()],
                artifacts: vec![],
                prophecy: None,
                trade_route_mat: 0,
                landmark_vp: vec![],
                sinister_plot: vec![],
                inventors_favors: vec![],
                lasting: vec![],
                infer_eot_from_in_play: false,
                extra_turns: vec![],
            },
            seed: 99,
            sample: SampledCards {
                players: vec![
                    PlayerZones {
                        deck: vec![Card::Copper; 5],
                        hand: vec![Card::Curse],
                        ..PlayerZones::default()
                    },
                    PlayerZones {
                        deck: vec![Card::Copper; 5],
                        hand: vec![Card::Copper; 5],
                        ..PlayerZones::default()
                    },
                ],
                boons: None,
                hexes: None,
            },
        };
        let (g, placed) = Game::from_position(pos).unwrap();
        assert!(g.turn().bought, "Charlatan Curse should infer bought=true");
        let castles = g.supply_pile(Card::Castles).unwrap();
        assert_eq!(g.pile(castles).cards.len(), 7);
        assert_eq!(
            g.card(*g.pile(castles).cards.last().unwrap()),
            Card::SmallCastle
        );
        assert_eq!(g.card(g.pile(castles).cards[0]), Card::KingsCastle);
        let knights = g.supply_pile(Card::Knights).unwrap();
        assert!(placed.shuffled_piles.contains(&(knights, true)));
    }
}
