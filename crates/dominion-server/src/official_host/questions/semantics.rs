use super::{ProjectionError, WireCatalog};
use dominion_engine::{Card, Decision, DecisionKind, Purpose, Trigger, View};
use dominion_online::questions::{CardFrequency, LogArgument};

#[path = "semantics/adventures.rs"]
mod adventures;
#[path = "semantics/alchemy.rs"]
mod alchemy;
#[path = "semantics/allies.rs"]
mod allies;
#[path = "semantics/cornucopia_guilds.rs"]
mod cornucopia_guilds;
#[path = "semantics/dark_ages.rs"]
mod dark_ages;
#[path = "semantics/empires.rs"]
mod empires;
#[path = "semantics/hinterlands.rs"]
mod hinterlands;
#[path = "semantics/menagerie.rs"]
mod menagerie;
#[path = "semantics/nocturne.rs"]
mod nocturne;
#[path = "semantics/plunder.rs"]
mod plunder;
#[path = "semantics/promos.rs"]
mod promos;
#[path = "semantics/prosperity.rs"]
mod prosperity;
#[path = "semantics/renaissance.rs"]
mod renaissance;
#[path = "semantics/rising_sun.rs"]
mod rising_sun;
#[path = "semantics/seaside.rs"]
mod seaside;

pub(super) type Binding = (&'static str, &'static str, Vec<LogArgument>);

/// Each set's own bindings, tried after the shared ones below.
struct SetBindings {
    binding: fn(&View<'_>, &Decision, &WireCatalog) -> Option<Result<Binding, ProjectionError>>,
    mode: fn(Card, u8) -> Option<&'static str>,
    ability: fn(Card, u8) -> Option<&'static str>,
    symbols: fn(Card) -> &'static [(&'static str, &'static str)],
    requirements: fn(Card) -> Option<&'static [&'static str]>,
}

macro_rules! sets {
    ($($m:ident),*) => {
        const SETS: &[SetBindings] = &[$(SetBindings {
            binding: $m::binding,
            mode: $m::mode,
            ability: $m::ability,
            symbols: $m::symbols,
            requirements: $m::requirements,
        }),*];
    };
}
sets!(
    seaside,
    alchemy,
    prosperity,
    hinterlands,
    promos,
    dark_ages,
    cornucopia_guilds,
    adventures,
    nocturne,
    empires,
    renaissance,
    menagerie,
    allies,
    plunder,
    rising_sun
);

pub(super) type AbilityArguments = Option<Result<Vec<LogArgument>, ProjectionError>>;

/// Cards by name, for a story's CARDS argument.
pub(super) fn names_of(
    c: &WireCatalog,
    cards: impl IntoIterator<Item = Card>,
) -> Result<LogArgument, ProjectionError> {
    let mut frequencies = std::collections::BTreeMap::new();
    for card in cards {
        *frequencies.entry(c.card(card)?).or_insert(0) += 1;
    }
    Ok(LogArgument::CardNames(
        frequencies
            .into_iter()
            .map(|(name, frequency)| CardFrequency { name, frequency })
            .collect(),
    ))
}

/// The card the occasion of pending trigger `t` is about, where its owner knows it.
pub(super) fn occasion_card(view: &View<'_>, t: &Trigger) -> Option<Card> {
    let i = view
        .pending_triggers()
        .iter()
        .position(|x| std::ptr::eq(*x, t))?;
    view.pending_occasion_card(i)
}

/// A triggered ability's one card argument, which its owner must be able to see.
pub(super) fn ability_card(
    t: &Trigger,
    card: Option<Card>,
    c: &WireCatalog,
) -> Result<Vec<LogArgument>, ProjectionError> {
    let card = card.ok_or_else(|| {
        ProjectionError::Compatibility(super::super::profile::CompatibilityGap {
            feature: "decision-semantic".into(),
            card: Some(t.card.name().into()),
            detail: format!("ability {} argument not visible", t.ability),
        })
    })?;
    Ok(vec![names_of(c, [card])?])
}

/// The cost bound the effect states (AMOUNT0).
pub(super) fn cost_limit(view: &View<'_>, d: &Decision) -> Result<LogArgument, ProjectionError> {
    view.pending_cost_limit()
        .map(amount)
        .ok_or_else(|| gap(d, "missing explicit cost bound"))
}

pub(super) fn amount(cost: dominion_engine::Cost) -> LogArgument {
    LogArgument::Amount {
        coins: cost.coins.into(),
        potions: cost.potions.into(),
        debt: cost.debt.into(),
    }
}

/// How a set presents a choice of options (yes/no, alternatives) `prepare` has no
/// generic shape for.
pub(super) enum ChoiceShape {
    /// Selecting the card answers `yes`; the decline button answers `no`.
    Target {
        card: dominion_engine::CardId,
        yes: dominion_engine::Opt,
        no: dominion_engine::Opt,
        decline: &'static str,
    },
    /// A CardModes symbol per option; an empty selection, if declinable, is `decline`.
    Modes {
        options: Vec<(dominion_engine::Opt, &'static str)>,
        decline: Option<(dominion_engine::Opt, &'static str)>,
    },
    /// A DeclineButtonIds button per option.
    Buttons(Vec<(dominion_engine::Opt, &'static str)>),
    /// A disclosed card per option (one of each name offered).
    Cards(Vec<(dominion_engine::Opt, dominion_engine::CardId)>),
    /// A card name per option.
    Names(Vec<(dominion_engine::Opt, Card)>),
    /// A selection answering both its option and the question the engine asks next,
    /// with the decline button (DeclineButtonIds) answering the other option.
    Select(Selection, (dominion_engine::Opt, &'static str)),
    /// A COMPLEX_OR of one branch per option.
    Branches(Vec<Branch>),
    /// An ability (AbilityNames) of the asking card per option, about this card.
    Abilities(Vec<(dominion_engine::Opt, &'static str)>, Option<Card>),
}

/// Option `select` leads straight to the engine's next question, `purpose`'s choice of
/// `count` of `targets`: their client asks both at once, as this selection (`kind`,
/// `story`), and its answer answers both.
pub(super) struct Selection {
    pub select: dominion_engine::Opt,
    pub kind: &'static str,
    pub story: &'static str,
    pub purpose: Purpose,
    pub targets: Targets,
    pub count: usize,
}

pub(super) enum Targets {
    Cards(Vec<dominion_engine::CardId>),
    /// Each pile and the card on top that stands for it.
    Piles(Vec<(dominion_engine::PileId, dominion_engine::CardId)>),
}

/// One option of a [`ChoiceShape::Branches`].
pub(super) enum Branch {
    Select(Selection),
    /// A button (DeclineButtonIds), its story (QuestionIds).
    Button(dominion_engine::Opt, &'static str, &'static str),
    /// A CHOOSE_MODE of this one CardModes symbol, its story.
    Mode(dominion_engine::Opt, &'static str, &'static str),
    /// A selection of this one card (`kind`, `story`) that answers the option alone.
    Card(
        dominion_engine::Opt,
        &'static str,
        &'static str,
        dominion_engine::CardId,
    ),
}

/// A [`Selection`] of `count` cards from the deciding player's hand (those with any of
/// `types`, if given), as the engine asks next: it asks for no more than there are.
pub(super) fn select_from_hand(
    view: &View<'_>,
    select: dominion_engine::Opt,
    (kind, story): (&'static str, &'static str),
    purpose: Purpose,
    count: usize,
    types: Option<dominion_engine::Types>,
) -> Selection {
    let cards: Vec<_> = (view.hand().iter().copied())
        .filter(|&id| types.is_none_or(|t| view.types(id).is_some_and(|x| x.intersects(t))))
        .collect();
    Selection {
        select,
        kind,
        story,
        purpose,
        count: count.min(cards.len()),
        targets: Targets::Cards(cards),
    }
}

pub(super) fn choice_shape(
    view: &View<'_>,
    d: &Decision,
) -> Option<Result<ChoiceShape, ProjectionError>> {
    base_choice_shape(view, d)
        .or_else(|| allies::choice_shape(view, d))
        .or_else(|| plunder::choice_shape(view, d))
        .or_else(|| rising_sun::choice_shape(view, d))
        .or_else(|| dark_ages::choice_shape(view, d))
        .or_else(|| cornucopia_guilds::choice_shape(view, d))
        .or_else(|| adventures::choice_shape(view, d))
        .or_else(|| nocturne::choice_shape(view, d))
        .or_else(|| menagerie::choice_shape(view, d))
        .or_else(|| renaissance::choice_shape(view, d))
        .or_else(|| seaside::choice_shape(view, d))
        .or_else(|| alchemy::choice_shape(view, d))
        .or_else(|| prosperity::choice_shape(view, d))
        .or_else(|| hinterlands::choice_shape(view, d))
}

fn base_choice_shape(
    view: &View<'_>,
    d: &Decision,
) -> Option<Result<ChoiceShape, ProjectionError>> {
    use dominion_engine::Opt;
    let DecisionKind::Choose { options, .. } = &d.kind else {
        return None;
    };
    Some(Ok(match (d.source?, options.as_slice()) {
        (Card::Torturer, [Opt::Mode(0), Opt::Mode(1)]) => ChoiceShape::Branches(vec![
            Branch::Select(select_from_hand(
                view,
                Opt::Mode(0),
                ("DISCARD", "TORTURER_MAY_DISCARD"),
                Purpose::Discard,
                2,
                None,
            )),
            Branch::Button(Opt::Mode(1), "TORTURER_GAIN_CURSE", "TORTURER_MAY_CURSE"),
        ]),
        // What a split ability's outcomes answer, asked alone: the same abilities.
        (card, options) if d.purpose == Purpose::Either => {
            let (_, outcomes) =
                (0..4).find_map(|a| split_ability(card, a).filter(|(p, _)| *p == d.purpose))?;
            if options.len() != outcomes.len()
                || outcomes.iter().zip(options).any(|((_, o), x)| o != x)
            {
                return None;
            }
            let gained = view.log().iter().rev().find_map(|e| match e {
                dominion_engine::Event::Gained { player, card, .. } if *player == d.player => {
                    Some(*card)
                }
                _ => None,
            });
            ChoiceShape::Abilities(outcomes.iter().map(|&(s, o)| (o, s)).collect(), gained)
        }
        (Card::Mill, [Opt::Yes, Opt::No]) => ChoiceShape::Select(
            select_from_hand(
                view,
                Opt::Yes,
                ("DISCARD", "MILL"),
                Purpose::Discard,
                2,
                None,
            ),
            (Opt::No, "DONT_DISCARD"),
        ),
        _ => return None,
    }))
}

/// A card's requirements as a set's module declares them.
pub(crate) fn set_requirements(card: Card) -> Option<&'static [&'static str]> {
    SETS.iter().find_map(|s| (s.requirements)(card))
}

pub(super) fn gap(d: &Decision, feature: &str) -> ProjectionError {
    ProjectionError::Compatibility(super::super::profile::CompatibilityGap {
        feature: "decision-semantic".into(),
        card: d.source.map(|c| c.name().into()),
        detail: format!("{feature} ({:?})", d.purpose),
    })
}

/// AMOUNT: the cost bound the asking effect states.
pub(super) fn cost_bound(view: &View<'_>, d: &Decision) -> Result<LogArgument, ProjectionError> {
    let limit = view
        .pending_cost_limit()
        .ok_or_else(|| gap(d, "missing explicit cost bound (old save)"))?;
    Ok(LogArgument::Amount {
        coins: limit.coins.into(),
        potions: limit.potions.into(),
        debt: limit.debt.into(),
    })
}

/// CARDS: these visible cards, by name.
pub(super) fn card_names(
    view: &View<'_>,
    d: &Decision,
    c: &WireCatalog,
    cards: impl IntoIterator<Item = dominion_engine::CardId>,
) -> Result<LogArgument, ProjectionError> {
    let mut frequencies = std::collections::BTreeMap::new();
    for id in cards {
        let card = view
            .card(id)
            .ok_or_else(|| gap(d, "missing visible referenced card"))?;
        *frequencies.entry(c.card(card)?).or_insert(0) += 1;
    }
    Ok(LogArgument::CardNames(
        frequencies
            .into_iter()
            .map(|(name, frequency)| CardFrequency { name, frequency })
            .collect(),
    ))
}

/// PLAYER: the player the asking effect is about.
pub(super) fn subject(view: &View<'_>, d: &Decision) -> Result<LogArgument, ProjectionError> {
    let subject = view
        .pending_subject()
        .ok_or_else(|| gap(d, "missing affected player"))?;
    Ok(LogArgument::Player(subject.0.into()))
}

/// The index of pending trigger `t`, for what its occasion is about.
pub(super) fn trigger_index(view: &View<'_>, t: &Trigger) -> Option<usize> {
    view.pending_triggers()
        .iter()
        .position(|&p| std::ptr::eq(p, t))
}

/// Stories are selected by effect purpose and response shape, never display labels.
pub(super) fn binding(
    view: &View<'_>,
    d: &Decision,
    c: &WireCatalog,
) -> Result<(&'static str, &'static str, Vec<LogArgument>), ProjectionError> {
    use Card::*;
    use Purpose as P;
    let ordered = matches!(d.kind, DecisionKind::Cards { ordered: true, .. });
    let choosing = matches!(d.kind, DecisionKind::Choose { .. });
    let (kind, story) = match (d.source, d.purpose) {
        (Some(Cellar), P::Discard) => ("DISCARD", "CELLAR"),
        (Some(Chapel), P::Trash) => ("TRASH", "CHAPEL"),
        (Some(Harbinger), P::TopDeck) => ("TOPDECK", "HARBINGER_TOPDECK"),
        (Some(Vassal), P::Play) => ("PLAY", "VASSAL"),
        (Some(Workshop), P::Gain) => ("GAIN", "WORKSHOP"),
        (Some(Bureaucrat), P::TopDeck) => ("TOPDECK", "BUREAUCRAT"),
        (Some(Militia), P::Discard) => ("DISCARD", "MILITIA"),
        (Some(Moneylender), P::Trash) => ("TRASH", "MONEYLENDER"),
        (Some(Poacher), P::Discard) => ("DISCARD", "POACHER"),
        (Some(Remodel), P::Trash) => ("TRASH", "REMODEL_TRASH"),
        (Some(Remodel), P::Gain) => ("GAIN", "REMODEL_GAIN"),
        (Some(Mine), P::Trash) => ("TRASH", "MINE_TRASH"),
        (Some(Mine), P::Gain) => ("GAIN", "MINE_GAIN"),
        (Some(ThroneRoom), P::Play) => ("PLAY", "THRONE_ROOM"),
        (Some(Bandit), P::Trash) => ("TRASH", "BANDIT"),
        (Some(Library), P::SetAside) => ("CHOOSE_MODE", "LIBRARY"),
        (Some(Sentry), P::Trash) => ("TRASH", "SENTRY_TRASH"),
        (Some(Sentry), P::Discard) => ("DISCARD", "SENTRY_DISCARD"),
        (Some(Sentry), P::TopDeck) if ordered => ("ORDER_CARDS", "SENTRY_TOPDECK"),
        (Some(Artisan), P::Gain) => ("GAIN", "ARTISAN_GAIN"),
        (Some(Artisan), P::TopDeck) => ("TOPDECK", "ARTISAN_TOPDECK"),
        (Some(Baron), P::Discard) => ("DISCARD", "BARON"),
        (Some(Courtier), P::Reveal) => ("REVEAL", "COURTIER_REVEAL"),
        (Some(Courtier), P::Mode) => ("CHOOSE_MODE", "COURTIER_MODE"),
        (Some(Courtyard), P::TopDeck) => ("TOPDECK", "COURTYARD"),
        (Some(Diplomat), P::Discard) => ("DISCARD", "DIPLOMAT"),
        (Some(Ironworks), P::Gain) => ("GAIN", "IRONWORKS"),
        (Some(Lurker), P::Mode | P::Either) => ("CHOOSE_MODE", "LURKER_COMPLEX"),
        (Some(Lurker), P::Trash) => ("TRASH", "LURKER_TRASH"),
        (Some(Lurker), P::Gain) => ("GAIN", "LURKER_GAIN"),
        (Some(Masquerade), P::Pass) => ("PASS", "MASQUERADE_PASS"),
        (Some(Masquerade), P::Trash) => ("TRASH", "MASQUERADE_TRASH"),
        (Some(Mill), P::Discard) => ("DISCARD", "MILL"),
        (Some(MiningVillage), P::Trash) => ("TRASH", "MINING_VILLAGE"),
        (Some(Minion), P::Mode) => ("CHOOSE_MODE", "MINION"),
        (Some(Nobles), P::Mode) => ("CHOOSE_MODE", "NOBLES"),
        (Some(Patrol), P::TopDeck) if ordered => ("ORDER_CARDS", "PATROL"),
        (Some(Pawn), P::Mode) => ("CHOOSE_MODE", "PAWN"),
        (Some(Replace), P::Trash) => ("TRASH", "REPLACE_TRASH"),
        (Some(Replace), P::Gain) => ("GAIN", "REPLACE_GAIN"),
        (Some(SecretPassage), P::Move) if matches!(d.kind, DecisionKind::Number { .. }) => {
            ("LOCATION", "SECRET_PASSAGE_INSERT")
        }
        (Some(SecretPassage), P::Move) => ("INSERT_INTO_DECK", "SECRET_PASSAGE_INSERT"),
        (Some(Steward), P::Mode) => ("CHOOSE_MODE", "STEWARD_MODE"),
        (Some(Steward), P::Trash) => ("TRASH", "STEWARD_TRASH"),
        (Some(Swindler), P::Gain) => ("GAIN", "SWINDLER"),
        (Some(Torturer), P::Either) => ("COMPLEX_OR", "TORTURER_DISCARD_OR_CURSE"),
        (Some(Watchtower | Sleigh), P::Either) => ("RESOLVE_ABILITY", "GAME_RESOLVE_ABILITY"),
        (Some(Torturer), P::Discard) => ("DISCARD", "TORTURER_MAY_DISCARD"),
        (Some(TradingPost), P::Trash) => ("TRASH", "TRADING_POST"),
        (Some(Upgrade), P::Trash) => ("TRASH", "UPGRADE_TRASH"),
        (Some(Upgrade), P::Gain) => ("GAIN", "UPGRADE_GAIN"),
        (Some(WishingWell), P::Name) => ("WISH", "WISHING_WELL"),
        (Some(Haven), P::SetAside) => ("SET_ASIDE", "HAVEN"),
        (Some(Island), P::Move) => ("SET_ASIDE", "ISLAND"),
        (Some(NativeVillage), P::Mode) => ("CHOOSE_MODE", "NATIVE_VILLAGE_BOTH"),
        (Some(Recruiter), P::Trash) => ("TRASH", "RECRUITER"),
        (Some(Engineer), P::Gain) => ("GAIN", "ENGINEER_GAIN"),
        (Some(Engineer), P::Trash) if choosing => ("TRASH", "ENGINEER_TRASH"),
        (Some(Cathedral), P::Trash) => ("TRASH", "CATHEDRAL"),
        (Some(Settlers), P::Move) => ("PUT_IN_HAND", "SETTLERS"),
        (Some(BustlingVillage), P::Move) => ("PUT_IN_HAND", "BUSTLING_VILLAGE"),
        _ => {
            return SETS
                .iter()
                .find_map(|s| (s.binding)(view, d, c))
                .unwrap_or_else(|| Err(gap(d, "missing story/shape binding")));
        }
    };
    let mut args = vec![];
    if matches!(
        story,
        "MINE_GAIN" | "REMODEL_GAIN" | "REPLACE_GAIN" | "UPGRADE_GAIN"
    ) {
        let limit = view
            .pending_cost_limit()
            .ok_or_else(|| gap(d, "missing explicit cost bound (old save)"))?;
        args.push(LogArgument::Amount {
            coins: limit.coins.into(),
            potions: limit.potions.into(),
            debt: limit.debt.into(),
        });
    }
    if story == "SWINDLER" {
        let subject = view
            .pending_subject()
            .ok_or_else(|| gap(d, "missing affected player"))?;
        args.push(LogArgument::Player(subject.0.into()));
    }
    if matches!(story, "VASSAL" | "LIBRARY") {
        let card = view
            .pending_reference()
            .and_then(|id| view.card(id))
            .ok_or_else(|| gap(d, "missing visible referenced card"))?;
        args.push(LogArgument::CardNames(vec![CardFrequency {
            name: c.card(card)?,
            frequency: 1,
        }]));
    }
    if story == "NATIVE_VILLAGE_BOTH" {
        let mut frequencies = std::collections::BTreeMap::new();
        for &id in view
            .player(d.player)
            .mat(dominion_engine::Mat::NativeVillage)
            .unwrap_or(&[])
        {
            let card = view
                .card(id)
                .ok_or_else(|| gap(d, "mat identity unavailable"))?;
            *frequencies.entry(c.card(card)?).or_insert(0) += 1;
        }
        args.push(LogArgument::CardNames(
            frequencies
                .into_iter()
                .map(|(name, frequency)| CardFrequency { name, frequency })
                .collect(),
        ));
    }
    Ok((kind, story, args))
}

pub(super) fn mode(card: Card, mode: u8) -> Option<&'static str> {
    use Card::*;
    let choices: &[&str] = match card {
        Pawn => &["PAWN_CARD", "PAWN_ACTION", "PAWN_BUY", "PAWN_COIN"],
        Steward => &["STEWARD_CARDS", "STEWARD_COINS", "STEWARD_TRASH"],
        Minion => &["MINION_COINS", "MINION_NEWHAND"],
        Nobles => &["NOBLES_CARDS", "NOBLES_ACTIONS"],
        Courtier => &[
            "COURTIER_ACTION",
            "COURTIER_BUY",
            "COURTIER_COINS",
            "COURTIER_GOLD",
        ],
        Lurker => &["LURKER_TRASH", "LURKER_GAIN"],
        NativeVillage => &["NATIVE_VILLAGE_SET_ASIDE", "NATIVE_VILLAGE_RETURN"],
        _ => return SETS.iter().find_map(|s| (s.mode)(card, mode)),
    };
    choices.get(usize::from(mode)).copied()
}

/// A number their client asks as the selection it pays for: the engine asks how many,
/// then which (`purpose`'s choice of that many of these cards).
pub(super) fn counted_selection(
    view: &View<'_>,
    d: &Decision,
) -> Option<(Purpose, Vec<dominion_engine::CardId>)> {
    match (d.source?, d.purpose) {
        (Card::Asceticism, Purpose::Trash) => Some((Purpose::Trash, view.hand().to_vec())),
        _ => None,
    }
}

/// An ability their client offers as one per outcome, where the engine asks which once
/// it is used: each outcome's AbilityNames symbol and the option answering the engine's
/// question (`purpose`'s, from the card).
pub(super) fn split_ability(
    card: Card,
    ability: u8,
) -> Option<(Purpose, &'static [(&'static str, dominion_engine::Opt)])> {
    use dominion_engine::Opt::Mode;
    Some(match (card, ability) {
        (Card::Watchtower, 0) => (
            Purpose::Either,
            &[
                ("WATCHTOWER_TRASH_REACTION", Mode(0)),
                ("WATCHTOWER_TOPDECK_REACTION", Mode(1)),
            ],
        ),
        (Card::Sleigh, 1) => (
            Purpose::Either,
            &[
                ("SLEIGH_PUT_IN_HAND_REACTION", Mode(0)),
                ("SLEIGH_TOPDECK_REACTION", Mode(1)),
            ],
        ),
        (Card::BandOfNomads, 0) => (
            Purpose::Either,
            &[
                ("BAND_OF_NOMADS_CARD", Mode(0)),
                ("BAND_OF_NOMADS_ACTION", Mode(1)),
                ("BAND_OF_NOMADS_BUY", Mode(2)),
            ],
        ),
        _ => return None,
    })
}

pub(super) fn ability(card: Card, ability: u8) -> Option<&'static str> {
    use Card::*;
    if let Some(symbol) = SETS.iter().find_map(|s| (s.ability)(card, ability)) {
        return Some(symbol);
    }
    if ability != 0 {
        return None;
    }
    Some(match card {
        Moat => "MOAT_REACTION",
        Diplomat => "DIPLOMAT_REACTION",
        Haven => "HAVEN_ABILITY",
        Caravan => "CARAVAN_ABILITY",
        Lighthouse => "LIGHTHOUSE_COIN",
        Outpost => "OUTPOST_ABILITY",
        Alchemist => "ALCHEMIST_TOPDECK",
        Cathedral => "CATHEDRAL",
        _ => return None,
    })
}

/// How a set shows a `Choose` decision that isn't all CardModes.
pub(super) fn option_shape(
    view: &View<'_>,
    d: &Decision,
    c: &WireCatalog,
) -> Option<Result<super::OptionShape, ProjectionError>> {
    empires::option_shape(view, d, c)
        .or_else(|| renaissance::option_shape(view, d, c))
        .or_else(|| menagerie::option_shape(view, d, c))
}

/// A set's own decline button for an optional choice ("Don't Crown").
pub(super) fn decline_button(d: &Decision) -> Option<&'static str> {
    empires::decline_button(d)
        .or_else(|| renaissance::decline_button(d))
        .or_else(|| menagerie::decline_button(d))
        .or_else(|| dark_ages::decline_button(d))
        .or_else(|| cornucopia_guilds::decline_button(d))
        .or_else(|| adventures::decline_button(d))
        .or_else(|| nocturne::decline_button(d))
}

type ArgumentsHook<'a> = dyn Fn() -> Option<Result<Vec<LogArgument>, ProjectionError>> + 'a;

/// The log arguments an ability's description names (its Argument0, ...), by symbol.
pub(super) fn ability_arguments(
    view: &View<'_>,
    d: &Decision,
    t: &Trigger,
    symbol: &str,
    c: &WireCatalog,
) -> Result<Vec<LogArgument>, ProjectionError> {
    use dominion_engine::Set;
    // Sets share ability names (TOPDECK_REACTION): the trigger's own set reads it first.
    let hooks: [(Set, &ArgumentsHook); 15] = [
        (Set::Empires, &|| {
            empires::ability_arguments(view, d, t, symbol, c)
        }),
        (Set::Renaissance, &|| {
            renaissance::ability_arguments(view, d, t, symbol, c)
        }),
        (Set::Menagerie, &|| {
            menagerie::ability_arguments(view, d, t, symbol, c)
        }),
        (Set::Allies, &|| allies::ability_arguments(view, t, c)),
        (Set::Plunder, &|| plunder::ability_arguments(view, t, c)),
        (Set::RisingSun, &|| {
            rising_sun::ability_arguments(view, t, c)
        }),
        (Set::DarkAges, &|| dark_ages::ability_arguments(view, t, c)),
        (Set::CornucopiaGuilds, &|| {
            cornucopia_guilds::ability_arguments(view, t, c)
        }),
        (Set::Adventures, &|| {
            adventures::ability_arguments(view, t, c)
        }),
        (Set::Nocturne, &|| nocturne::ability_arguments(view, t, c)),
        (Set::Seaside, &|| seaside::ability_arguments(view, t, c)),
        (Set::Alchemy, &|| alchemy::ability_arguments(view, t, c)),
        (Set::Prosperity, &|| {
            prosperity::ability_arguments(view, t, c)
        }),
        (Set::Hinterlands, &|| {
            hinterlands::ability_arguments(view, t, c)
        }),
        (Set::Promos, &|| promos::ability_arguments(view, t, c)),
    ];
    let set = t.card.set();
    hooks
        .iter()
        .filter(|(s, _)| *s == set)
        .chain(hooks.iter().filter(|(s, _)| *s != set))
        .find_map(|(_, hook)| hook())
        .unwrap_or(Ok(vec![]))
}

/// Declared symbol dependencies for admission; evaluated even before the first play.
pub(crate) fn symbols(card: Card) -> &'static [(&'static str, &'static str)] {
    match card {
        Card::Alchemist => &[("AbilityNames", "ALCHEMIST_TOPDECK")],
        Card::Artisan => &[
            ("QuestionIds", "ARTISAN_GAIN"),
            ("QuestionIds", "ARTISAN_TOPDECK"),
            ("QuestionTypes", "GAIN"),
            ("QuestionTypes", "TOPDECK"),
        ],
        Card::Bandit => &[("QuestionIds", "BANDIT"), ("QuestionTypes", "TRASH")],
        Card::Baron => &[("QuestionIds", "BARON"), ("QuestionTypes", "DISCARD")],
        Card::Bureaucrat => &[("QuestionIds", "BUREAUCRAT"), ("QuestionTypes", "TOPDECK")],
        Card::BustlingVillage => &[
            ("QuestionIds", "BUSTLING_VILLAGE"),
            ("QuestionTypes", "PUT_IN_HAND"),
        ],
        Card::Caravan => &[("AbilityNames", "CARAVAN_ABILITY")],
        Card::Cathedral => &[
            ("AbilityNames", "CATHEDRAL"),
            ("QuestionIds", "CATHEDRAL"),
            ("QuestionTypes", "TRASH"),
        ],
        Card::Cellar => &[("QuestionIds", "CELLAR"), ("QuestionTypes", "DISCARD")],
        Card::Chapel => &[("QuestionIds", "CHAPEL"), ("QuestionTypes", "TRASH")],
        Card::Courtier => &[
            ("CardModes", "COURTIER_ACTION"),
            ("CardModes", "COURTIER_BUY"),
            ("CardModes", "COURTIER_COINS"),
            ("CardModes", "COURTIER_GOLD"),
            ("QuestionIds", "COURTIER_MODE"),
            ("QuestionIds", "COURTIER_REVEAL"),
            ("QuestionTypes", "CHOOSE_MODE"),
            ("QuestionTypes", "REVEAL"),
        ],
        Card::Courtyard => &[("QuestionIds", "COURTYARD"), ("QuestionTypes", "TOPDECK")],
        Card::Diplomat => &[
            ("AbilityNames", "DIPLOMAT_REACTION"),
            ("QuestionIds", "DIPLOMAT"),
            ("QuestionTypes", "DISCARD"),
        ],
        Card::Engineer => &[
            ("QuestionIds", "ENGINEER_GAIN"),
            ("QuestionIds", "ENGINEER_TRASH"),
            ("QuestionTypes", "GAIN"),
            ("QuestionTypes", "TRASH"),
        ],
        Card::Harbinger => &[
            ("QuestionIds", "HARBINGER_TOPDECK"),
            ("QuestionTypes", "TOPDECK"),
        ],
        Card::Haven => &[
            ("AbilityNames", "HAVEN_ABILITY"),
            ("QuestionIds", "HAVEN"),
            ("QuestionTypes", "SET_ASIDE"),
        ],
        Card::Ironworks => &[("QuestionIds", "IRONWORKS"), ("QuestionTypes", "GAIN")],
        Card::Island => &[("QuestionIds", "ISLAND"), ("QuestionTypes", "SET_ASIDE")],
        Card::Library => &[("QuestionIds", "LIBRARY"), ("QuestionTypes", "CHOOSE_MODE")],
        Card::Lighthouse => &[("AbilityNames", "LIGHTHOUSE_COIN")],
        Card::Lurker => &[
            ("CardModes", "LURKER_GAIN"),
            ("CardModes", "LURKER_TRASH"),
            ("QuestionIds", "LURKER_COMPLEX"),
            ("QuestionIds", "LURKER_GAIN"),
            ("QuestionIds", "LURKER_TRASH"),
            ("QuestionTypes", "CHOOSE_MODE"),
            ("QuestionTypes", "GAIN"),
            ("QuestionTypes", "TRASH"),
        ],
        Card::Masquerade => &[
            ("QuestionIds", "MASQUERADE_PASS"),
            ("QuestionIds", "MASQUERADE_TRASH"),
            ("QuestionTypes", "PASS"),
            ("QuestionTypes", "TRASH"),
        ],
        Card::Militia => &[("QuestionIds", "MILITIA"), ("QuestionTypes", "DISCARD")],
        Card::Mill => &[("QuestionIds", "MILL"), ("QuestionTypes", "DISCARD")],
        Card::Mine => &[
            ("QuestionIds", "MINE_GAIN"),
            ("QuestionIds", "MINE_TRASH"),
            ("QuestionTypes", "GAIN"),
            ("QuestionTypes", "TRASH"),
        ],
        Card::MiningVillage => &[
            ("QuestionIds", "MINING_VILLAGE"),
            ("QuestionTypes", "TRASH"),
        ],
        Card::Minion => &[
            ("CardModes", "MINION_COINS"),
            ("CardModes", "MINION_NEWHAND"),
            ("QuestionIds", "MINION"),
            ("QuestionTypes", "CHOOSE_MODE"),
        ],
        Card::Moat => &[("AbilityNames", "MOAT_REACTION")],
        Card::Moneylender => &[("QuestionIds", "MONEYLENDER"), ("QuestionTypes", "TRASH")],
        Card::NativeVillage => &[
            ("CardModes", "NATIVE_VILLAGE_RETURN"),
            ("CardModes", "NATIVE_VILLAGE_SET_ASIDE"),
            ("QuestionIds", "NATIVE_VILLAGE_BOTH"),
            ("QuestionTypes", "CHOOSE_MODE"),
        ],
        Card::Nobles => &[
            ("CardModes", "NOBLES_ACTIONS"),
            ("CardModes", "NOBLES_CARDS"),
            ("QuestionIds", "NOBLES"),
            ("QuestionTypes", "CHOOSE_MODE"),
        ],
        Card::Outpost => &[("AbilityNames", "OUTPOST_ABILITY")],
        Card::Patrol => &[("QuestionIds", "PATROL"), ("QuestionTypes", "ORDER_CARDS")],
        Card::Pawn => &[
            ("CardModes", "PAWN_ACTION"),
            ("CardModes", "PAWN_BUY"),
            ("CardModes", "PAWN_CARD"),
            ("CardModes", "PAWN_COIN"),
            ("QuestionIds", "PAWN"),
            ("QuestionTypes", "CHOOSE_MODE"),
        ],
        Card::Poacher => &[("QuestionIds", "POACHER"), ("QuestionTypes", "DISCARD")],
        Card::Recruiter => &[("QuestionIds", "RECRUITER"), ("QuestionTypes", "TRASH")],
        Card::Remodel => &[
            ("QuestionIds", "REMODEL_GAIN"),
            ("QuestionIds", "REMODEL_TRASH"),
            ("QuestionTypes", "GAIN"),
            ("QuestionTypes", "TRASH"),
        ],
        Card::Replace => &[
            ("QuestionIds", "REPLACE_GAIN"),
            ("QuestionIds", "REPLACE_TRASH"),
            ("QuestionTypes", "GAIN"),
            ("QuestionTypes", "TRASH"),
        ],
        Card::SecretPassage => &[
            ("QuestionIds", "SECRET_PASSAGE_INSERT"),
            ("QuestionTypes", "INSERT_INTO_DECK"),
            ("QuestionTypes", "LOCATION"),
        ],
        Card::Sentry => &[
            ("QuestionIds", "SENTRY_DISCARD"),
            ("QuestionIds", "SENTRY_TOPDECK"),
            ("QuestionIds", "SENTRY_TRASH"),
            ("QuestionTypes", "DISCARD"),
            ("QuestionTypes", "ORDER_CARDS"),
            ("QuestionTypes", "TRASH"),
        ],
        Card::Settlers => &[
            ("QuestionIds", "SETTLERS"),
            ("QuestionTypes", "PUT_IN_HAND"),
        ],
        Card::Steward => &[
            ("CardModes", "STEWARD_CARDS"),
            ("CardModes", "STEWARD_COINS"),
            ("CardModes", "STEWARD_TRASH"),
            ("QuestionIds", "STEWARD_MODE"),
            ("QuestionIds", "STEWARD_TRASH"),
            ("QuestionTypes", "CHOOSE_MODE"),
            ("QuestionTypes", "TRASH"),
        ],
        Card::Swindler => &[("QuestionIds", "SWINDLER"), ("QuestionTypes", "GAIN")],
        Card::ThroneRoom => &[("QuestionIds", "THRONE_ROOM"), ("QuestionTypes", "PLAY")],
        Card::Torturer => &[
            ("QuestionIds", "TORTURER_DISCARD_OR_CURSE"),
            ("QuestionIds", "TORTURER_MAY_DISCARD"),
            ("QuestionIds", "TORTURER_MAY_CURSE"),
            ("QuestionTypes", "COMPLEX_OR"),
            ("QuestionTypes", "DISCARD"),
            ("QuestionTypes", "BUTTON"),
        ],
        Card::TradingPost => &[("QuestionIds", "TRADING_POST"), ("QuestionTypes", "TRASH")],
        Card::Upgrade => &[
            ("QuestionIds", "UPGRADE_GAIN"),
            ("QuestionIds", "UPGRADE_TRASH"),
            ("QuestionTypes", "GAIN"),
            ("QuestionTypes", "TRASH"),
        ],
        Card::Vassal => &[("QuestionIds", "VASSAL"), ("QuestionTypes", "PLAY")],
        Card::WishingWell => &[("QuestionIds", "WISHING_WELL"), ("QuestionTypes", "WISH")],
        Card::Workshop => &[("QuestionIds", "WORKSHOP"), ("QuestionTypes", "GAIN")],
        _ => SETS
            .iter()
            .map(|s| (s.symbols)(card))
            .find(|s| !s.is_empty())
            .unwrap_or(&[]),
    }
}
