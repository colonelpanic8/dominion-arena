//! Reconstructing playable, determinized [`Table`]s from an [`AgentView`].
//!
//! Given a seat's view at a phase-level turn decision (Action, Buy, or Night),
//! [`Determinizer::from_view`] parses and validates the view once, runs `setup::build`
//! once to build a reusable template, and solves the seat's uncertain-card constraints.
//! Calling [`Determinizer::sample`] repeatedly with fresh RNGs then cheaply clones the
//! template and samples hidden cards, RNG state, and [`Knowledge`] for independent
//! determinizations whose projected views for the deciding seat agree.
//!
//! [`Table::from_view`] is a single-shot convenience wrapper around
//! [`Determinizer::from_view`] + [`Determinizer::sample`].

mod config;
mod knowledge;
mod zones;

use crate::Table;
use dominion_engine::{
    Card, CardDeck, Cost, Mat, PlayerId, PositionError, PositionTemplate, SampledCards, Token,
};
use dominion_protocol::view::{AgentDecision, AgentView, CardCount, PlayerView};
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};
use std::collections::BTreeMap;
use thiserror::Error;

use self::config::{FateDeckPlan, FateDeckPlans, infer_phase_and_bought, parse_base_position};
use self::knowledge::build_knowledge;
use self::zones::ZonePlan;

#[derive(Debug, Error)]
pub enum FromViewError {
    #[error("game is not running")]
    NotRunning,
    #[error("view has no seat (spectating)")]
    NoSeat,
    #[error("view has no open decision")]
    NoDecision,
    #[error("not a phase-level turn decision")]
    NotTurnDecision,
    #[error("unknown card or landscape: {0}")]
    UnknownCard(String),
    #[error("unsupported state: {0}")]
    Unsupported(String),
    #[error("inconsistent view state: {0}")]
    Inconsistent(String),
    #[error("position error: {0}")]
    Position(#[from] PositionError),
}

impl FromViewError {
    fn from_position(err: PositionError) -> FromViewError {
        match err {
            PositionError::UnsupportedLasting(card) => {
                FromViewError::Unsupported(format!("lasting effect {card}"))
            }
            PositionError::UntrackedSetAside(player) => {
                FromViewError::Unsupported(format!("untracked set-aside cards for {player}"))
            }
            other => FromViewError::Position(other),
        }
    }
}

/// Reusable determinizer for one [`AgentView`] decision point.
///
/// Parsing, validation, uncertain-group solving, `setup::build`, and cost verification all
/// run once in [`Determinizer::from_view`]. Each call to [`Determinizer::sample`] clones
/// the pre-built [`PositionTemplate`] and samples hidden cards and RNG state cheaply.
#[derive(Clone, Debug)]
pub struct Determinizer {
    id: String,
    seat: PlayerId,
    names: Vec<String>,
    template: PositionTemplate,
    zones: ZonePlan,
    fates: FateDeckPlans,
}

impl Determinizer {
    /// Parses, validates, and prepares a reusable [`Determinizer`] from `view`.
    pub fn from_view(view: &AgentView) -> Result<Determinizer, FromViewError> {
        if !view.game.running {
            return Err(FromViewError::NotRunning);
        }
        let seat = PlayerId(view.seat.ok_or(FromViewError::NoSeat)?);
        let you = view.you.as_ref().ok_or(FromViewError::NoSeat)?;
        let decision = view.decision.as_ref().ok_or(FromViewError::NoDecision)?;
        if decision.player.is_some_and(|p| p != seat.0) {
            return Err(FromViewError::NotTurnDecision);
        }
        let turn_player = PlayerId(view.turn.player.ok_or(FromViewError::NotTurnDecision)?);
        if turn_player != seat {
            return Err(FromViewError::NotTurnDecision);
        }

        let (phase, bought) = infer_phase_and_bought(decision)?;

        // Gather all players sorted by seat index 0..n.
        let mut players: Vec<&PlayerView> =
            std::iter::once(you).chain(view.opponents.iter()).collect();
        players.sort_by_key(|p| p.index);
        let n = players.len();
        if !(2..=6).contains(&n)
            || players
                .iter()
                .enumerate()
                .any(|(i, p)| p.index as usize != i)
        {
            return Err(FromViewError::Inconsistent(
                "player indices do not form 0..n".into(),
            ));
        }

        // Fallback card for `owned.unknown` slots (e.g. unseen Ruins): prefer Ruins if present.
        let fallback_card = if view.supply.iter().any(|p| p.card == "Ruins") {
            Card::AbandonedMine
        } else {
            Card::Copper
        };

        let zones = ZonePlan::from_view(view, &players, seat.index(), fallback_card)?;
        let parsed = parse_base_position(view, &players, turn_player, phase, bought, decision)?;

        let template = PositionTemplate::new(parsed.base).map_err(FromViewError::from_position)?;
        let names = players.iter().map(|p| p.name.clone()).collect();
        let id = view.game.id.clone().unwrap_or_else(|| "from-view".into());

        let det = Determinizer {
            id,
            seat,
            names,
            template,
            zones,
            fates: parsed.fates,
        };

        // Run one deterministic probe instantiation to eagerly validate lasting effects,
        // set-aside tracking, decision matching, and Supply pile costs before sampling.
        let mut probe_rng = StdRng::seed_from_u64(0);
        let (probe_game, _) = det.instantiate_game(&mut probe_rng)?;
        verify_supply_costs(&probe_game, &parsed.expected_costs)?;

        Ok(det)
    }

    /// Samples one playable, determinized [`Table`] consistent with the seat's view.
    pub fn sample(&self, rng: &mut impl Rng) -> Result<Table, FromViewError> {
        let (sampled_zones, viewer_groups) = self.zones.sample(rng);
        let sample = SampledCards {
            players: sampled_zones,
            boons: self.fates.boons.as_ref().map(|p| sample_fate_deck(p, rng)),
            hexes: self.fates.hexes.as_ref().map(|p| sample_fate_deck(p, rng)),
        };
        let (game, placed) = self
            .template
            .instantiate(&sample, rng)
            .map_err(FromViewError::from_position)?;
        let knowledge = build_knowledge(&game, &placed, self.seat, &viewer_groups);
        Ok(Table::from_parts(
            self.id.clone(),
            game,
            knowledge,
            self.names.clone(),
        ))
    }

    fn instantiate_game(
        &self,
        rng: &mut impl Rng,
    ) -> Result<(dominion_engine::Game, dominion_engine::PlacedCards), FromViewError> {
        let (sampled_zones, _) = self.zones.sample(rng);
        let sample = SampledCards {
            players: sampled_zones,
            boons: self.fates.boons.as_ref().map(|p| sample_fate_deck(p, rng)),
            hexes: self.fates.hexes.as_ref().map(|p| sample_fate_deck(p, rng)),
        };
        self.template
            .instantiate(&sample, rng)
            .map_err(FromViewError::from_position)
    }
}

fn sample_fate_deck(plan: &FateDeckPlan, rng: &mut impl Rng) -> CardDeck {
    let mut draw = plan.pool.clone();
    draw.shuffle(rng);
    draw.truncate(plan.count);
    CardDeck {
        draw,
        discard: plan.discard.clone(),
    }
}

fn verify_supply_costs(
    game: &dominion_engine::Game,
    expected_costs: &[(Card, Cost)],
) -> Result<(), FromViewError> {
    for &(pile_card, expected) in expected_costs {
        let Some(pid) = game.supply_pile(pile_card) else {
            continue;
        };
        let actual = match game.pile_top(pid) {
            Some(top) => game.cost_of(top),
            None => game.cost(pile_card),
        };
        if actual != expected {
            return Err(FromViewError::Unsupported(format!(
                "cost mismatch on {pile_card}: view has {expected}, reconstructed has {actual}",
            )));
        }
    }
    Ok(())
}

impl Table {
    /// Reconstructs a playable, determinized [`Table`] from an [`AgentView`] at a
    /// phase-level turn decision (Action, Buy, or Night).
    ///
    /// When sampling multiple worlds from the same view, prefer [`Determinizer::from_view`]
    /// followed by repeated [`Determinizer::sample`] calls to avoid repeating parsing and
    /// `setup::build`.
    pub fn from_view(view: &AgentView, rng: &mut impl Rng) -> Result<Table, FromViewError> {
        Determinizer::from_view(view)?.sample(rng)
    }
}

/// Maps option indices chosen in a reconstructed engine decision back to the caller's
/// [`AgentView`] decision (whose option indices and grouping may differ on producers such
/// as dominion.games).
pub fn map_answer_to_view(
    engine_decision: &AgentDecision,
    view_decision: &AgentDecision,
    indices: &[u32],
) -> Option<Vec<u32>> {
    let mut out = Vec::with_capacity(indices.len());
    for &idx in indices {
        let eo = engine_decision.options.iter().find(|o| o.index == idx)?;
        let vo = match eo.action.as_str() {
            "play" => view_decision
                .options
                .iter()
                .find(|o| o.action == "play" && o.card == eo.card && o.zone == eo.zone)
                .or_else(|| {
                    view_decision
                        .options
                        .iter()
                        .find(|o| o.action == "play" && o.card == eo.card)
                }),
            "buy" => view_decision.options.iter().find(|o| {
                matches!(o.action.as_str(), "buy" | "buy-landscape") && o.card == eo.card
            }),
            "buy-landscape" => view_decision
                .options
                .iter()
                .find(|o| matches!(o.action.as_str(), "buy" | "buy-landscape") && o.card == eo.card)
                .or_else(|| {
                    view_decision
                        .options
                        .iter()
                        .find(|o| o.action == "select" && o.card == eo.card)
                }),
            "end-phase" => view_decision
                .options
                .iter()
                .find(|o| o.action == "end-phase" && o.label != "Force end turn")
                .or_else(|| {
                    view_decision
                        .options
                        .iter()
                        .find(|o| o.action == "end-phase")
                })
                .or_else(|| view_decision.options.iter().find(|o| o.action == "decline")),
            "pay-debt" => view_decision
                .options
                .iter()
                .find(|o| o.action == "pay-debt" && o.value == eo.value),
            // dominion.games spends one Coffers a click, with no amount.
            "spend-coffers" => view_decision.options.iter().find(|o| {
                o.action == "spend-coffers" && o.value.unwrap_or(1) == eo.value.unwrap_or(1)
            }),
            "spend-villager" => view_decision.options.iter().find(|o| o.action == eo.action),
            _ => view_decision
                .options
                .iter()
                .find(|o| o.action == eo.action && o.card == eo.card && o.label == eo.label),
        }?;
        out.push(vo.index);
    }
    Some(out)
}

pub(super) fn parse_card(name: &str) -> Result<Card, FromViewError> {
    Card::from_name(name)
        .or_else(|| {
            name.split_once('/')
                .and_then(|(first, _)| Card::from_name(first.trim()))
        })
        .ok_or_else(|| FromViewError::UnknownCard(name.to_string()))
}

pub(super) fn parse_token(name: &str) -> Result<Token, FromViewError> {
    match name {
        "+card" => Ok(Token::PlusCard),
        "+action" => Ok(Token::PlusAction),
        "+buy" => Ok(Token::PlusBuy),
        "+coin" => Ok(Token::PlusCoin),
        "-cost" => Ok(Token::MinusCost),
        "trashing" => Ok(Token::Trashing),
        "estate" => Ok(Token::Estate),
        other => Err(FromViewError::Unsupported(format!("unknown token {other}"))),
    }
}

pub(super) fn parse_mat(name: &str) -> Option<Mat> {
    match name {
        "tavern" => Some(Mat::Tavern),
        "island" => Some(Mat::Island),
        "nativeVillage" => Some(Mat::NativeVillage),
        "exile" => Some(Mat::Exile),
        _ => None,
    }
}

pub(super) fn parse_counts(counts: &CardCount) -> Result<BTreeMap<Card, u32>, FromViewError> {
    let mut out = BTreeMap::new();
    for (name, &n) in counts {
        if n > 0 {
            *out.entry(parse_card(name)?).or_default() += n;
        }
    }
    Ok(out)
}

pub(super) fn expand_counts(counts: &BTreeMap<Card, u32>) -> Vec<Card> {
    let mut out = Vec::new();
    for (&card, &n) in counts {
        for _ in 0..n {
            out.push(card);
        }
    }
    out
}

pub(super) fn total_counts(counts: &BTreeMap<Card, u32>) -> u32 {
    counts.values().copied().sum()
}

pub(super) fn subtract_counts(
    from: &BTreeMap<Card, u32>,
    sub: &BTreeMap<Card, u32>,
) -> Option<BTreeMap<Card, u32>> {
    let mut out = from.clone();
    for (&card, &n) in sub {
        let entry = out.get_mut(&card)?;
        if *entry < n {
            return None;
        }
        *entry -= n;
        if *entry == 0 {
            out.remove(&card);
        }
    }
    Some(out)
}
