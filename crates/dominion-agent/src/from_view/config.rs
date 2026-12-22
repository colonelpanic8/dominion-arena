use super::{FromViewError, expand_counts, parse_card, parse_counts, parse_token};
use dominion_engine::{
    BasePosition, Card, Cost, ExtraLimit, ExtraTurnPosition, GameConfig, Kind, LastingSpec, Phase,
    PilePosition, PlayerId, PlayerMeta, Types, Until,
};
use dominion_protocol::view::{
    AgentDecision, AgentView, CardCount, CardDeckView, PlayerView, SetupRole,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub(super) struct FateDeckPlan {
    pub(super) pool: Vec<Card>,
    pub(super) count: usize,
    pub(super) discard: Vec<Card>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct FateDeckPlans {
    pub(super) boons: Option<FateDeckPlan>,
    pub(super) hexes: Option<FateDeckPlan>,
}

/// Reads `(phase, bought)` directly from `decision.phase` (populated by every producer
/// per `dominion_protocol::contract::PHASES`).
///
/// For Buy phase decisions, returns `Some(false)` when card-play options are present and
/// `None` otherwise so `dominion-engine` infers `bought` using `Game::card_types`.
pub(super) fn infer_phase_and_bought(
    d: &AgentDecision,
) -> Result<(Phase, Option<bool>), FromViewError> {
    let phase = match d.phase.as_deref() {
        Some("action") => Phase::Action,
        Some("buy") => Phase::Buy,
        Some("night") => Phase::Night,
        _ => return Err(FromViewError::NotTurnDecision),
    };
    if d.source.is_some() || d.ordered || d.name_any {
        return Err(FromViewError::NotTurnDecision);
    }
    if d.options.iter().any(|o| {
        matches!(
            o.action.as_str(),
            "trigger" | "mode" | "number" | "name" | "yes" | "pile"
        )
    }) {
        return Err(FromViewError::NotTurnDecision);
    }
    let bought = if phase == Phase::Buy {
        if d.options.iter().any(|o| o.action == "play") {
            Some(false)
        } else {
            None
        }
    } else {
        Some(false)
    };
    Ok((phase, bought))
}

fn has_any_shelter(view: &AgentView) -> bool {
    let check_counts = |counts: &CardCount| {
        counts
            .iter()
            .any(|(name, &n)| n > 0 && parse_card(name).is_ok_and(|c| c.is(Types::SHELTER)))
    };
    if check_counts(&view.trash.known) {
        return true;
    }
    for p in view.you.iter().chain(&view.opponents) {
        if check_counts(&p.owned.known)
            || check_counts(&p.hand.known)
            || check_counts(&p.in_play.known)
            || check_counts(&p.deck.known)
            || check_counts(&p.discard.known)
            || p.other_zones.values().any(|z| check_counts(&z.known))
            || p.uncertain.iter().any(|u| check_counts(&u.candidates))
        {
            return true;
        }
    }
    view.uncertain.iter().any(|u| check_counts(&u.candidates))
}

fn infer_config(view: &AgentView, num_players: u8) -> Result<GameConfig, FromViewError> {
    let mut landscapes = Vec::new();
    for lv in &view.landscapes {
        let card = parse_card(&lv.card)?;
        if !landscapes.contains(&card) {
            landscapes.push(card);
        }
    }

    let mut setup_choices: BTreeMap<Card, Vec<Card>> = BTreeMap::new();
    let mut added_by_setup: BTreeSet<Card> = BTreeSet::new();
    let mut druid_boons: Vec<Card> = Vec::new();

    for note in &view.notes {
        match (note.source.as_str(), note.setup) {
            ("Young Witch", Some(SetupRole::Bane)) | ("Young Witch", None)
                if note.pile.is_some() =>
            {
                let pile = parse_card(note.pile.as_deref().unwrap())?;
                setup_choices.insert(Card::YoungWitch, vec![pile]);
                added_by_setup.insert(pile);
            }
            ("Ferryman", Some(SetupRole::ExtraPile)) | ("Ferryman", None)
                if note.pile.is_some() =>
            {
                let pile = parse_card(note.pile.as_deref().unwrap())?;
                setup_choices.insert(Card::Ferryman, vec![pile]);
                added_by_setup.insert(pile);
            }
            ("Approaching Army", Some(SetupRole::ExtraPile)) | ("Approaching Army", None)
                if note.pile.is_some() =>
            {
                let pile = parse_card(note.pile.as_deref().unwrap())?;
                setup_choices.insert(Card::ApproachingArmy, vec![pile]);
                added_by_setup.insert(pile);
            }
            ("Obelisk", Some(SetupRole::ChosenPile)) | ("Obelisk", None) if note.pile.is_some() => {
                let pile = parse_card(note.pile.as_deref().unwrap())?;
                setup_choices.insert(Card::Obelisk, vec![pile]);
            }
            ("Way of the Mouse", _) if note.card.is_some() => {
                let card = parse_card(note.card.as_deref().unwrap())?;
                setup_choices.insert(Card::WayOfTheMouse, vec![card]);
            }
            ("Riverboat", _) if note.card.is_some() => {
                let card = parse_card(note.card.as_deref().unwrap())?;
                setup_choices.insert(Card::Riverboat, vec![card]);
            }
            ("Druid", _) if note.card.is_some() => {
                let card = parse_card(note.card.as_deref().unwrap())?;
                if !druid_boons.contains(&card) {
                    druid_boons.push(card);
                }
            }
            ("Inheritance", _) => {
                return Err(FromViewError::Unsupported("Inheritance state".into()));
            }
            ("Invest", _) => {
                return Err(FromViewError::Unsupported("Invest state".into()));
            }
            _ => {}
        }
    }
    if druid_boons.len() == 3 {
        setup_choices.insert(Card::Druid, druid_boons);
    }

    for pv in &view.supply {
        let pile_card = parse_card(&pv.card)?;
        for trait_name in &pv.traits {
            let trait_card = parse_card(trait_name)?;
            setup_choices.insert(trait_card, vec![pile_card]);
        }
    }

    let mut kingdom = Vec::new();
    for pv in &view.supply {
        if !pv.kingdom {
            continue;
        }
        let card = parse_card(&pv.card)?;
        if added_by_setup.contains(&card) {
            continue;
        }
        if !kingdom.contains(&card) {
            kingdom.push(card);
        }
    }

    let colonies = view.supply.iter().any(|p| p.card == "Colony");
    let shelters = has_any_shelter(view);

    let mut config = GameConfig::new(num_players, kingdom, 0);
    config.landscapes = landscapes;
    config.colonies = Some(colonies);
    config.shelters = Some(shelters);
    config.setup_choices = setup_choices;
    Ok(config)
}

fn plan_fate_deck(
    dv: &CardDeckView,
    kind: Kind,
    excluded: &[Card],
) -> Result<FateDeckPlan, FromViewError> {
    let discard: Vec<Card> = dv
        .discard
        .iter()
        .map(|s| parse_card(s))
        .collect::<Result<_, _>>()?;
    let pool: Vec<Card> = Card::ALL
        .iter()
        .copied()
        .filter(|c| c.kind() == kind && !discard.contains(c) && !excluded.contains(c))
        .collect();
    Ok(FateDeckPlan {
        pool,
        count: dv.count as usize,
        discard,
    })
}

fn parse_lasting_specs(view: &AgentView) -> Result<Vec<LastingSpec>, FromViewError> {
    let mut out = Vec::with_capacity(view.lasting.len());
    for lv in &view.lasting {
        let card = parse_card(&lv.card)?;
        let owner = PlayerId(lv.owner);
        let (until, includes_self) = match lv.until.as_str() {
            "end-of-turn" => (Some(Until::EndOfTurn), true),
            "start-of-turn" => (
                Some(Until::StartOfTurn(PlayerId(
                    lv.until_player.unwrap_or(lv.owner),
                ))),
                true,
            ),
            "removed" => (Some(Until::Removed), true),
            "official server lasting effect" => (None, false),
            other => {
                return Err(FromViewError::Unsupported(format!(
                    "lasting effect {} with until={other}",
                    lv.card
                )));
            }
        };
        let cards: Vec<Card> = lv
            .cards
            .iter()
            .map(|s| parse_card(s))
            .collect::<Result<_, _>>()?;
        out.push(LastingSpec {
            card,
            owner,
            until,
            cards,
            includes_self,
            count: lv.count,
        });
    }
    Ok(out)
}

pub(super) struct ParsedBase {
    pub base: BasePosition,
    pub fates: FateDeckPlans,
    pub expected_costs: Vec<(Card, Cost)>,
}

pub(super) fn parse_base_position(
    view: &AgentView,
    players: &[&PlayerView],
    turn_player: PlayerId,
    phase: Phase,
    bought: Option<bool>,
    decision: &AgentDecision,
) -> Result<ParsedBase, FromViewError> {
    let n = players.len();
    let config = infer_config(view, n as u8)?;

    if view.trash.unknown > 0 {
        return Err(FromViewError::Unsupported("unknown cards in trash".into()));
    }
    let trash = expand_counts(&parse_counts(&view.trash.known)?);

    let mut piles = Vec::with_capacity(view.supply.len() + view.non_supply.len());
    let mut expected_costs = Vec::new();
    for (pv, in_supply) in view
        .supply
        .iter()
        .map(|p| (p, true))
        .chain(view.non_supply.iter().map(|p| (p, false)))
    {
        let pile_card = parse_card(&pv.card)?;
        // Let `setup::build` keep hidden holder piles (like Black Market).
        if pv.hidden && pile_card == Card::BlackMarket {
            continue;
        }
        let top = pv.top.as_deref().map(parse_card).transpose()?;
        let tokens = pv
            .tokens
            .players
            .iter()
            .map(|pt| Ok((PlayerId(pt.player), parse_token(&pt.token)?)))
            .collect::<Result<Vec<_>, FromViewError>>()?;
        piles.push(PilePosition {
            card: pile_card,
            in_supply,
            count: pv.count as usize,
            top,
            vp_tokens: pv.tokens.vp,
            debt_tokens: pv.tokens.debt,
            embargo: pv.tokens.embargo,
            trade_route: pv.tokens.trade_route,
            tokens,
        });
        if in_supply
            && pv.count > 0
            && !pv.hidden
            && let Some(vc) = &pv.cost
        {
            expected_costs.push((
                pile_card,
                Cost {
                    coins: vc.coins as u8,
                    potions: vc.potions as u8,
                    debt: vc.debt as u8,
                },
            ));
        }
    }

    let mut player_metas = Vec::with_capacity(n);
    let mut all_boons_kept = Vec::new();
    for pv in players {
        let projects = pv
            .projects
            .iter()
            .map(|s| parse_card(s))
            .collect::<Result<Vec<_>, _>>()?;
        let states = pv
            .states
            .iter()
            .map(|s| parse_card(s))
            .collect::<Result<Vec<_>, _>>()?;
        let boons_kept = pv
            .boons
            .iter()
            .map(|s| parse_card(s))
            .collect::<Result<Vec<_>, _>>()?;
        all_boons_kept.extend_from_slice(&boons_kept);

        let mut tokens = BTreeMap::new();
        for (name, pile_opt) in &pv.adventure_tokens {
            let tok = parse_token(name)?;
            let pile_card = pile_opt.as_deref().map(parse_card).transpose()?;
            tokens.insert(tok, pile_card);
        }

        let counter = |k: &str| pv.counters.get(k).copied().unwrap_or(0).max(0) as u32;
        player_metas.push(PlayerMeta {
            vp_tokens: pv.tokens.vp_tokens,
            coffers: pv.tokens.coffers,
            villagers: pv.tokens.villagers,
            favors: pv.tokens.favors,
            debt: pv.tokens.debt,
            pirate_ship: pv.tokens.pirate_ship,
            projects,
            states,
            boons_kept,
            minus_card: pv.tokens.minus_card,
            minus_coin: pv.tokens.minus_coin,
            journey_face_up: pv.tokens.journey_face_up.unwrap_or(true),
            turns_taken: pv.turns_taken.unwrap_or(1),
            extra_turns_taken: counter("extraTurnsTaken"),
            skip_turns: counter("skipTurns"),
            turns_skipped: counter("turnsSkipped"),
            tokens,
        });
    }

    let mut boon_excluded = all_boons_kept;
    if let Some(druid) = config.setup_choices.get(&Card::Druid) {
        boon_excluded.extend_from_slice(druid);
    }
    let fates = FateDeckPlans {
        boons: view
            .boons
            .as_ref()
            .map(|b| plan_fate_deck(b, Kind::Boon, &boon_excluded))
            .transpose()?,
        hexes: view
            .hexes
            .as_ref()
            .map(|h| plan_fate_deck(h, Kind::Hex, &[]))
            .transpose()?,
    };

    let artifacts = view
        .artifacts
        .iter()
        .map(|a| Ok((parse_card(&a.card)?, a.holder.map(PlayerId))))
        .collect::<Result<Vec<_>, FromViewError>>()?;

    let prophecy = view
        .landscapes
        .iter()
        .find_map(|l| l.suns.map(|s| (l.card.as_str(), s)))
        .map(|(name, suns)| Ok::<_, FromViewError>((parse_card(name)?, suns)))
        .transpose()?;

    let trade_route_mat = if view.supply.iter().any(|p| p.card == "Trade Route") {
        let victory_piles = view
            .supply
            .iter()
            .filter(|p| p.types.iter().any(|t| t == "Victory"))
            .count() as u32;
        let remaining = view.supply.iter().filter(|p| p.tokens.trade_route).count() as u32;
        victory_piles.saturating_sub(remaining)
    } else {
        0
    };

    let landmark_vp = view
        .landscapes
        .iter()
        .filter_map(|l| l.vp.map(|vp| (l.card.as_str(), vp)))
        .map(|(name, vp)| Ok((parse_card(name)?, vp)))
        .collect::<Result<Vec<_>, FromViewError>>()?;

    let mut sinister_plot = vec![0u32; n];
    let mut has_plot = false;
    let mut inventors_favors = Vec::new();
    for note in &view.notes {
        if note.source == "Sinister Plot"
            && let Some(p) = note.player
            && (p as usize) < n
        {
            sinister_plot[p as usize] = note.count.max(0) as u32;
            has_plot = true;
        } else if note.source == "Family of Inventors"
            && let Some(pile) = &note.pile
        {
            inventors_favors.push((parse_card(pile)?, note.count.max(0) as u32));
        }
    }

    let extra_turns = view
        .extra_turns
        .iter()
        .map(|et| {
            let source = parse_card(&et.source)?;
            let limit = if source == Card::SeizeTheDay {
                ExtraLimit::None
            } else {
                ExtraLimit::ThirdInARow
            };
            Ok(ExtraTurnPosition {
                player: PlayerId(et.player),
                source,
                limit,
            })
        })
        .collect::<Result<Vec<_>, FromViewError>>()?;

    let lasting = parse_lasting_specs(view)?;
    // dominion.games omits EndOfTurn lasting effects from `view.lasting` and represents
    // turn decisions with `kind != "turn"`.
    let infer_eot_from_in_play = decision.kind != "turn";
    let extra = view.turn.extra.as_deref().map(parse_card).transpose()?;

    let base = BasePosition {
        config,
        turn_player,
        phase,
        extra,
        actions: view.turn.actions.unwrap_or(0),
        buys: view.turn.buys.unwrap_or(0),
        coins: view.turn.coins.unwrap_or(0),
        potions: view.turn.potions.unwrap_or(0),
        bought,
        piles,
        trash,
        players: player_metas,
        artifacts,
        prophecy,
        trade_route_mat,
        landmark_vp,
        sinister_plot: if has_plot { sinister_plot } else { vec![] },
        inventors_favors,
        lasting,
        infer_eot_from_in_play,
        extra_turns,
    };

    Ok(ParsedBase {
        base,
        fates,
        expected_costs,
    })
}
