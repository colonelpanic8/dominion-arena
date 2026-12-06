//! Building a mid-game [`Game`] from an observed position.
//!
//! Used to reconstruct a playable rules-engine state at a phase-level turn decision
//! (Action, Buy, or Night) from an external view such as `dominion/agent-view@2`.

use crate::frame::{Frame, Input};
use crate::game::{CardDeck, ExtraLimit, ExtraTurn, Mark, Mat, Phase, Token, Turn, Until, Zone};
use crate::{
    Card, CardId, DecisionKind, Game, GameConfig, Kind, PileId, PlayerId, Scratch, SetupError,
    Types,
};
use rand::SeedableRng;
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
    #[error("reconstructed game did not stop at the expected {expected:?} decision for {player}")]
    DecisionMismatch { expected: Phase, player: PlayerId },
}

/// One Supply or non-Supply pile's contents and tokens.
#[derive(Clone, Debug)]
pub struct PilePosition {
    pub card: Card,
    pub in_supply: bool,
    /// Cards in the pile, bottom first, top last.
    pub cards: Vec<Card>,
    pub vp_tokens: i32,
    pub debt_tokens: i32,
    pub embargo: u32,
    pub trade_route: bool,
    pub tokens: Vec<(PlayerId, Token)>,
}

/// One player's zones, tokens, and counters.
#[derive(Clone, Debug, Default)]
pub struct PlayerPosition {
    /// Bottom first, top last.
    pub deck: Vec<Card>,
    pub hand: Vec<Card>,
    /// Bottom first, top last (top card is public).
    pub discard: Vec<Card>,
    pub in_play: Vec<Card>,
    pub set_aside: Vec<Card>,
    pub mats: BTreeMap<Mat, Vec<Card>>,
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

/// A lasting effect to install in the reconstructed game.
#[derive(Clone, Debug)]
pub struct LastingPosition {
    pub card: Card,
    pub owner: PlayerId,
    pub until: Until,
    /// Keeps one copy of `card` in `owner`'s `in_play` (Duration card).
    pub keeps_in_play: bool,
    /// Cards held in `owner`'s `set_aside` for this effect.
    pub set_aside: Vec<Card>,
    /// Numeric counter stored in `Scratch::n`.
    pub count: i32,
}

/// A queued extra turn.
#[derive(Clone, Debug)]
pub struct ExtraTurnPosition {
    pub player: PlayerId,
    pub source: Card,
    pub limit: ExtraLimit,
}

/// Complete mid-game snapshot at a phase-level turn decision.
#[derive(Clone, Debug)]
pub struct Position {
    pub config: GameConfig,
    /// Seed for the reconstructed game's RNG (for future shuffles/draws).
    pub seed: u64,
    pub turn_player: PlayerId,
    pub phase: Phase,
    pub extra: Option<Card>,
    pub actions: u32,
    pub buys: u32,
    pub coins: u32,
    pub potions: u32,
    pub bought: bool,
    pub piles: Vec<PilePosition>,
    pub trash: Vec<Card>,
    pub players: Vec<PlayerPosition>,
    pub boons: Option<CardDeck>,
    pub hexes: Option<CardDeck>,
    pub artifacts: Vec<(Card, Option<PlayerId>)>,
    pub prophecy: Option<(Card, u32)>,
    pub trade_route_mat: u32,
    pub landmark_vp: Vec<(Card, i32)>,
    pub sinister_plot: Vec<u32>,
    pub inventors_favors: Vec<(Card, u32)>,
    pub lasting: Vec<LastingPosition>,
    pub extra_turns: Vec<ExtraTurnPosition>,
}

/// The [`CardId`]s created for each zone by [`Game::from_position`], in the exact order
/// the caller supplied them.
#[derive(Clone, Debug, Default)]
pub struct PlacedCards {
    pub piles: BTreeMap<PileId, Vec<CardId>>,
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

impl Game {
    /// Builds a mid-game [`Game`] positioned at a phase-level turn decision (Action, Buy,
    /// or Night) and returns the created [`CardId`]s for each zone so a [`crate::Knowledge`]
    /// model can be attached. Tracing is enabled on the returned game.
    pub fn from_position(pos: Position) -> Result<(Game, PlacedCards), PositionError> {
        let turn_pc = match pos.phase {
            Phase::Action => 2,
            Phase::Buy => 3,
            Phase::Night => 5,
            other => return Err(PositionError::UnsupportedPhase(other)),
        };
        if pos.players.len() != pos.config.players as usize {
            return Err(PositionError::PlayerCount {
                config: pos.config.players,
                position: pos.players.len(),
            });
        }
        if pos.turn_player.index() >= pos.players.len() {
            return Err(PositionError::InvalidPlayer(pos.turn_player));
        }

        let mut g = crate::setup::build(pos.config)?;
        g.rng = ChaCha8Rng::seed_from_u64(pos.seed);

        // Preserve cards in setup holder piles (Way of the Mouse, Riverboat, Black Market).
        let mouse_card = g.ext.menagerie.mouse.map(|id| g.cards[id.index()]);
        let riverboat_card = g.ext.rising_sun.riverboat.map(|id| g.cards[id.index()]);
        let mut holder_cards: Vec<(usize, Vec<Card>)> = Vec::new();
        for (i, pile) in g.piles.iter().enumerate() {
            if pile.holder {
                let cards = pile.cards.iter().map(|&id| g.cards[id.index()]).collect();
                holder_cards.push((i, cards));
            }
        }
        let black_market_pile = g.ext.promos.black_market;
        let black_market_cards: Option<Vec<Card>> = black_market_pile.map(|pid| {
            g.piles[pid.index()]
                .cards
                .iter()
                .map(|&id| g.cards[id.index()])
                .collect()
        });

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

        let mut placed = PlacedCards {
            piles: BTreeMap::new(),
            trash: Vec::new(),
            players: vec![PlacedPlayer::default(); pos.players.len()],
        };

        // Populate non-holder piles from `pos.piles`.
        let mut matched_piles = vec![false; g.piles.len()];
        for pp in &pos.piles {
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
            let mut ids = Vec::with_capacity(pp.cards.len());
            for &card in &pp.cards {
                ids.push(g.create(card, Zone::Pile(pid)));
            }
            let pile = &mut g.piles[pid.index()];
            pile.vp_tokens = pp.vp_tokens;
            pile.debt_tokens = pp.debt_tokens;
            pile.embargo = pp.embargo;
            pile.trade_route = pp.trade_route;
            pile.tokens = pp.tokens.clone();
            if pile.in_supply && pile.cards.is_empty() {
                pile.emptied = 1;
            }
            placed.piles.insert(pid, ids);
        }

        // If Black Market is present and wasn't explicitly populated in `pos.piles`, restore it.
        if let (Some(pid), Some(cards)) = (black_market_pile, black_market_cards)
            && !matched_piles[pid.index()]
        {
            let mut ids = Vec::with_capacity(cards.len());
            for card in cards {
                ids.push(g.create(card, Zone::Pile(pid)));
            }
            placed.piles.insert(pid, ids);
        }

        // Populate Trash.
        for &card in &pos.trash {
            placed.trash.push(g.create(card, Zone::Trash));
        }

        // Populate each player's zones and state.
        let find_pile = |g: &Game, card: Card| -> Option<PileId> {
            g.piles
                .iter()
                .position(|p| !p.holder && !p.removed && p.card == card)
                .map(|i| PileId(i as u8))
        };
        for (i, pp) in pos.players.iter().enumerate() {
            let p = PlayerId(i as u8);
            let out = &mut placed.players[i];
            for &card in &pp.deck {
                out.deck.push(g.create(card, Zone::Deck(p)));
            }
            for &card in &pp.hand {
                out.hand.push(g.create(card, Zone::Hand(p)));
            }
            for &card in &pp.discard {
                out.discard.push(g.create(card, Zone::Discard(p)));
            }
            for &card in &pp.in_play {
                out.in_play.push(g.create(card, Zone::InPlay(p)));
            }
            for &card in &pp.set_aside {
                out.set_aside.push(g.create(card, Zone::SetAside(p)));
            }
            for (&mat, cards) in &pp.mats {
                let mut ids = Vec::with_capacity(cards.len());
                for &card in cards {
                    ids.push(g.create(card, Zone::Mat(p, mat)));
                }
                out.mats.insert(mat, ids);
            }

            let resolved_tokens: BTreeMap<Token, Option<PileId>> = pp
                .tokens
                .iter()
                .map(|(&tok, pile_card)| (tok, pile_card.and_then(|c| find_pile(&g, c))))
                .collect();

            let pl = &mut g.players[i];
            pl.vp_tokens = pp.vp_tokens;
            pl.coffers = pp.coffers;
            pl.villagers = pp.villagers;
            pl.favors = pp.favors;
            pl.debt = pp.debt;
            pl.pirate_ship = pp.pirate_ship;
            pl.projects = pp.projects.clone();
            pl.states = pp.states.clone();
            pl.boons_kept = pp.boons_kept.clone();
            pl.fates = pp.boons_kept.clone();
            pl.minus_card = pp.minus_card;
            pl.minus_coin = pp.minus_coin;
            pl.journey_face_up = pp.journey_face_up;
            pl.turns_taken = pp.turns_taken;
            pl.extra_turns_taken = pp.extra_turns_taken;
            pl.skip_turns = pp.skip_turns;
            pl.turns_skipped = pp.turns_skipped;
            pl.tokens = resolved_tokens;
        }

        // Boons / Hexes decks.
        if let Some(boons) = pos.boons {
            g.boons = boons;
        }
        if let Some(hexes) = pos.hexes {
            g.hexes = hexes;
        }

        // Artifacts.
        for (card, holder) in pos.artifacts {
            if let Some(slot) = g.artifacts.iter_mut().find(|(c, _)| *c == card) {
                slot.1 = holder;
            } else {
                g.artifacts.push((card, holder));
            }
        }

        // Prophecy suns.
        if let Some((card, suns)) = pos.prophecy {
            g.prophecy = Some((card, suns));
        }

        // Trade Route mat and per-set public state.
        g.trade_route_mat = pos.trade_route_mat;
        if !pos.landmark_vp.is_empty() {
            g.ext.empires.landmark_vp = pos.landmark_vp;
        }
        if g.landscapes.contains(&Card::MountainPass) {
            let start_provinces = match g.players.len() {
                2 => 8,
                3 | 4 => 12,
                5 => 15,
                _ => 18,
            };
            let current_provinces = g
                .supply_pile(Card::Province)
                .map_or(0, |pid| g.pile(pid).cards.len());
            if current_provinces < start_provinces {
                g.ext.empires.province_gained = true;
            }
        }
        if !pos.sinister_plot.is_empty() {
            g.ext.renaissance.plot = pos.sinister_plot;
        }
        if !pos.inventors_favors.is_empty() {
            g.ext.allies.inventors = pos
                .inventors_favors
                .iter()
                .filter_map(|&(card, n)| find_pile(&g, card).map(|pid| (pid, n)))
                .collect();
        }

        // Restore lasting effects.
        let mut claimed_in_play: Vec<CardId> = Vec::new();
        let mut claimed_set_aside: Vec<CardId> = Vec::new();
        for lp in &pos.lasting {
            let source = g.players[lp.owner.index()]
                .in_play
                .iter()
                .copied()
                .find(|&id| g.cards[id.index()] == lp.card && !claimed_in_play.contains(&id));
            if let Some(id) = source {
                claimed_in_play.push(id);
            }
            let keeps = if lp.keeps_in_play {
                source.into_iter().collect()
            } else {
                vec![]
            };
            let mut held_cards = Vec::with_capacity(lp.set_aside.len());
            for &sa_card in &lp.set_aside {
                if let Some(&id) = g.players[lp.owner.index()]
                    .set_aside
                    .iter()
                    .find(|&&id| g.cards[id.index()] == sa_card && !claimed_set_aside.contains(&id))
                {
                    claimed_set_aside.push(id);
                    held_cards.push(id);
                }
            }
            let data = Scratch {
                n: lp.count,
                cards: held_cards.clone(),
                ..Scratch::default()
            };
            let id = g.add_lasting(lp.card, lp.owner, source, keeps, lp.until, data);
            if !held_cards.is_empty()
                && let Some(l) = g.lasting.iter_mut().find(|l| l.id == id)
            {
                l.holds = held_cards;
            }
        }

        // Restore queued extra turns.
        for et in &pos.extra_turns {
            g.extra_turns.push_back(ExtraTurn {
                player: et.player,
                source: et.source,
                limit: et.limit,
                lasting: None,
                id: 0,
            });
        }

        // Configure current turn state.
        let mut turn = Turn::new(pos.turn_player);
        turn.phase = pos.phase;
        turn.extra = pos.extra;
        turn.actions = pos.actions;
        turn.buys = pos.buys;
        turn.coins = pos.coins;
        turn.potions = pos.potions;
        turn.bought = pos.bought;
        turn.previous = if pos.extra.is_some() {
            Some(pos.turn_player)
        } else if g.players.iter().any(|pl| pl.turns_taken > 0)
            && (g.players[pos.turn_player.index()].turns_taken > 1 || pos.turn_player.0 > 0)
        {
            Some(g.right_of(pos.turn_player))
        } else {
            None
        };
        // Record cards in the active player's in-play as played this turn.
        let in_play_ids = g.players[pos.turn_player.index()].in_play.clone();
        for id in in_play_ids {
            let card = g.card(id);
            let types = g.card_types(card);
            turn.played.push(card);
            turn.played_by.push(pos.turn_player);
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
        let next = g.left_of(pos.turn_player);
        g.stack = vec![
            Frame::Game { next, pc: 1 },
            Frame::Turn {
                player: pos.turn_player,
                pc: turn_pc,
            },
        ];
        g.run(Input::Start);

        match g.pending() {
            Some(d)
                if d.player == pos.turn_player
                    && matches!(d.kind, DecisionKind::Turn { phase, .. } if phase == pos.phase) => {
            }
            _ => {
                return Err(PositionError::DecisionMismatch {
                    expected: pos.phase,
                    player: pos.turn_player,
                });
            }
        }

        // Enable trace after setup so future moves during simulations update `Knowledge`.
        g.enable_trace();
        let _ = g.take_trace();

        Ok((g, placed))
    }
}
