//! Staging a position to test a ruling from: the cards named go where they are asked for,
//! and everything else is as at the start of a game.

use crate::event::Event;
use crate::game::{Phase, Zone};
use crate::position::{
    BasePosition, PilePosition, PlayerMeta, PlayerZones, PositionError, PositionTemplate,
    SampledCards,
};
use crate::{Card, CardDeck, CardId, Game, GameConfig, Kind, PlayerId, SetupError, Types, setup};
use rand::SeedableRng;
use rand_chacha::ChaCha8Rng;
use std::collections::BTreeMap;
use thiserror::Error;

/// A position in the middle of `player`'s turn.
#[derive(Clone, Debug)]
pub struct Stage {
    pub config: GameConfig,
    /// By seat; a seat missing here is as dealt.
    pub players: Vec<StagedPlayer>,
    pub trash: Vec<Card>,
    /// How many cards are left in a pile, by the card the pile is named after. Other piles
    /// have what a game would leave them: their starting cards less those staged elsewhere
    /// beyond what players start with.
    pub piles: BTreeMap<Card, usize>,
    /// The next Boons and Hexes, first to be drawn first; the rest follow, shuffled.
    pub boons: Vec<Card>,
    pub hexes: Vec<Card>,
    pub player: PlayerId,
    /// Action, Buy or Night.
    pub phase: Phase,
    pub actions: u32,
    pub buys: u32,
    pub coins: u32,
    pub potions: u32,
}

/// What a player has. `None` is what setup gave them.
#[derive(Clone, Debug, Default)]
pub struct StagedPlayer {
    /// Exactly the cards they own.
    pub zones: Option<PlayerZones>,
    pub vp_tokens: Option<i32>,
    pub coffers: Option<u32>,
    pub villagers: Option<u32>,
    pub favors: Option<u32>,
    pub debt: Option<u32>,
    pub projects: Vec<Card>,
    pub artifacts: Vec<Card>,
}

#[derive(Debug, Error)]
pub enum StageError {
    #[error(transparent)]
    Setup(#[from] SetupError),
    #[error(transparent)]
    Position(#[from] PositionError),
    #[error("{0} is not a card a player can have")]
    NotCard(Card),
    #[error("{0} is not in this game: add its pile, or a card that uses it, to the kingdom")]
    NotInGame(Card),
    #[error("there is no {0} pile in this game")]
    NoPile(Card),
    #[error("the {pile} pile holds at most {most} cards here, not {asked}")]
    PileSize {
        pile: Card,
        most: usize,
        asked: usize,
    },
    #[error("{0} is not a Boon or Hex left to draw in this game")]
    NoFate(Card),
    #[error("a player can't have the Projects or Artifacts asked for: {0}")]
    Belongings(Card),
}

impl Stage {
    /// `config`'s game at the start of the first player's turn, with everything as dealt.
    pub fn new(config: GameConfig) -> Stage {
        Stage {
            config,
            players: vec![],
            trash: vec![],
            piles: BTreeMap::new(),
            boons: vec![],
            hexes: vec![],
            player: PlayerId(0),
            phase: Phase::Action,
            actions: 1,
            buys: 1,
            coins: 0,
            potions: 0,
        }
    }
}

/// Moves each of `first` from wherever it is in `draw` (last is next) to be drawn in order.
fn stack(deck: &CardDeck, first: &[Card]) -> Result<CardDeck, StageError> {
    let mut deck = deck.clone();
    let mut top = vec![];
    for &card in first {
        let at = (deck.draw.iter().position(|&c| c == card)).ok_or(StageError::NoFate(card))?;
        top.push(deck.draw.remove(at));
    }
    deck.draw.extend(top.into_iter().rev());
    Ok(deck)
}

impl Game {
    /// Starts a game from `stage`, tracing it from the first card on. It goes on from the
    /// staged phase: nothing that happens at the start of a game or turn does.
    pub fn staged(stage: Stage) -> Result<Game, StageError> {
        let dealt = setup::build(stage.config.clone())?;
        let n = dealt.num_players();
        if stage.player.index() >= n {
            return Err(PositionError::InvalidPlayer(stage.player).into());
        }
        if stage.players.len() > n {
            return Err(PositionError::PlayerCount {
                config: n as u8,
                position: stage.players.len(),
            }
            .into());
        }
        let names = |ids: &[CardId]| -> Vec<Card> { ids.iter().map(|&c| dealt.card(c)).collect() };

        let mut starting: BTreeMap<Card, usize> = BTreeMap::new();
        for player in &dealt.players {
            for id in player.owned() {
                *starting.entry(dealt.card(id)).or_default() += 1;
            }
        }
        let mut players = vec![];
        let mut zones = vec![];
        let mut artifacts = dealt.artifacts.clone();
        let mut elsewhere: Vec<Card> = stage.trash.clone();
        for (i, was) in dealt.players.iter().enumerate() {
            let now = stage.players.get(i).cloned().unwrap_or_default();
            let mut projects = was.projects.clone();
            for &project in &now.projects {
                if project.kind() != Kind::Project
                    || !dealt.landscapes.contains(&project)
                    || projects.contains(&project)
                    || projects.len() == 2
                {
                    return Err(StageError::Belongings(project));
                }
                projects.push(project);
            }
            for &artifact in &now.artifacts {
                match artifacts.iter_mut().find(|(a, _)| *a == artifact) {
                    Some((_, holder)) if holder.is_none() => *holder = Some(PlayerId(i as u8)),
                    _ => return Err(StageError::Belongings(artifact)),
                }
            }
            players.push(PlayerMeta {
                vp_tokens: now.vp_tokens.unwrap_or(was.vp_tokens),
                coffers: now.coffers.unwrap_or(was.coffers),
                villagers: now.villagers.unwrap_or(was.villagers),
                favors: now.favors.unwrap_or(was.favors),
                debt: now.debt.unwrap_or(was.debt),
                projects,
                states: was.states.clone(),
                journey_face_up: was.journey_face_up,
                turns_taken: u32::from(i <= stage.player.index()),
                ..PlayerMeta::default()
            });
            let z = now.zones.unwrap_or_else(|| PlayerZones {
                deck: names(&was.deck),
                hand: names(&was.hand),
                ..PlayerZones::default()
            });
            elsewhere.extend(
                [&z.deck, &z.hand, &z.discard, &z.in_play]
                    .into_iter()
                    .chain(z.mats.values())
                    .flatten(),
            );
            zones.push(z);
        }
        for &card in &elsewhere {
            if card.kind() != Kind::Card || card.def().unimplemented {
                return Err(StageError::NotCard(card));
            }
            let home = card.def().pile.unwrap_or(card);
            let in_a_pile = (dealt.piles.iter())
                .any(|p| p.card == home || p.cards.iter().any(|&c| dealt.card(c) == card));
            // Shelters, Heirlooms and Zombies have no pile to come from.
            let pileless = card.is(Types::SHELTER | Types::HEIRLOOM | Types::ZOMBIE);
            if !in_a_pile && !pileless && !starting.contains_key(&card) {
                return Err(StageError::NotInGame(card));
            }
        }
        // Copies beyond what players start with come from the piles.
        let mut taken: BTreeMap<Card, usize> = BTreeMap::new();
        for &card in &elsewhere {
            *taken.entry(card).or_default() += 1;
        }
        for (card, n) in &mut taken {
            *n = n.saturating_sub(starting.get(card).copied().unwrap_or(0));
        }

        let mut piles = vec![];
        let mut asked = stage.piles;
        for pile in dealt.piles.iter().filter(|p| !p.holder && !p.removed) {
            // Top first, so that the copies taken are the topmost.
            let mut left: Vec<Card> = vec![];
            for card in names(&pile.cards).into_iter().rev() {
                match taken.get_mut(&card).filter(|n| **n > 0) {
                    Some(n) => *n -= 1,
                    None => left.push(card),
                }
            }
            if let Some(count) = asked.remove(&pile.card) {
                if count > left.len() {
                    return Err(StageError::PileSize {
                        pile: pile.card,
                        most: left.len(),
                        asked: count,
                    });
                }
                left.drain(..left.len() - count);
            }
            piles.push(PilePosition {
                card: pile.card,
                in_supply: pile.in_supply,
                count: left.len(),
                top: left.first().copied(),
                vp_tokens: pile.vp_tokens,
                debt_tokens: pile.debt_tokens,
                embargo: pile.embargo,
                trade_route: pile.trade_route,
                tokens: pile.tokens.clone(),
            });
        }
        if let Some(card) = asked.into_keys().next() {
            return Err(StageError::NoPile(card));
        }

        let mut trash = names(&dealt.trash);
        trash.extend(stage.trash);
        let sample = SampledCards {
            players: zones,
            boons: Some(stack(&dealt.boons, &stage.boons)?),
            hexes: Some(stack(&dealt.hexes, &stage.hexes)?),
        };
        let mut rng = ChaCha8Rng::seed_from_u64(stage.config.seed);
        let template = PositionTemplate::new(BasePosition {
            config: stage.config,
            turn_player: stage.player,
            phase: stage.phase,
            extra: None,
            actions: stage.actions,
            buys: stage.buys,
            coins: stage.coins,
            potions: stage.potions,
            bought: Some(false),
            piles,
            trash,
            players,
            artifacts,
            prophecy: dealt.prophecy,
            trade_route_mat: dealt.trade_route_mat,
            landmark_vp: vec![],
            sinister_plot: vec![],
            inventors_favors: vec![],
            lasting: vec![],
            infer_eot_from_in_play: false,
            extra_turns: vec![],
        })?;
        let (mut g, _) = template.place(&sample, &mut rng)?;
        g.enable_trace();
        g.start_log();
        g.emit(Event::TurnStart {
            player: stage.player,
            turn: 1,
            number: 1,
            extra: None,
        });
        g.run(crate::frame::Input::Start);
        Ok(g)
    }

    /// The names of the cards in `zone` in the order they lie, the bottom one first.
    pub fn names_in(&self, zone: Zone) -> Vec<Card> {
        let ids: &[CardId] = match zone {
            Zone::Deck(p) => &self.player(p).deck,
            Zone::Hand(p) => &self.player(p).hand,
            Zone::Discard(p) => &self.player(p).discard,
            Zone::InPlay(p) => &self.player(p).in_play,
            Zone::SetAside(p) => &self.player(p).set_aside,
            Zone::Looking(p) => &self.player(p).looking,
            Zone::Mat(p, mat) => self.player(p).mat(mat),
            Zone::Pile(id) => &self.pile(id).cards,
            Zone::Trash => self.trash(),
        };
        ids.iter().map(|&c| self.printed(c)).collect()
    }
}
