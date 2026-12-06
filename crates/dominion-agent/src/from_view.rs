//! Reconstructing a playable, determinized [`Table`] from an [`AgentView`].
//!
//! Given a seat's view at a phase-level turn decision (Action, Buy, or Night), builds a
//! mid-game [`Game`] and [`Knowledge`] matching everything the seat observes and randomly
//! sampling hidden cards consistent with its knowledge. Calling [`Table::from_view`]
//! repeatedly with fresh RNGs yields independent determinizations whose projected views
//! for the deciding seat agree.

use crate::Table;
use dominion_engine::{
    Card, CardDeck, CardId, Cost, ExtraLimit, ExtraTurnPosition, Game, GameConfig, Kind, Knowledge,
    KnowledgeGroup, LastingPosition, Mat, Phase, PileId, PilePosition, PlacedCards, PlacedPlayer,
    PlayerId, PlayerPosition, Position, PositionError, Token, Types, Until,
};
use dominion_protocol::view::{
    AgentDecision, AgentView, CardCount, CardDeckView, PileKind, PileView, PlayerView, SetupRole,
    Uncertain, ZoneView,
};
use rand::Rng;
use rand::seq::SliceRandom;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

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

/// Duration cards whose lasting effect stores no custom `Scratch` state (created with
/// `Scratch::default()`).
const PLAIN_DURATIONS: &[Card] = &[
    Card::Astrolabe,
    Card::Barge,
    Card::BridgeTroll,
    Card::CabinBoy,
    Card::Caravan,
    Card::CaravanGuard,
    Card::Champion,
    Card::Cobbler,
    Card::Conjurer,
    Card::Corsair,
    Card::Crew,
    Card::DenOfSin,
    Card::Dungeon,
    Card::Enchantress,
    Card::FishingVillage,
    Card::Frigate,
    Card::Gatekeeper,
    Card::GhostTown,
    Card::Guardian,
    Card::HauntedWoods,
    Card::Hireling,
    Card::Importer,
    Card::Lighthouse,
    Card::MerchantShip,
    Card::Monkey,
    Card::Pirate,
    Card::Quartermaster,
    Card::Raider,
    Card::Rope,
    Card::Sailor,
    Card::SeaWitch,
    Card::SwampHag,
    Card::Tactician,
    Card::TidePools,
    Card::VillageGreen,
    Card::Warlord,
    Card::Wharf,
];

/// End-of-turn lasting effects whose `Scratch` is empty (cost modifiers, etc.).
const PLAIN_END_OF_TURN: &[Card] = &[
    Card::Bridge,
    Card::Coppersmith,
    Card::Inventor,
    Card::Quarry,
];

fn parse_card(name: &str) -> Result<Card, FromViewError> {
    Card::from_name(name)
        .or_else(|| {
            name.split_once('/')
                .and_then(|(first, _)| Card::from_name(first.trim()))
        })
        .ok_or_else(|| FromViewError::UnknownCard(name.to_string()))
}

fn parse_token(name: &str) -> Result<Token, FromViewError> {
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

fn parse_mat(name: &str) -> Option<Mat> {
    match name {
        "tavern" => Some(Mat::Tavern),
        "island" => Some(Mat::Island),
        "nativeVillage" => Some(Mat::NativeVillage),
        "exile" => Some(Mat::Exile),
        _ => None,
    }
}

fn is_shelter(card: Card) -> bool {
    matches!(card, Card::Hovel | Card::Necropolis | Card::OvergrownEstate)
}

fn parse_counts(counts: &CardCount) -> Result<BTreeMap<Card, u32>, FromViewError> {
    let mut out = BTreeMap::new();
    for (name, &n) in counts {
        if n > 0 {
            *out.entry(parse_card(name)?).or_default() += n;
        }
    }
    Ok(out)
}

fn expand_counts(counts: &BTreeMap<Card, u32>) -> Vec<Card> {
    let mut out = Vec::new();
    for (&card, &n) in counts {
        for _ in 0..n {
            out.push(card);
        }
    }
    out
}

fn total_counts(counts: &BTreeMap<Card, u32>) -> u32 {
    counts.values().copied().sum()
}

fn subtract_counts(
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

/// Checks whether a card in `you`'s hand is playable as a Treasure under current effects.
fn is_hand_treasure(view: &AgentView, you: &PlayerView, card: Card) -> bool {
    if card.is(Types::TREASURE) {
        return true;
    }
    if card == Card::Curse
        && view
            .supply
            .iter()
            .chain(&view.non_supply)
            .any(|p| p.card == "Charlatan")
    {
        return true;
    }
    if you.projects.iter().any(|p| p == "Capitalism")
        && card.is(Types::ACTION)
        && card.text().contains("+$")
    {
        return true;
    }
    false
}

/// Infers `(phase, bought)` for a phase-level turn decision on either Arena or
/// dominion.games views.
fn infer_phase(
    view: &AgentView,
    you: &PlayerView,
    d: &AgentDecision,
) -> Result<(Phase, bool), FromViewError> {
    // Arena views tag phase-level decisions directly.
    if d.kind == "turn" {
        let phase_str = d
            .phase
            .as_deref()
            .or(view.turn.phase.as_deref())
            .ok_or(FromViewError::NotTurnDecision)?;
        let phase = match phase_str {
            "action" => Phase::Action,
            "buy" => Phase::Buy,
            "night" => Phase::Night,
            _ => return Err(FromViewError::NotTurnDecision),
        };
        let bought = if phase == Phase::Buy {
            infer_bought(view, you, d)
        } else {
            false
        };
        return Ok((phase, bought));
    }

    // dominion.games views omit `turn.phase` and represent turn decisions as single- or
    // multi-group questions with `source: None`.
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

    let has_buy = d.options.iter().any(|o| o.action == "buy");
    let has_autoplay = d.options.iter().any(|o| o.label == "Autoplay Treasures");
    let has_villager = d.options.iter().any(|o| o.action == "spend-villager");
    let end_labels: Vec<&str> = d
        .options
        .iter()
        .filter(|o| o.action == "end-phase")
        .map(|o| o.label.as_str())
        .collect();

    let phase = if d.purpose == "turn"
        || has_buy
        || has_autoplay
        || end_labels
            .iter()
            .any(|l| matches!(*l, "End Buys" | "No Treasures"))
    {
        Phase::Buy
    } else if has_villager || end_labels.contains(&"End Actions") {
        Phase::Action
    } else if !end_labels.is_empty() {
        let play_cards: Vec<Card> = d
            .options
            .iter()
            .filter(|o| o.action == "play")
            .filter_map(|o| o.card.as_deref())
            .filter_map(|name| parse_card(name).ok())
            .collect();
        if play_cards.iter().any(|c| c.is(Types::NIGHT)) {
            Phase::Night
        } else if play_cards
            .iter()
            .any(|c| c.is(Types::ACTION) && !c.is(Types::TREASURE))
        {
            Phase::Action
        } else if play_cards.iter().any(|c| c.is(Types::TREASURE)) {
            Phase::Buy
        } else if play_cards.iter().any(|c| c.is(Types::ACTION)) {
            Phase::Action
        } else {
            return Err(FromViewError::NotTurnDecision);
        }
    } else {
        return Err(FromViewError::NotTurnDecision);
    };

    let bought = if phase == Phase::Buy {
        infer_bought(view, you, d)
    } else {
        false
    };
    Ok((phase, bought))
}

fn infer_bought(view: &AgentView, you: &PlayerView, d: &AgentDecision) -> bool {
    if d.options
        .iter()
        .any(|o| o.action == "play" || o.label == "Autoplay Treasures")
    {
        return false;
    }
    you.hand
        .known
        .keys()
        .filter_map(|name| parse_card(name).ok())
        .any(|card| is_hand_treasure(view, you, card))
}

/// Checks if any Shelter appears anywhere in the view.
fn has_any_shelter(view: &AgentView) -> bool {
    let check_counts = |counts: &CardCount| {
        counts
            .iter()
            .any(|(name, &n)| n > 0 && parse_card(name).is_ok_and(is_shelter))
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
    false
}

/// Extracts `GameConfig` from the view's supply, landscapes, and setup notes.
fn infer_config(view: &AgentView, num_players: u8, seed: u64) -> Result<GameConfig, FromViewError> {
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

    let mut config = GameConfig::new(num_players, kingdom, seed);
    config.landscapes = landscapes;
    config.colonies = Some(colonies);
    config.shelters = Some(shelters);
    config.setup_choices = setup_choices;
    Ok(config)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum PZone {
    Deck,
    Hand,
    Discard,
    InPlay,
    SetAside,
    Mat(Mat),
}

impl PZone {
    fn from_name(name: &str) -> Option<PZone> {
        match name {
            "deck" => Some(PZone::Deck),
            "hand" => Some(PZone::Hand),
            "discard" => Some(PZone::Discard),
            "inPlay" => Some(PZone::InPlay),
            "setAside" => Some(PZone::SetAside),
            other => parse_mat(other).map(PZone::Mat),
        }
    }
}

struct ZoneSummary {
    count: u32,
    known: BTreeMap<Card, u32>,
    unknown: u32,
}

/// Output of determinizing one player's zones: the placed cards per zone plus the
/// indices of uncertain groups for the viewer's `Knowledge`.
struct DeterminizedPlayer {
    zones: BTreeMap<PZone, Vec<Card>>,
    /// Groups of `(PZone, index_within_zone)` that are indistinguishable to the viewer,
    /// along with whether the viewer knows their exact multiset.
    viewer_groups: Vec<(Vec<(PZone, usize)>, bool)>,
}

/// Computes the pigeonhole guaranteed counts in a zone holding `n` cards out of a group
/// of `total` cards with multiset `candidates`.
fn pigeonhole(candidates: &BTreeMap<Card, u32>, total: u32, n: u32) -> (BTreeMap<Card, u32>, u32) {
    let mut guaranteed = BTreeMap::new();
    let mut sum = 0u32;
    let elsewhere = total.saturating_sub(n);
    for (&card, &k) in candidates {
        let at_least = k.saturating_sub(elsewhere);
        if at_least > 0 {
            guaranteed.insert(card, at_least);
            sum += at_least;
        }
    }
    (guaranteed, sum)
}

struct ZonePart {
    zone: PZone,
    count: u32,
    pigeonhole: BTreeMap<Card, u32>,
}

struct ZoneCandidates {
    zone: PZone,
    options: Vec<(u32, BTreeMap<Card, u32>)>,
}

struct SolvedUncertain {
    candidates: BTreeMap<Card, u32>,
    parts: Vec<ZonePart>,
}

/// Attempts to solve for the exact number of cards `n_z` from `u` in each zone of `u.zones`
/// (exact inverse of `Mind::summarize`'s pigeonhole projection).
fn solve_uncertain_sizes(
    u: &Uncertain,
    candidates: &BTreeMap<Card, u32>,
    zones: &BTreeMap<PZone, ZoneSummary>,
) -> Option<Vec<ZonePart>> {
    if u.outside != 0 || u.unknown != 0 || total_counts(candidates) != u.count {
        return None;
    }
    let mut per_zone_options: Vec<ZoneCandidates> = Vec::new();
    for zname in &u.zones {
        let pz = PZone::from_name(zname)?;
        let zs = zones.get(&pz)?;
        let mut options = Vec::new();
        for n in 1..=zs.count.min(u.count) {
            let (pig, pig_sum) = pigeonhole(candidates, u.count, n);
            if n.saturating_sub(pig_sum) == zs.unknown && subtract_counts(&zs.known, &pig).is_some()
            {
                options.push((n, pig));
            }
        }
        if options.is_empty() {
            return None;
        }
        per_zone_options.push(ZoneCandidates { zone: pz, options });
    }

    // Small backtracking search over zone counts summing to `u.count` (typically 2-3 zones).
    fn search(
        idx: usize,
        remaining: u32,
        opts: &[ZoneCandidates],
        chosen: &mut Vec<ZonePart>,
    ) -> bool {
        if idx == opts.len() {
            return remaining == 0;
        }
        let zc = &opts[idx];
        for (n, pig) in &zc.options {
            if *n <= remaining {
                chosen.push(ZonePart {
                    zone: zc.zone,
                    count: *n,
                    pigeonhole: pig.clone(),
                });
                if search(idx + 1, remaining - *n, opts, chosen) {
                    return true;
                }
                chosen.pop();
            }
        }
        false
    }

    let mut chosen = Vec::with_capacity(per_zone_options.len());
    if search(0, u.count, &per_zone_options, &mut chosen) {
        Some(chosen)
    } else {
        None
    }
}

/// Determinizes all zones of player `pv` consistent with `pv`'s known counts and
/// uncertain groups, using `rng`.
fn determinize_player(
    pv: &PlayerView,
    is_viewer: bool,
    fallback_card: Card,
    rng: &mut impl Rng,
) -> Result<DeterminizedPlayer, FromViewError> {
    if pv.other_zones.get("looking").is_some_and(|z| z.count > 0) {
        return Err(FromViewError::Unsupported(
            "cards currently being looked at".into(),
        ));
    }

    let mut summaries: BTreeMap<PZone, ZoneSummary> = BTreeMap::new();
    let mut insert_zone = |pz: PZone, zv: &ZoneView| -> Result<(), FromViewError> {
        let known = parse_counts(&zv.known)?;
        if total_counts(&known) + zv.unknown != zv.count {
            return Err(FromViewError::Inconsistent(format!(
                "zone {pz:?} count {} != known {} + unknown {}",
                zv.count,
                total_counts(&known),
                zv.unknown
            )));
        }
        summaries.insert(
            pz,
            ZoneSummary {
                count: zv.count,
                known,
                unknown: zv.unknown,
            },
        );
        Ok(())
    };

    insert_zone(PZone::Hand, &pv.hand)?;
    insert_zone(PZone::InPlay, &pv.in_play)?;
    insert_zone(PZone::Discard, &pv.discard)?;
    for (name, zv) in &pv.other_zones {
        if zv.count == 0 {
            continue;
        }
        let pz = PZone::from_name(name)
            .ok_or_else(|| FromViewError::Unsupported(format!("unknown zone {name}")))?;
        insert_zone(pz, zv)?;
    }
    {
        let deck_known = parse_counts(&pv.deck.known)?;
        if total_counts(&deck_known) + pv.deck.unknown != pv.deck.count {
            return Err(FromViewError::Inconsistent(format!(
                "deck count {} != known {} + unknown {}",
                pv.deck.count,
                total_counts(&deck_known),
                pv.deck.unknown
            )));
        }
        summaries.insert(
            PZone::Deck,
            ZoneSummary {
                count: pv.deck.count,
                known: deck_known,
                unknown: pv.deck.unknown,
            },
        );
    }

    // Try exact disjoint-uncertain determinization first (preserves exact hypergeometric
    // distributions and reproduces `pv.uncertain` verbatim).
    if let Some(det) = try_exact_determinize(pv, &summaries, is_viewer, rng)? {
        return Ok(det);
    }

    // General fallback: pin `z.known` in every zone, distribute `owned.known - sum(z.known)`
    // across all `z.unknown` slots.
    let owned_known = parse_counts(&pv.owned.known)?;
    let mut sum_known: BTreeMap<Card, u32> = BTreeMap::new();
    let mut total_unknown_slots = 0u32;
    for zs in summaries.values() {
        for (&c, &n) in &zs.known {
            *sum_known.entry(c).or_default() += n;
        }
        total_unknown_slots += zs.unknown;
    }

    let remaining = subtract_counts(&owned_known, &sum_known).ok_or_else(|| {
        FromViewError::Inconsistent(format!("zone known cards exceed owned for {}", pv.name))
    })?;
    let mut pool = expand_counts(&remaining);
    if pool.len() as u32 + pv.owned.unknown != total_unknown_slots {
        return Err(FromViewError::Inconsistent(format!(
            "unknown slots ({total_unknown_slots}) != remaining owned ({} + {}) for {}",
            pool.len(),
            pv.owned.unknown,
            pv.name
        )));
    }
    for _ in 0..pv.owned.unknown {
        pool.push(fallback_card);
    }
    pool.shuffle(rng);

    let mut cursor = 0usize;
    let mut zones: BTreeMap<PZone, Vec<Card>> = BTreeMap::new();
    let mut unknown_refs: Vec<(PZone, usize)> = Vec::new();
    let mut viewer_groups: Vec<(Vec<(PZone, usize)>, bool)> = Vec::new();

    for (&pz, zs) in &summaries {
        let fixed = expand_counts(&zs.known);
        let drawn = &pool[cursor..cursor + zs.unknown as usize];
        cursor += zs.unknown as usize;

        match pz {
            PZone::Deck => {
                // Shuffle fixed and drawn together so deck order is randomized, while
                // tracking which slots came from the unknown pool.
                let mut tagged: Vec<(Card, bool)> = fixed
                    .into_iter()
                    .map(|c| (c, false))
                    .chain(drawn.iter().copied().map(|c| (c, true)))
                    .collect();
                if !(is_viewer && pv.deck.order_known) {
                    tagged.shuffle(rng);
                }
                let mut cards = Vec::with_capacity(tagged.len());
                for (idx, (c, is_unk)) in tagged.into_iter().enumerate() {
                    cards.push(c);
                    if is_unk {
                        unknown_refs.push((pz, idx));
                    }
                }
                if is_viewer && zs.unknown == 0 && !pv.deck.order_known && cards.len() > 1 {
                    let all: Vec<(PZone, usize)> = (0..cards.len()).map(|i| (pz, i)).collect();
                    viewer_groups.push((all, true));
                }
                zones.insert(pz, cards);
            }
            PZone::Discard => {
                // Unknown cards underneath, known cards on top (`last()` is public).
                let mut cards = Vec::with_capacity(zs.count as usize);
                for &c in drawn {
                    unknown_refs.push((pz, cards.len()));
                    cards.push(c);
                }
                cards.extend(fixed);
                zones.insert(pz, cards);
            }
            _ => {
                let mut cards = Vec::with_capacity(zs.count as usize);
                cards.extend(fixed);
                for &c in drawn {
                    unknown_refs.push((pz, cards.len()));
                    cards.push(c);
                }
                zones.insert(pz, cards);
            }
        }
    }

    if !unknown_refs.is_empty() {
        viewer_groups.push((unknown_refs, pv.owned.unknown == 0));
    }

    Ok(DeterminizedPlayer {
        zones,
        viewer_groups,
    })
}

fn try_exact_determinize(
    pv: &PlayerView,
    summaries: &BTreeMap<PZone, ZoneSummary>,
    is_viewer: bool,
    rng: &mut impl Rng,
) -> Result<Option<DeterminizedPlayer>, FromViewError> {
    if pv.owned.unknown > 0 || !pv.unlocated.is_empty() {
        return Ok(None);
    }

    // Check that uncertain groups are pairwise zone-disjoint and cover every zone with unknown > 0.
    let mut covered: BTreeSet<PZone> = BTreeSet::new();
    let mut solved: Vec<SolvedUncertain> = Vec::new();
    for u in &pv.uncertain {
        let candidates = parse_counts(&u.candidates)?;
        let Some(parts) = solve_uncertain_sizes(u, &candidates, summaries) else {
            return Ok(None);
        };
        for part in &parts {
            if !covered.insert(part.zone) {
                return Ok(None);
            }
        }
        solved.push(SolvedUncertain { candidates, parts });
    }
    for (&pz, zs) in summaries {
        if zs.unknown > 0 && !covered.contains(&pz) {
            return Ok(None);
        }
    }

    // Compute fixed (non-uncertain) cards per zone and deal each uncertain group's full pool.
    let mut fixed_per_zone: BTreeMap<PZone, BTreeMap<Card, u32>> = summaries
        .iter()
        .map(|(&pz, zs)| (pz, zs.known.clone()))
        .collect();
    // Per zone: list of `(group_id, card)` dealt from uncertain groups.
    let mut dealt_per_zone: BTreeMap<PZone, Vec<(usize, Card)>> = BTreeMap::new();

    for (gid, su) in solved.iter().enumerate() {
        let mut pool = expand_counts(&su.candidates);
        pool.shuffle(rng);
        let mut cursor = 0usize;
        for part in &su.parts {
            let Some(rem) = subtract_counts(&fixed_per_zone[&part.zone], &part.pigeonhole) else {
                return Ok(None);
            };
            fixed_per_zone.insert(part.zone, rem);
            let slice = &pool[cursor..cursor + part.count as usize];
            cursor += part.count as usize;
            dealt_per_zone
                .entry(part.zone)
                .or_default()
                .extend(slice.iter().copied().map(|c| (gid, c)));
        }
    }

    // Verify fixed counts + dealt counts match every zone's total count.
    for (&pz, zs) in summaries {
        let fcount = total_counts(&fixed_per_zone[&pz]);
        let dcount = dealt_per_zone.get(&pz).map_or(0, Vec::len) as u32;
        if fcount + dcount != zs.count {
            return Ok(None);
        }
        // A non-empty discard pile must have a fixed known card on top so `observe` doesn't
        // leak a random card from an uncertain group.
        if pz == PZone::Discard && zs.count > 0 && fcount == 0 {
            return Ok(None);
        }
    }

    let mut zones: BTreeMap<PZone, Vec<Card>> = BTreeMap::new();
    let mut group_slots: Vec<Vec<(PZone, usize)>> = vec![Vec::new(); solved.len()];
    let mut viewer_groups: Vec<(Vec<(PZone, usize)>, bool)> = Vec::new();

    for (&pz, zs) in summaries {
        let fixed = expand_counts(&fixed_per_zone[&pz]);
        let dealt = dealt_per_zone.remove(&pz).unwrap_or_default();
        match pz {
            PZone::Deck => {
                let mut tagged: Vec<(Card, Option<usize>)> = fixed
                    .into_iter()
                    .map(|c| (c, None))
                    .chain(dealt.into_iter().map(|(gid, c)| (c, Some(gid))))
                    .collect();
                if !(is_viewer && pv.deck.order_known) {
                    tagged.shuffle(rng);
                }
                let mut cards = Vec::with_capacity(tagged.len());
                for (idx, (c, gid)) in tagged.into_iter().enumerate() {
                    cards.push(c);
                    if let Some(gid) = gid {
                        group_slots[gid].push((pz, idx));
                    }
                }
                if is_viewer && zs.unknown == 0 && !pv.deck.order_known && cards.len() > 1 {
                    let all: Vec<(PZone, usize)> = (0..cards.len()).map(|i| (pz, i)).collect();
                    viewer_groups.push((all, true));
                }
                zones.insert(pz, cards);
            }
            PZone::Discard => {
                let mut cards = Vec::with_capacity(zs.count as usize);
                for (gid, c) in dealt {
                    group_slots[gid].push((pz, cards.len()));
                    cards.push(c);
                }
                cards.extend(fixed);
                zones.insert(pz, cards);
            }
            _ => {
                let mut cards = Vec::with_capacity(zs.count as usize);
                cards.extend(fixed);
                for (gid, c) in dealt {
                    group_slots[gid].push((pz, cards.len()));
                    cards.push(c);
                }
                zones.insert(pz, cards);
            }
        }
    }

    for slots in group_slots {
        if !slots.is_empty() {
            viewer_groups.push((slots, true));
        }
    }

    Ok(Some(DeterminizedPlayer {
        zones,
        viewer_groups,
    }))
}

/// Builds the card stack (bottom first, top last) for one Supply or non-Supply pile.
fn determinize_pile(
    pv: &PileView,
    num_players: usize,
    accounted: &BTreeMap<Card, u32>,
    rng: &mut impl Rng,
) -> Result<(Vec<Card>, bool), FromViewError> {
    let pile_card = parse_card(&pv.card)?;
    let count = pv.count as usize;
    if count == 0 {
        return Ok((Vec::new(), false));
    }

    // Simple single-card pile.
    let members = pile_card.pile_members();
    if members.len() <= 1 && pv.structure.is_none() {
        return Ok((vec![pile_card; count], false));
    }

    let top = match &pv.top {
        Some(t) => parse_card(t)?,
        None => pile_card,
    };

    // Determine pile kind from `structure` or card identity.
    let kind = if let Some(s) = &pv.structure {
        s.kind
    } else if matches!(pile_card, Card::Knights | Card::Ruins) {
        PileKind::Shuffled
    } else if matches!(
        pile_card,
        Card::Augurs
            | Card::Clashes
            | Card::Forts
            | Card::Odysseys
            | Card::Townsfolk
            | Card::Wizards
    ) {
        PileKind::Rotating
    } else {
        PileKind::Stacked
    };

    match kind {
        PileKind::Shuffled => {
            // Build candidate pool of remaining cards beneath `top`.
            let mut pool: Vec<Card> = Vec::new();
            if let Some(s) = &pv.structure {
                for group in &s.cards {
                    let c = parse_card(&group.card)?;
                    let used = accounted.get(&c).copied().unwrap_or(0) + u32::from(c == top);
                    let left = group.count.saturating_sub(used);
                    for _ in 0..left {
                        pool.push(c);
                    }
                }
            } else {
                let per_member: u32 = if pile_card == Card::Ruins { 10 } else { 1 };
                for &c in &members {
                    let used = accounted.get(&c).copied().unwrap_or(0) + u32::from(c == top);
                    let left = per_member.saturating_sub(used);
                    for _ in 0..left {
                        pool.push(c);
                    }
                }
            }
            pool.shuffle(rng);
            let mut stack: Vec<Card> = pool.into_iter().take(count.saturating_sub(1)).collect();
            while stack.len() + 1 < count {
                stack.push(top);
            }
            stack.push(top);
            // Cards beneath `top` are shuffled/hidden.
            Ok((stack, count > 1))
        }
        PileKind::Stacked => {
            // Build canonical full stack (bottom first, top last).
            let canonical = canonical_stacked(pile_card, pv, num_players)?;
            if canonical.len() >= count && canonical[count - 1] == top {
                return Ok((canonical[..count].to_vec(), false));
            }
            // Fallback when cards were returned out of order: subtract accounted from canonical.
            let mut full_counts: BTreeMap<Card, u32> = BTreeMap::new();
            for &c in &canonical {
                *full_counts.entry(c).or_default() += 1;
            }
            let mut remaining = Vec::new();
            for &c in &canonical {
                let used = accounted.get(&c).copied().unwrap_or(0);
                let have = full_counts.get_mut(&c).unwrap();
                if *have > used {
                    remaining.push(c);
                    *have -= 1;
                }
            }
            // Ensure `top` is last and total length is `count`.
            if let Some(pos) = remaining.iter().rposition(|&c| c == top) {
                remaining.remove(pos);
            }
            remaining.truncate(count.saturating_sub(1));
            while remaining.len() + 1 < count {
                remaining.push(top);
            }
            remaining.push(top);
            Ok((remaining, false))
        }
        PileKind::Rotating => {
            let groups: Vec<(Card, u32)> = if let Some(s) = &pv.structure {
                s.cards
                    .iter()
                    .map(|g| Ok((parse_card(&g.card)?, g.count)))
                    .collect::<Result<Vec<_>, FromViewError>>()?
            } else {
                members.iter().map(|&c| (c, 4)).collect()
            };
            // Find which group `top` belongs to, rotate so it's at the top (end of vec).
            let top_idx = groups.iter().position(|(c, _)| *c == top).unwrap_or(0);
            let mut stack = Vec::new();
            // Order from bottom to top: groups after `top_idx`, then `0..top_idx`, then `top_idx`.
            let order = (1..=groups.len()).map(|offset| (top_idx + offset) % groups.len());
            for idx in order {
                let (c, init) = groups[idx];
                let used = accounted.get(&c).copied().unwrap_or(0);
                let left = init.saturating_sub(used);
                for _ in 0..left {
                    stack.push(c);
                }
            }
            if let Some(pos) = stack.iter().rposition(|&c| c == top) {
                stack.remove(pos);
            }
            if stack.len() + 1 > count {
                let drop = stack.len() + 1 - count;
                stack.drain(..drop);
            }
            while stack.len() + 1 < count {
                stack.push(top);
            }
            stack.push(top);
            Ok((stack, false))
        }
    }
}

fn canonical_stacked(
    pile_card: Card,
    pv: &PileView,
    num_players: usize,
) -> Result<Vec<Card>, FromViewError> {
    if let Some(s) = &pv.structure {
        // `structure.cards` is top-first; reverse for bottom-first stack.
        let mut stack = Vec::new();
        for g in s.cards.iter().rev() {
            let c = parse_card(&g.card)?;
            for _ in 0..g.count {
                stack.push(c);
            }
        }
        return Ok(stack);
    }
    if pile_card == Card::Castles {
        // Standard Castles order, bottom (King's Castle) to top (Humble Castle).
        let castles = [
            (Card::KingsCastle, if num_players == 2 { 1 } else { 2 }),
            (Card::GrandCastle, 1),
            (Card::SprawlingCastle, 1),
            (Card::OpulentCastle, if num_players == 2 { 1 } else { 2 }),
            (Card::HauntedCastle, 1),
            (Card::CrumblingCastle, 1),
            (Card::SmallCastle, if num_players == 2 { 1 } else { 2 }),
            (Card::HumbleCastle, if num_players == 2 { 1 } else { 2 }),
        ];
        let mut stack = Vec::new();
        for (c, n) in castles {
            for _ in 0..n {
                stack.push(c);
            }
        }
        return Ok(stack);
    }
    // Split piles: 5 of bottom half, 5 of top half (`pile_card` is top half).
    let members = pile_card.pile_members();
    let mut stack = Vec::new();
    for &c in &members {
        if c != pile_card {
            for _ in 0..5 {
                stack.push(c);
            }
        }
    }
    for _ in 0..5 {
        stack.push(pile_card);
    }
    Ok(stack)
}

fn build_fate_deck(
    dv: &CardDeckView,
    kind: Kind,
    excluded: &[Card],
    rng: &mut impl Rng,
) -> Result<CardDeck, FromViewError> {
    let discard: Vec<Card> = dv
        .discard
        .iter()
        .map(|s| parse_card(s))
        .collect::<Result<_, _>>()?;
    let mut draw: Vec<Card> = Card::ALL
        .iter()
        .copied()
        .filter(|c| c.kind() == kind && !discard.contains(c) && !excluded.contains(c))
        .collect();
    draw.shuffle(rng);
    draw.truncate(dv.count as usize);
    Ok(CardDeck { draw, discard })
}

fn infer_lasting(
    view: &AgentView,
    players: &[&PlayerView],
    turn_player: PlayerId,
) -> Result<Vec<LastingPosition>, FromViewError> {
    let mut out = Vec::new();
    let mut seen_eot: BTreeMap<(PlayerId, Card), u32> = BTreeMap::new();

    let active_silvers = players[turn_player.index()]
        .in_play
        .known
        .get("Silver")
        .copied()
        .unwrap_or(0) as i32;

    for lv in &view.lasting {
        let card = parse_card(&lv.card)?;
        let owner = PlayerId(lv.owner);
        let until = match lv.until.as_str() {
            "end-of-turn" => Until::EndOfTurn,
            "start-of-turn" => Until::StartOfTurn(PlayerId(lv.until_player.unwrap_or(lv.owner))),
            "removed" | "official server lasting effect" => Until::Removed,
            other => {
                return Err(FromViewError::Unsupported(format!(
                    "lasting effect {} with until={other}",
                    lv.card
                )));
            }
        };

        let extra_cards: Vec<Card> = lv
            .cards
            .iter()
            .map(|s| parse_card(s))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|&c| c != card)
            .collect();

        if PLAIN_DURATIONS.contains(&card) && extra_cards.is_empty() && lv.count.is_none() {
            out.push(LastingPosition {
                card,
                owner,
                until: Until::Removed,
                keeps_in_play: true,
                set_aside: vec![],
                count: 0,
            });
        } else if card == Card::Garrison && extra_cards.is_empty() && lv.count.is_some() {
            out.push(LastingPosition {
                card,
                owner,
                until: Until::Removed,
                keeps_in_play: true,
                set_aside: vec![],
                count: lv.count.unwrap_or(0),
            });
        } else if PLAIN_END_OF_TURN.contains(&card) && until == Until::EndOfTurn {
            *seen_eot.entry((owner, card)).or_default() += 1;
            out.push(LastingPosition {
                card,
                owner,
                until: Until::EndOfTurn,
                keeps_in_play: false,
                set_aside: vec![],
                count: 0,
            });
        } else if card == Card::Merchant && until == Until::EndOfTurn {
            *seen_eot.entry((owner, card)).or_default() += 1;
            out.push(LastingPosition {
                card,
                owner,
                until: Until::EndOfTurn,
                keeps_in_play: false,
                set_aside: vec![],
                count: active_silvers,
            });
        } else {
            return Err(FromViewError::Unsupported(format!(
                "lasting effect {}",
                lv.card
            )));
        }
    }

    // dominion.games omits EndOfTurn lasting effects from `view.lasting`; infer simple
    // in-play ones (Bridge, Quarry, Inventor, Coppersmith, Merchant) from `in_play` when
    // `view.turn.phase.is_none()` (official view).
    if view.turn.phase.is_none() {
        let in_play = parse_counts(&players[turn_player.index()].in_play.known)?;
        for &card in PLAIN_END_OF_TURN {
            let have = in_play.get(&card).copied().unwrap_or(0);
            let already = seen_eot.get(&(turn_player, card)).copied().unwrap_or(0);
            for _ in already..have {
                out.push(LastingPosition {
                    card,
                    owner: turn_player,
                    until: Until::EndOfTurn,
                    keeps_in_play: false,
                    set_aside: vec![],
                    count: 0,
                });
            }
        }
        let merchants = in_play.get(&Card::Merchant).copied().unwrap_or(0);
        let already = seen_eot
            .get(&(turn_player, Card::Merchant))
            .copied()
            .unwrap_or(0);
        if active_silvers == 0 {
            for _ in already..merchants {
                out.push(LastingPosition {
                    card: Card::Merchant,
                    owner: turn_player,
                    until: Until::EndOfTurn,
                    keeps_in_play: false,
                    set_aside: vec![],
                    count: 0,
                });
            }
        }
    }

    Ok(out)
}

fn slot_card_id(placed: &PlacedPlayer, pz: PZone, idx: usize) -> Option<CardId> {
    match pz {
        PZone::Deck => placed.deck.get(idx).copied(),
        PZone::Hand => placed.hand.get(idx).copied(),
        PZone::Discard => placed.discard.get(idx).copied(),
        PZone::InPlay => placed.in_play.get(idx).copied(),
        PZone::SetAside => placed.set_aside.get(idx).copied(),
        PZone::Mat(m) => placed.mats.get(&m).and_then(|v| v.get(idx).copied()),
    }
}

fn build_knowledge(
    game: &Game,
    placed: &PlacedCards,
    searcher: PlayerId,
    det_players: &[DeterminizedPlayer],
    shuffled_piles: &[(PileId, bool)],
) -> Knowledge {
    let n = game.num_players();
    let mut per_player: Vec<Vec<KnowledgeGroup>> = vec![Vec::new(); n];

    // Searcher's knowledge comes directly from the view's uncertain groups.
    for (p_idx, det) in det_players.iter().enumerate() {
        let pp = &placed.players[p_idx];
        for (slots, known) in &det.viewer_groups {
            let cards: Vec<CardId> = slots
                .iter()
                .filter_map(|&(pz, idx)| slot_card_id(pp, pz, idx))
                .collect();
            if cards.len() > 1 || !known {
                per_player[searcher.index()].push(KnowledgeGroup {
                    cards,
                    known: *known,
                });
            }
        }
    }

    // Opponents' knowledge: each opponent knows their own hand/discard/mats and their own
    // deck's multiset (not order), and sees every other player's hand + deck as one mixed
    // group (so opponents don't peek at the searcher's hand during simulations).
    for (opp, groups) in per_player.iter_mut().enumerate().take(n) {
        if opp == searcher.index() {
            continue;
        }
        let own = &placed.players[opp];
        if own.deck.len() > 1 {
            groups.push(KnowledgeGroup {
                cards: own.deck.clone(),
                known: true,
            });
        }
        for (other, op) in placed.players.iter().enumerate().take(n) {
            if other == opp {
                continue;
            }
            let mut hidden = Vec::with_capacity(op.hand.len() + op.deck.len());
            hidden.extend_from_slice(&op.hand);
            hidden.extend_from_slice(&op.deck);
            if hidden.len() > 1 {
                groups.push(KnowledgeGroup {
                    cards: hidden,
                    known: true,
                });
            }
        }
    }

    // Shuffled piles (Knights, Ruins): cards beneath the visible top card are mixed to everyone.
    for &(pid, is_knights) in shuffled_piles {
        if let Some(ids) = placed.piles.get(&pid)
            && ids.len() > 1
        {
            let under = ids[..ids.len() - 1].to_vec();
            for groups in &mut per_player {
                groups.push(KnowledgeGroup {
                    cards: under.clone(),
                    known: is_knights,
                });
            }
        }
    }

    Knowledge::from_groups(game, &per_player)
}

impl Table {
    /// Reconstructs a playable, determinized [`Table`] from an [`AgentView`] at a
    /// phase-level turn decision (Action, Buy, or Night).
    ///
    /// Hidden cards are sampled consistently with the seat's knowledge using `rng`.
    /// Unsupported positions (mid-card decisions, untracked set-aside cards, unsupported
    /// lasting effects, cost mismatches) return an error so callers can fall back cleanly.
    pub fn from_view(view: &AgentView, rng: &mut impl Rng) -> Result<Table, FromViewError> {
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

        let (phase, bought) = infer_phase(view, you, decision)?;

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

        // Cross-player shared uncertain zones are not supported yet.
        if view
            .uncertain
            .iter()
            .any(|u| u.zones.iter().any(|zr| zr.player.is_some()))
        {
            return Err(FromViewError::Unsupported(
                "shared uncertain cards across players".into(),
            ));
        }

        // Reject untracked set-aside cards.
        let lasting = infer_lasting(view, &players, turn_player)?;
        for p in &players {
            let sa_count = p
                .other_zones
                .get("setAside")
                .map_or(0, |z| z.count as usize);
            let tracked: usize = lasting
                .iter()
                .filter(|l| l.owner.0 == p.index)
                .map(|l| l.set_aside.len())
                .sum();
            if sa_count > tracked {
                return Err(FromViewError::Unsupported(format!(
                    "untracked set-aside cards for {}",
                    p.name
                )));
            }
        }

        let seed: u64 = rng.random();
        let config = infer_config(view, n as u8, seed)?;

        // Fallback card for `owned.unknown` slots (e.g. unseen Ruins): prefer Ruins if present.
        let fallback_card = if view.supply.iter().any(|p| p.card == "Ruins") {
            Card::AbandonedMine
        } else {
            Card::Copper
        };

        // Determinize each player's zones.
        let mut det_players = Vec::with_capacity(n);
        let mut accounted: BTreeMap<Card, u32> = BTreeMap::new();
        for p in &players {
            let det = determinize_player(p, p.index == seat.0, fallback_card, rng)?;
            for cards in det.zones.values() {
                for &c in cards {
                    *accounted.entry(c).or_default() += 1;
                }
            }
            det_players.push(det);
        }

        // Trash.
        if view.trash.unknown > 0 {
            return Err(FromViewError::Unsupported("unknown cards in trash".into()));
        }
        let trash_counts = parse_counts(&view.trash.known)?;
        for (&c, &k) in &trash_counts {
            *accounted.entry(c).or_default() += k;
        }
        let trash = expand_counts(&trash_counts);

        // Determinize Supply and non-Supply piles.
        let mut piles = Vec::new();
        let mut shuffled_pile_cards: Vec<(Card, bool, bool)> = Vec::new();
        for (pv, in_supply) in view
            .supply
            .iter()
            .map(|p| (p, true))
            .chain(view.non_supply.iter().map(|p| (p, false)))
        {
            let pile_card = parse_card(&pv.card)?;
            // Let `setup::build` keep hidden holder piles (like Black Market) unless empty.
            if pv.hidden && pile_card == Card::BlackMarket {
                continue;
            }
            let (cards, is_shuffled) = determinize_pile(pv, n, &accounted, rng)?;
            if is_shuffled {
                shuffled_pile_cards.push((pile_card, in_supply, pile_card == Card::Knights));
            }
            let tokens = pv
                .tokens
                .players
                .iter()
                .map(|pt| Ok((PlayerId(pt.player), parse_token(&pt.token)?)))
                .collect::<Result<Vec<_>, FromViewError>>()?;
            piles.push(PilePosition {
                card: pile_card,
                in_supply,
                cards,
                vp_tokens: pv.tokens.vp,
                debt_tokens: pv.tokens.debt,
                embargo: pv.tokens.embargo,
                trade_route: pv.tokens.trade_route,
                tokens,
            });
        }

        // Build `PlayerPosition`s.
        let mut player_positions = Vec::with_capacity(n);
        let mut all_boons_kept = Vec::new();
        for (i, pv) in players.iter().enumerate() {
            let det = &det_players[i];
            let mut mats = BTreeMap::new();
            for (&pz, cards) in &det.zones {
                if let PZone::Mat(m) = pz {
                    mats.insert(m, cards.clone());
                }
            }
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

            player_positions.push(PlayerPosition {
                deck: det.zones.get(&PZone::Deck).cloned().unwrap_or_default(),
                hand: det.zones.get(&PZone::Hand).cloned().unwrap_or_default(),
                discard: det.zones.get(&PZone::Discard).cloned().unwrap_or_default(),
                in_play: det.zones.get(&PZone::InPlay).cloned().unwrap_or_default(),
                set_aside: det.zones.get(&PZone::SetAside).cloned().unwrap_or_default(),
                mats,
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

        // Boons / Hexes.
        let mut boon_excluded = all_boons_kept;
        if let Some(druid) = config.setup_choices.get(&Card::Druid) {
            boon_excluded.extend_from_slice(druid);
        }
        let boons = view
            .boons
            .as_ref()
            .map(|b| build_fate_deck(b, Kind::Boon, &boon_excluded, rng))
            .transpose()?;
        let hexes = view
            .hexes
            .as_ref()
            .map(|h| build_fate_deck(h, Kind::Hex, &[], rng))
            .transpose()?;

        // Artifacts.
        let artifacts = view
            .artifacts
            .iter()
            .map(|a| Ok((parse_card(&a.card)?, a.holder.map(PlayerId))))
            .collect::<Result<Vec<_>, FromViewError>>()?;

        // Prophecy.
        let prophecy = view
            .landscapes
            .iter()
            .find_map(|l| l.suns.map(|s| (l.card.as_str(), s)))
            .map(|(name, suns)| Ok::<_, FromViewError>((parse_card(name)?, suns)))
            .transpose()?;

        // Trade Route mat.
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

        // Landmark VP tokens, Sinister Plot tokens, Family of Inventors favors.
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

        // Extra turns.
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

        let extra = view.turn.extra.as_deref().map(parse_card).transpose()?;
        let position = Position {
            config,
            seed: rng.random(),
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
            players: player_positions,
            boons,
            hexes,
            artifacts,
            prophecy,
            trade_route_mat,
            landmark_vp,
            sinister_plot: if has_plot { sinister_plot } else { vec![] },
            inventors_favors,
            lasting,
            extra_turns,
        };

        let (game, placed) = Game::from_position(position)?;

        // Verify visible Supply pile costs match what the reconstructed engine computes.
        for pv in &view.supply {
            if pv.count == 0 || pv.hidden {
                continue;
            }
            let Some(vc) = &pv.cost else {
                continue;
            };
            let pile_card = parse_card(&pv.card)?;
            let Some(pid) = game.supply_pile(pile_card) else {
                continue;
            };
            let actual = match game.pile_top(pid) {
                Some(top) => game.cost_of(top),
                None => game.cost(pile_card),
            };
            let expected = Cost {
                coins: vc.coins as u8,
                potions: vc.potions as u8,
                debt: vc.debt as u8,
            };
            if actual != expected {
                return Err(FromViewError::Unsupported(format!(
                    "cost mismatch on {}: view has {expected}, reconstructed has {actual}",
                    pv.card
                )));
            }
        }

        // Resolve shuffled pile ids for knowledge.
        let shuffled_piles: Vec<(PileId, bool)> = shuffled_pile_cards
            .into_iter()
            .filter_map(|(card, in_supply, is_knights)| {
                game.piles()
                    .iter()
                    .position(|p| {
                        !p.holder && !p.removed && p.card == card && p.in_supply == in_supply
                    })
                    .map(|i| (PileId(i as u8), is_knights))
            })
            .collect();

        let knowledge = build_knowledge(&game, &placed, seat, &det_players, &shuffled_piles);
        let names = players.iter().map(|p| p.name.clone()).collect();
        let id = view.game.id.clone().unwrap_or_else(|| "from-view".into());
        Ok(Table::from_parts(id, game, knowledge, names))
    }
}
