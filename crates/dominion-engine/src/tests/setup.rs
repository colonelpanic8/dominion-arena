//! Setup across sets: what one set's cards need, whichever set put them in the game, and
//! configured setup choices.

use super::*;
use crate::setup::{SetupError, build};

fn config(kingdom: &[Card], landscapes: &[Card], choices: &[(Card, &[Card])]) -> GameConfig {
    GameConfig {
        colonies: Some(false),
        shelters: Some(false),
        landscapes: landscapes.to_vec(),
        setup_choices: choices.iter().map(|&(by, c)| (by, c.to_vec())).collect(),
        ..GameConfig::new(2, kingdom.to_vec(), 3)
    }
}

fn game(kingdom: &[Card], landscapes: &[Card], choices: &[(Card, &[Card])]) -> Game {
    setup_with(config(kingdom, landscapes, choices))
}

fn black_market(g: &Game) -> Vec<Card> {
    let deck = g.ext.promos.black_market.expect("a Black Market deck");
    let mut cards: Vec<Card> = g.pile(deck).cards.iter().map(|&c| g.printed(c)).collect();
    cards.reverse();
    cards
}

#[test]
fn card_relationships_match_the_components_added_by_setup() {
    for &source in Card::ALL {
        let related = source.related();
        if (!source.def().kingdom && !source.kind().is_landscape())
            || (related.heirloom.is_none()
                && related.study.is_none()
                && related.piles.is_empty()
                && related.artifacts.is_empty()
                && related.trash.is_empty()
                && related.starting.is_empty())
        {
            continue;
        }
        let g = if source.kind().is_landscape() {
            game(&[Card::Village], &[source], &[])
        } else {
            game(&[source], &[], &[])
        };
        for &pile in Card::ALL.iter().filter(|&&c| source.uses_pile(c)) {
            assert!(g.pile_of(pile).is_some(), "{source} requires {pile}");
        }
        if let Some(study) = related.study {
            assert!(g.has_landscape(study), "{source}: {study}");
        }
        for &artifact in related.artifacts {
            assert!(
                g.artifacts.contains(&(artifact, None)),
                "{source}: {artifact}"
            );
        }
        for &card in related.trash {
            assert!(
                g.trash.iter().any(|&c| g.card(c) == card),
                "{source}: {card}"
            );
        }
        for &card in related.starting {
            for p in [P0, P1] {
                assert_eq!(g.count_owned(p, card), 1, "{source}: {card}");
            }
        }
        if let Some(heirloom) = related.heirloom {
            for p in [P0, P1] {
                assert_eq!(g.count_owned(p, heirloom), 1, "{source}: {heirloom}");
            }
        }
    }
}

#[test]
fn ordinary_pile_recipes_record_setup_counts_and_survive_depletion() {
    for players in 2..=6 {
        let mut config = config(
            &[Card::Pixie, Card::Tracker, Card::Tournament, Card::Joust],
            &[],
            &[],
        );
        config.players = players;
        let mut g = setup_with(config);
        for pile in g.piles() {
            let recipe = pile.structure.as_ref().expect("a public setup recipe");
            assert_eq!(recipe.cards.len(), 1);
            assert_eq!(
                recipe.cards[0].count as usize,
                pile.cards.len(),
                "{}",
                pile.card
            );
        }
        let copper = g.supply_pile(Card::Copper).unwrap();
        let recipe = g.pile(copper).structure.clone();
        for card in g.pile(copper).cards.clone() {
            g.move_card(card, Zone::Trash, crate::game::Pos::Top);
        }
        assert_eq!(g.pile(copper).structure, recipe);
        add_kingdom_piles(&mut g, &[Card::Port]);
        let port = g.pile(g.pile_of(Card::Port).unwrap());
        assert_eq!(port.structure.as_ref().unwrap().cards[0].count, 12);
    }
}

#[test]
fn pile_setup_recipes_match_stacked_and_rotating_piles_for_each_player_count() {
    for players in 2..=6 {
        for card in [
            Card::Encampment,
            Card::Catapult,
            Card::Patrician,
            Card::Settlers,
            Card::Gladiator,
            Card::Sauna,
            Card::Castles,
            Card::Augurs,
            Card::Clashes,
            Card::Forts,
            Card::Odysseys,
            Card::Townsfolk,
            Card::Wizards,
        ] {
            let mut config = GameConfig::new(players, vec![card], 7);
            config.shelters = Some(false);
            config.colonies = Some(false);
            let g = setup_with(config);
            let pile = g.pile(g.pile_of(card).unwrap());
            let recipe = pile.structure.as_ref().unwrap();
            assert_eq!(recipe.sample_size, None);
            assert_eq!(
                recipe.kind,
                if card.set() == Set::Allies {
                    PileKind::Rotating
                } else {
                    PileKind::Stacked
                }
            );
            let expected: Vec<_> = recipe
                .cards
                .iter()
                .flat_map(|group| std::iter::repeat_n(group.card, group.count as usize))
                .collect();
            let actual: Vec<_> = pile.cards.iter().rev().map(|&id| g.printed(id)).collect();
            assert_eq!(actual, expected, "{card}, {players} players");
            if card.set() == Set::Allies {
                assert_eq!(recipe.cards.len(), 4);
                assert!(recipe.cards.iter().all(|group| group.count == 4));
            } else if card == Card::Castles {
                assert_eq!(actual.len(), if players == 2 { 8 } else { 12 });
            } else {
                assert_eq!(
                    recipe
                        .cards
                        .iter()
                        .map(|group| group.count)
                        .collect::<Vec<_>>(),
                    [5, 5]
                );
            }
        }
    }
}

#[test]
fn pile_setup_recipes_survive_rotation_depletion_and_midgame_setup() {
    let mut g = setup(&[Card::Augurs]);
    let pile = g.pile_of(Card::Augurs).unwrap();
    let recipe = g.pile(pile).structure.clone();
    crate::cards::allies::rotate(&mut g, P0, pile);
    assert_eq!(g.card(*g.pile(pile).cards.last().unwrap()), Card::Acolyte);
    for id in g.pile(pile).cards.clone() {
        g.move_card(id, Zone::Trash, crate::game::Pos::Top);
    }
    assert_eq!(g.view(P0).pile(pile).structure(), recipe.as_ref());
    add_kingdom_piles(&mut g, &[Card::Wizards]);
    let wizards = g.pile(g.pile_of(Card::Wizards).unwrap());
    assert_eq!(wizards.structure.as_ref().unwrap().kind, PileKind::Rotating);
}

#[test]
fn pile_setup_recipes_describe_the_public_pool_before_random_sampling() {
    let g = setup(&[Card::DeathCart, Card::Knights, Card::Pickaxe]);
    for (card, groups, copies, sample_size) in [
        (Card::Ruins, 5, 10, Some(10)),
        (Card::Knights, 10, 1, None),
        (Card::Loot, 15, 2, None),
    ] {
        let pile = g.view(P0).pile(g.pile_of(card).unwrap());
        let recipe = pile.structure().unwrap();
        assert_eq!(recipe.kind, PileKind::Shuffled);
        assert_eq!(recipe.sample_size, sample_size);
        assert_eq!(recipe.cards.len(), groups);
        assert!(recipe.cards.iter().all(|group| group.count == copies));
        assert_eq!(
            pile.size(),
            sample_size.unwrap_or(groups as u32 * copies) as usize
        );
        assert_eq!(pile.top().is_none(), card == Card::Loot);
    }
}

#[test]
fn a_looter_in_the_black_market_deck_brings_ruins() {
    let g = game(
        &[Card::BlackMarket],
        &[],
        &[(Card::BlackMarket, &[Card::DeathCart])],
    );
    assert_eq!(black_market(&g), [Card::DeathCart]);
    let ruins = g.supply_pile(Card::Ruins).expect("a Ruins pile");
    assert_eq!(g.pile(ruins).cards.len(), 10);
}

#[test]
fn a_looter_set_aside_by_riverboat_or_ferryman_brings_ruins() {
    let g = game(
        &[Card::Riverboat],
        &[],
        &[(Card::Riverboat, &[Card::Cultist])],
    );
    assert_eq!(
        g.ext.rising_sun.riverboat.map(|c| g.printed(c)),
        Some(Card::Cultist)
    );
    assert!(g.supply_pile(Card::Ruins).is_some());

    let g = game(
        &[Card::Ferryman, Card::Hermit],
        &[],
        &[(Card::Ferryman, &[Card::DeathCart])],
    );
    let ferryman = g.ext.cornucopia_guilds.ferryman.expect("Ferryman's pile");
    assert_eq!(g.pile(ferryman).card, Card::DeathCart);
    assert!(!g.pile(ferryman).in_supply);
    assert!(g.supply_pile(Card::Ruins).is_some());
}

#[test]
fn horse_gainers_in_the_black_market_deck_bring_horses() {
    let g = game(
        &[Card::BlackMarket],
        &[],
        &[(Card::BlackMarket, &[Card::Groom, Card::Village])],
    );
    let horses = g.pile_of(Card::Horse).expect("a Horse pile");
    assert!(!g.pile(horses).in_supply);
    assert_eq!(g.pile(horses).cards.len(), 30);

    let dealt = (0..100).any(|seed| {
        let g = setup_with(GameConfig::new(2, vec![Card::BlackMarket], seed));
        let horse_user = [Card::Groom, Card::Livery, Card::Scrap, Card::Supplies]
            .iter()
            .any(|c| black_market(&g).contains(c));
        if horse_user {
            assert!(g.pile_of(Card::Horse).is_some(), "seed {seed}");
        }
        horse_user
    });
    assert!(dealt);
}

#[test]
fn tax_and_defiled_shrine_cover_piles_added_late_in_setup() {
    let g = game(
        &[Card::BlackMarket, Card::YoungWitch],
        &[Card::Tax, Card::DefiledShrine],
        &[
            (Card::BlackMarket, &[Card::DeathCart]),
            (Card::YoungWitch, &[Card::Hamlet]),
        ],
    );
    for card in [Card::Ruins, Card::Hamlet, Card::Copper, Card::YoungWitch] {
        let pile = g.supply_pile(card).unwrap();
        assert_eq!(g.pile(pile).debt_tokens, 1, "{card}");
    }
    for card in [Card::Ruins, Card::Hamlet] {
        assert_eq!(g.pile(g.supply_pile(card).unwrap()).vp_tokens, 2, "{card}");
    }
}

#[test]
fn tax_covers_approaching_armys_pile() {
    let g = game(
        &[Card::Village],
        &[Card::ApproachingArmy, Card::Tax],
        &[(Card::ApproachingArmy, &[Card::Militia])],
    );
    let militia = g
        .supply_pile(Card::Militia)
        .expect("Approaching Army's pile");
    assert_eq!(g.pile(militia).debt_tokens, 1);
}

#[test]
fn configured_choices_are_used() {
    let g = game(
        &[
            Card::YoungWitch,
            Card::Ferryman,
            Card::Riverboat,
            Card::Druid,
            Card::BlackMarket,
            Card::Smithy,
        ],
        &[
            Card::WayOfTheMouse,
            Card::Obelisk,
            Card::Cheap,
            Card::ApproachingArmy,
        ],
        &[
            (Card::YoungWitch, &[Card::Moat]),
            (Card::Ferryman, &[Card::Militia]),
            (Card::WayOfTheMouse, &[Card::Village]),
            (Card::Riverboat, &[Card::Laboratory]),
            (
                Card::Druid,
                &[Card::TheSeasGift, Card::TheSunsGift, Card::TheSkysGift],
            ),
            (Card::BlackMarket, &[Card::Witch, Card::Market]),
            (Card::ApproachingArmy, &[Card::Bandit]),
            (Card::Obelisk, &[Card::Moat]),
            (Card::Cheap, &[Card::Bandit]),
        ],
    );
    let st = &g.ext.cornucopia_guilds;
    assert_eq!(g.pile(st.bane.unwrap()).card, Card::Moat);
    assert_eq!(g.pile(st.ferryman.unwrap()).card, Card::Militia);
    assert_eq!(
        g.ext.menagerie.mouse.map(|c| g.printed(c)),
        Some(Card::Village)
    );
    assert_eq!(
        g.ext.rising_sun.riverboat.map(|c| g.printed(c)),
        Some(Card::Laboratory)
    );
    assert_eq!(
        g.ext.nocturne.druid,
        [Card::TheSeasGift, Card::TheSunsGift, Card::TheSkysGift]
    );
    assert!(!g.boons().draw.contains(&Card::TheSunsGift));
    assert_eq!(black_market(&g), [Card::Witch, Card::Market]);
    assert!(g.supply_pile(Card::Bandit).is_some());
    assert_eq!(g.obelisk_pile(), g.supply_pile(Card::Moat));
    let bandit = g.supply_pile(Card::Bandit).unwrap();
    assert_eq!(g.pile(bandit).traits, [Card::Cheap]);
}

#[test]
fn any_legal_card_can_be_configured() {
    // Removed cards, and a Bane and a Ferryman pile from sets not in the Kingdom.
    let kingdom = [
        Card::YoungWitch,
        Card::Ferryman,
        Card::Riverboat,
        Card::BlackMarket,
    ];
    let landscapes = [Card::WayOfTheMouse, Card::ApproachingArmy];
    let g = game(
        &kingdom,
        &landscapes,
        &[
            (Card::YoungWitch, &[Card::Moat]),
            (Card::Ferryman, &[Card::Thief]),
            (Card::WayOfTheMouse, &[Card::Woodcutter]),
            (Card::Riverboat, &[Card::Mandarin]),
            (Card::BlackMarket, &[Card::Adventurer, Card::FortuneTeller]),
            (Card::ApproachingArmy, &[Card::NobleBrigand]),
        ],
    );
    let st = &g.ext.cornucopia_guilds;
    assert_eq!(g.pile(st.bane.unwrap()).card, Card::Moat);
    assert_eq!(g.pile(st.ferryman.unwrap()).card, Card::Thief);
    assert_eq!(
        g.ext.menagerie.mouse.map(|c| g.printed(c)),
        Some(Card::Woodcutter)
    );
    assert_eq!(
        g.ext.rising_sun.riverboat.map(|c| g.printed(c)),
        Some(Card::Mandarin)
    );
    assert_eq!(black_market(&g), [Card::Adventurer, Card::FortuneTeller]);
    assert!(g.supply_pile(Card::NobleBrigand).is_some());

    // Left to chance, none of them is a removed card, and the Bane and Ferryman's pile
    // come from the sets in the Kingdom.
    for seed in 0..20 {
        let mut config = config(&kingdom, &landscapes, &[]);
        config.seed = seed;
        let g = setup_with(config);
        let sets = kingdom.map(|c| c.set());
        let st = &g.ext.cornucopia_guilds;
        for pile in [st.bane.unwrap(), st.ferryman.unwrap()] {
            let card = g.pile(pile).card;
            assert!(sets.contains(&card.set()), "seed {seed}: {card}");
        }
        let added = g.piles().iter().map(|p| p.card).chain(black_market(&g));
        for card in added.chain(g.ext.menagerie.mouse.map(|c| g.printed(c))) {
            assert!(!card.def().removed, "seed {seed}: {card}");
        }
    }
}

#[test]
fn invalid_choices_are_rejected() {
    let err = |kingdom: &[Card], landscapes: &[Card], choices: &[(Card, &[Card])]| {
        build(config(kingdom, landscapes, choices)).err()
    };
    // Bane must cost $2 or $3.
    assert_eq!(
        err(
            &[Card::YoungWitch],
            &[],
            &[(Card::YoungWitch, &[Card::Smithy])]
        ),
        Some(SetupError::InvalidChoice {
            by: Card::YoungWitch,
            choice: Card::Smithy
        })
    );
    // Already in the Kingdom.
    assert_eq!(
        err(
            &[Card::YoungWitch, Card::Moat],
            &[],
            &[(Card::YoungWitch, &[Card::Moat])]
        ),
        Some(SetupError::InvalidChoice {
            by: Card::YoungWitch,
            choice: Card::Moat
        })
    );
    assert_eq!(
        err(&[Card::Druid], &[], &[(Card::Druid, &[Card::TheSeasGift])]),
        Some(SetupError::ChoiceCount(Card::Druid))
    );
    assert_eq!(
        err(
            &[Card::BlackMarket],
            &[],
            &[(Card::BlackMarket, &[Card::Witch, Card::Witch])]
        ),
        Some(SetupError::InvalidChoice {
            by: Card::BlackMarket,
            choice: Card::Witch
        })
    );
    assert_eq!(
        err(
            &[Card::Smithy],
            &[],
            &[(Card::Riverboat, &[Card::Laboratory])]
        ),
        Some(SetupError::UnusedChoice(Card::Riverboat))
    );
    assert_eq!(
        err(
            &[Card::Smithy],
            &[Card::Obelisk],
            &[(Card::Obelisk, &[Card::Moat])]
        ),
        Some(SetupError::InvalidChoice {
            by: Card::Obelisk,
            choice: Card::Moat
        })
    );
}

#[test]
fn possession_is_rejected_in_a_kingdom_and_in_a_setup_choice() {
    let unimplemented = Some(SetupError::Unimplemented(Card::Possession));
    assert_eq!(
        build(config(&[Card::Possession], &[], &[])).err(),
        unimplemented
    );
    assert_eq!(
        build(config(
            &[Card::BlackMarket],
            &[],
            &[(Card::BlackMarket, &[Card::Possession])]
        ))
        .err(),
        unimplemented
    );
}

#[test]
fn possession_is_never_dealt_or_chosen_at_random() {
    for seed in 0..300 {
        let mut config = GameConfig::random(2, &[Set::Alchemy], seed);
        assert!(!config.kingdom.contains(&Card::Possession), "seed {seed}");
        config.kingdom[..2].copy_from_slice(&[Card::BlackMarket, Card::YoungWitch]);
        config.landscapes = vec![Card::WayOfTheMouse];
        let g = build(config).expect("setup");
        assert!(!g.cards.contains(&Card::Possession), "seed {seed}");
    }
}

#[test]
fn a_card_configured_for_one_choice_is_not_dealt_to_another() {
    // Young Witch's random Bane is chosen before Way of the Mouse's configured card.
    for seed in 0..40 {
        let mut config = config(
            &[Card::YoungWitch],
            &[Card::WayOfTheMouse],
            &[(Card::WayOfTheMouse, &[Card::Hamlet])],
        );
        config.seed = seed;
        let g = setup_with(config);
        let bane = g.ext.cornucopia_guilds.bane.unwrap();
        assert_ne!(g.pile(bane).card, Card::Hamlet, "seed {seed}");
        assert_eq!(
            g.ext.menagerie.mouse.map(|c| g.printed(c)),
            Some(Card::Hamlet)
        );
    }
}

#[test]
fn setup_choices_round_trip_through_json() {
    let config = config(
        &[Card::YoungWitch],
        &[],
        &[(Card::YoungWitch, &[Card::Moat])],
    );
    let json = serde_json::to_string(&config).unwrap();
    assert_eq!(serde_json::from_str::<GameConfig>(&json).unwrap(), config);
    let plain = GameConfig::new(2, vec![Card::Smithy], 1);
    let json = serde_json::to_string(&plain).unwrap();
    assert!(!json.contains("setup_choices"));
    assert_eq!(serde_json::from_str::<GameConfig>(&json).unwrap(), plain);
}

#[test]
fn five_and_six_players_use_two_sets_of_base_treasures() {
    for (players, coppers, provinces, curses) in [(4, 32, 12, 30), (5, 85, 15, 40), (6, 78, 18, 50)]
    {
        let mut c = config(&[Card::Gardens], &[], &[]);
        c.players = players;
        let g = setup_with(c);
        let size = |card| g.pile(g.supply_pile(card).unwrap()).cards.len();
        let doubled = if players > 4 { 2 } else { 1 };
        assert_eq!(size(Card::Copper), coppers);
        assert_eq!(size(Card::Silver), 40 * doubled);
        assert_eq!(size(Card::Gold), 30 * doubled);
        assert_eq!(size(Card::Province), provinces);
        assert_eq!(size(Card::Curse), curses);
        for card in [Card::Estate, Card::Duchy, Card::Gardens] {
            assert_eq!(size(card), 12);
        }
    }
}

#[test]
fn a_game_has_one_ally_and_one_prophecy_at_most() {
    let kingdom = [Card::Underling, Card::TeaHouse];
    let err = |landscapes: &[Card]| build(config(&kingdom, landscapes, &[])).err();
    assert_eq!(err(&[Card::IslandFolk, Card::DivineWind]), None);
    assert_eq!(
        err(&[Card::IslandFolk, Card::CaveDwellers]),
        Some(SetupError::OnlyOne(Card::IslandFolk, Card::CaveDwellers))
    );
    assert_eq!(
        err(&[Card::DivineWind, Card::ApproachingArmy]),
        Some(SetupError::OnlyOne(Card::DivineWind, Card::ApproachingArmy))
    );
}

#[test]
fn setup_rejects_more_piles_than_a_game_can_hold() {
    let kingdom: Vec<Card> = Card::kingdom_cards()
        .filter(|c| IMPLEMENTED.contains(&c.set()) && *c != Card::Possession)
        .take(260)
        .collect();
    assert_eq!(
        build(GameConfig::new(2, kingdom, 3)).err(),
        Some(SetupError::TooManyPiles)
    );
}

/// `GameConfig::random` as it dealt before slots: kept so that seeds keep their kingdoms.
fn rulebook_deal(players: u8, sets: &[Set], seed: u64) -> GameConfig {
    let mut rng = ChaCha8Rng::seed_from_u64(seed ^ 0x9e37_79b9_7f4a_7c15);
    let mut stack: Vec<Card> = Card::ALL
        .iter()
        .copied()
        .filter(|c| sets.contains(&c.set()) && !c.def().removed)
        .filter(|c| c.def().kingdom || crate::SLOT_KINDS.contains(&c.kind()))
        .collect();
    stack.shuffle(&mut rng);
    let mut config = GameConfig::new(players, vec![], seed);
    for card in stack {
        if config.kingdom.len() == 10 {
            break;
        }
        if card.def().kingdom {
            config.kingdom.push(card);
        } else if config.landscapes.len() < 2
            && !(card.kind() == Kind::Way
                && config.landscapes.iter().any(|l| l.kind() == Kind::Way))
        {
            config.landscapes.push(card);
        }
    }
    config
}

#[test]
fn a_deal_without_rules_is_the_rulebooks() {
    let sets = [Set::Base, Set::Adventures, Set::Menagerie, Set::Renaissance];
    for seed in 0..300 {
        assert_eq!(
            GameConfig::random(2, &sets, seed),
            rulebook_deal(2, &sets, seed)
        );
    }
}

#[test]
fn a_deal_keeps_required_cards_takes_one_from_each_named_set_and_skips_banned_ones() {
    let banned = [
        Card::Village,
        Card::Militia,
        Card::Chapel,
        Card::Cellar,
        Card::Moat,
    ];
    let rules = DealRules {
        sets: vec![Set::Base],
        kingdom: vec![Card::Smithy, Card::Witch],
        from_sets: vec![Set::Seaside, Set::Seaside],
        banned: banned.to_vec(),
        ..DealRules::default()
    };
    for seed in 0..200 {
        let c = GameConfig::deal(2, &rules, seed);
        assert_eq!(c.kingdom.len(), 10);
        assert_eq!(&c.kingdom[..2], &[Card::Smithy, Card::Witch]);
        assert_eq!(
            c.kingdom.iter().filter(|k| k.set() == Set::Seaside).count(),
            2
        );
        assert!(
            c.kingdom
                .iter()
                .all(|k| !banned.contains(k) && k.def().kingdom)
        );
        assert!(
            c.kingdom
                .iter()
                .all(|k| matches!(k.set(), Set::Base | Set::Seaside))
        );
        let distinct: std::collections::BTreeSet<_> = c.kingdom.iter().collect();
        assert_eq!(distinct.len(), 10);
        setup_with(GameConfig {
            colonies: Some(false),
            shelters: Some(false),
            ..c
        });
    }
}

#[test]
fn removed_cards_are_dealt_only_from_the_sets_named_for_them() {
    let deal = |sets: &[Set], from_sets: &[Set], removed_from: &[Set]| {
        let rules = DealRules {
            sets: sets.to_vec(),
            from_sets: from_sets.to_vec(),
            removed_from: removed_from.to_vec(),
            ..DealRules::default()
        };
        let mut removed = std::collections::BTreeSet::new();
        for seed in 0..200 {
            let kingdom = GameConfig::deal(2, &rules, seed).kingdom;
            assert_eq!(kingdom.len(), 10);
            removed.extend(kingdom.into_iter().filter(|c| c.def().removed));
        }
        removed
    };
    let both = [Set::Prosperity, Set::Seaside];
    assert!(deal(&both, &[], &[]).is_empty());
    let dealt = deal(&both, &[], &[Set::Prosperity]);
    assert!(dealt.contains(&Card::Goons));
    assert!(dealt.iter().all(|c| c.set() == Set::Prosperity));
    assert!(deal(&[Set::Base], &[], &[Set::Prosperity]).is_empty());
    assert!(!deal(&[Set::Menagerie], &[Set::Prosperity], &[Set::Prosperity]).is_empty());
}

#[test]
fn landscape_slots_take_only_their_kinds_and_ones_that_cannot_stay_empty_are_filled() {
    let event = 1 << 0;
    let project_or_way = (1 << 2) | (1 << 3);
    let rules = DealRules {
        sets: vec![Set::Base, Set::Adventures, Set::Renaissance, Set::Menagerie],
        landscapes: vec![Card::Delve],
        slots: Some(vec![
            LandscapeSlot {
                kinds: event,
                optional: false,
            },
            LandscapeSlot {
                kinds: project_or_way,
                optional: false,
            },
        ]),
        ..DealRules::default()
    };
    for seed in 0..200 {
        let c = GameConfig::deal(2, &rules, seed);
        assert_eq!(c.kingdom.len(), 10);
        assert_eq!(c.landscapes[0], Card::Delve);
        let dealt = &c.landscapes[1..];
        assert_eq!(dealt.len(), 2, "{dealt:?}");
        assert_eq!(dealt.iter().filter(|l| l.kind() == Kind::Event).count(), 1);
        assert_eq!(
            dealt
                .iter()
                .filter(|l| matches!(l.kind(), Kind::Project | Kind::Way))
                .count(),
            1
        );
    }
    let none = DealRules {
        sets: vec![Set::Adventures],
        slots: Some(vec![]),
        ..DealRules::default()
    };
    assert!((0..50).all(|s| GameConfig::deal(2, &none, s).landscapes.is_empty()));
}

fn arcana_pool() -> Vec<Card> {
    crate::FeaturedPool::of_set(Set::Arcana).collect()
}

#[test]
fn a_featured_pool_fills_its_slots_first_and_the_rest_is_dealt_as_usual() {
    let pool = arcana_pool();
    assert_eq!(pool.len(), 28, "{pool:?}");
    let rules = DealRules {
        sets: vec![Set::Base, Set::Intrigue, Set::Renaissance],
        kingdom: vec![Card::Smithy],
        banned: vec![Card::LabRats],
        featured: Some(crate::FeaturedPool::new(pool.clone())),
        ..DealRules::default()
    };
    for seed in 0..100 {
        let c = GameConfig::deal(2, &rules, seed);
        assert_eq!(c, GameConfig::deal(2, &rules, seed));
        assert_eq!(c.featured, rules.featured);
        assert_eq!(c.kingdom.len(), 10);
        assert_eq!(c.kingdom[0], Card::Smithy);
        let featured = &c.kingdom[1..4];
        assert!(featured.iter().all(|k| pool.contains(k)), "{c:?}");
        assert!(!c.kingdom.contains(&Card::LabRats));
        assert!(c.kingdom[4..].iter().all(|k| rules.sets.contains(&k.set())));
        let distinct: std::collections::BTreeSet<_> = c.kingdom.iter().collect();
        assert_eq!(distinct.len(), 10);
        assert!(pool.contains(&c.landscapes[0]), "{c:?}");
        assert!(c.landscapes.len() <= 2);
        setup_with(GameConfig {
            colonies: Some(false),
            shelters: Some(false),
            ..c
        });
    }
    let dealt: std::collections::BTreeSet<Vec<Card>> = (0..30)
        .map(|seed| GameConfig::deal(2, &rules, seed).kingdom[1..4].to_vec())
        .collect();
    assert!(dealt.len() > 5, "{dealt:?}");
}

#[test]
fn a_featured_pool_deals_no_more_than_it_has_or_than_fits() {
    let pool = crate::FeaturedPool {
        cards: vec![Card::Settlement, Card::Survey, Card::Cairn],
        kingdom: 5,
        landscapes: 3,
        preset: None,
    };
    let rules = DealRules {
        sets: vec![Set::Base],
        slots: Some(vec![DEFAULT_SLOTS[0]]),
        featured: Some(pool),
        ..DealRules::default()
    };
    let only = |kingdom, landscapes, cards: &[Card]| DealRules {
        featured: Some(crate::FeaturedPool {
            cards: cards.to_vec(),
            kingdom,
            landscapes,
            preset: None,
        }),
        ..rules.clone()
    };
    for seed in 0..40 {
        let c = GameConfig::deal(2, &rules, seed);
        let mut featured = c.kingdom[..2].to_vec();
        featured.sort();
        assert_eq!(featured, [Card::Settlement, Card::Survey]);
        assert_eq!(c.kingdom.len(), 10);
        assert_eq!(c.landscapes, [Card::Cairn]);

        let landscapes = GameConfig::deal(2, &only(3, 1, &[Card::Cairn, Card::Geology]), seed);
        assert!(landscapes.kingdom.iter().all(|k| k.set() == Set::Base));
        assert_eq!(landscapes.landscapes.len(), 1);
        assert!(matches!(
            landscapes.landscapes[0],
            Card::Cairn | Card::Geology
        ));

        let kingdom = GameConfig::deal(2, &only(1, 0, &[Card::Scribe, Card::Cairn]), seed);
        assert_eq!(kingdom.kingdom[0], Card::Scribe);
        assert!(!kingdom.landscapes.contains(&Card::Cairn));

        let none = GameConfig::deal(2, &only(0, 0, &[Card::Scribe]), seed);
        let plain = GameConfig::deal(
            2,
            &DealRules {
                featured: None,
                ..rules.clone()
            },
            seed,
        );
        assert_eq!(
            (none.kingdom, none.landscapes),
            (plain.kingdom, plain.landscapes)
        );
    }
}

#[test]
fn a_featured_pool_must_name_cards_a_deal_can_feature() {
    let refused = |cards: Vec<Card>| {
        build(GameConfig {
            featured: Some(crate::FeaturedPool::new(cards)),
            ..config(&[Card::Village], &[], &[])
        })
        .err()
    };
    assert_eq!(refused(vec![]), Some(SetupError::EmptyPool));
    for card in [
        Card::Copper,
        Card::Horse,
        Card::DameAnna,
        Card::FellowshipOfScribes,
    ] {
        assert_eq!(
            refused(vec![Card::Survey, card]),
            Some(SetupError::NotFeaturable(card))
        );
    }
    assert_eq!(
        refused(vec![Card::Possession]),
        Some(SetupError::Unimplemented(Card::Possession))
    );
    assert_eq!(
        refused(vec![Card::Survey, Card::Survey]),
        Some(SetupError::Duplicate(Card::Survey))
    );
    assert_eq!(
        refused(vec![Card::Survey, Card::Cairn, Card::Knights]),
        None
    );
}

/// The log is complete by itself: piles joining during play are logged, with what their
/// setup makes in the open (a Bane, Necromancer's Zombies in the trash), before what that
/// setup gives (Baker's Coffers).
#[test]
fn piles_joining_during_play_are_logged_before_what_their_setup_gives() {
    let mut g = game(&[Card::Smithy], &[], &[]);
    g.start();
    let n = g.log().len();
    add_kingdom_piles(&mut g, &[Card::YoungWitch, Card::Baker, Card::Necromancer]);
    let log = &g.log()[n..];
    let at = |e: &Event| log.iter().position(|l| l == e);
    let added = |card: Card| {
        let pile = g.supply_pile(card).unwrap();
        at(&Event::PileAdded {
            pile,
            count: g.pile(pile).cards.len(),
            supply: true,
        })
        .unwrap_or_else(|| panic!("{card}: {log:#?}"))
    };
    let bane = g.ext.cornucopia_guilds.bane.unwrap();
    let noted = at(&Event::Noted {
        note: g
            .view(P0)
            .notes()
            .into_iter()
            .find(|n| n.pile == Some(bane))
            .unwrap(),
    });
    assert!(noted > Some(added(g.pile(bane).card)));
    let coffers = log.iter().position(|e| {
        matches!(
            e,
            Event::Counter {
                counter: Counter::Coffers,
                ..
            }
        )
    });
    assert!(coffers > Some(added(Card::Baker)));
    let zombie = Event::Added {
        card: Card::ZombieSpy,
        to: Some(Zone::Trash),
    };
    assert!(at(&zombie).is_some(), "{log:#?}");
}

fn drawn(g: &Game, p: PlayerId) -> Vec<Card> {
    let player = g.player(p);
    let named = |c: &CardId| g.printed(*c);
    (player.hand.iter().map(named))
        .chain(player.deck.iter().rev().map(named))
        .collect()
}

#[test]
fn a_chosen_opening_is_every_players_first_draws() {
    use Card::*;
    let plain = vec![
        Copper, Copper, Copper, Copper, Copper, Estate, Copper, Estate, Copper, Estate,
    ];
    let heirloom = vec![
        Estate, Goat, Copper, Copper, Estate, Copper, Copper, Copper, Estate, Copper,
    ];
    let shelters = vec![
        Necropolis,
        Copper,
        Copper,
        Copper,
        Copper,
        Hovel,
        OvergrownEstate,
        Copper,
        Copper,
        Copper,
    ];
    for (kingdom, sheltered, opening) in [
        (Village, false, plain),
        (Pixie, false, heirloom),
        (Village, true, shelters),
    ] {
        for seed in 0..5 {
            let g = setup_with(GameConfig {
                shelters: Some(sheltered),
                opening: Some(opening.clone()),
                ..GameConfig::new(2, vec![kingdom], seed)
            });
            assert_eq!(drawn(&g, P0), opening);
            assert_eq!(drawn(&g, P1), opening);
        }
    }
}

#[test]
fn an_opening_is_exactly_the_starting_cards() {
    use Card::*;
    let opening = |estates| {
        let mut cards = vec![Copper; 7];
        cards.extend(vec![Estate; estates]);
        cards
    };
    for (kingdom, given) in [
        (Village, opening(2)),
        (Village, opening(4)),
        (Pixie, opening(3)),
    ] {
        let config = GameConfig {
            opening: Some(given),
            ..config(&[kingdom], &[], &[])
        };
        assert!(matches!(build(config), Err(SetupError::Opening(_))));
    }
}

#[test]
fn nothing_adds_an_excluded_card_at_random() {
    use Card::*;
    let excluded: Vec<Card> = Card::ALL
        .iter()
        .copied()
        .filter(|c| c.set() != Set::Base && c.set() != Set::RisingSun)
        .collect();
    let allowed = |c: Card| !excluded.contains(&c.def().pile.unwrap_or(c));
    let added = |g: &Game, configured: &[Card]| -> Vec<Card> {
        (g.piles.iter().map(|p| p.card))
            .filter(|c| c.def().kingdom && !configured.contains(c))
            .collect()
    };
    let start = |kingdom: &[Card], landscapes: &[Card], seed| {
        setup_with(GameConfig {
            excluded: excluded.clone(),
            seed,
            ..config(kingdom, landscapes, &[])
        })
    };
    for seed in 0..20 {
        let kingdom = [BlackMarket, YoungWitch, Riverboat];
        let g = start(&kingdom, &[ApproachingArmy, WayOfTheMouse], seed);
        assert!(black_market(&g).into_iter().all(allowed));
        let cards = added(&g, &kingdom);
        assert!(cards.len() >= 4 && cards.into_iter().all(allowed));

        let mut g = start(&[TeaHouse], &[DivineWind], seed);
        g.prophecy = Some((DivineWind, 1));
        hand(&mut g, P0, &[TeaHouse]);
        g.start();
        play(&mut g, TeaHouse);
        let cards = added(&g, &[TeaHouse]);
        assert!(cards.len() >= 10 && cards.into_iter().all(allowed));
    }
}

#[test]
fn a_game_goes_on_with_what_is_left_when_most_cards_are_excluded() {
    use Card::*;
    let kingdom = [BlackMarket, YoungWitch, Ferryman, Riverboat, TeaHouse];
    for left in [&[][..], &[Moat], &[Moat, Market, Smithy]] {
        let allowed = [&kingdom[..], left].concat();
        let excluded = (Card::ALL.iter().copied())
            .filter(|c| (c.def().kingdom || c.kind().is_landscape()) && !allowed.contains(c));
        let mut g = setup_with(GameConfig {
            excluded: excluded.collect(),
            ..config(&kingdom, &[WayOfTheMouse, DivineWind], &[])
        });
        let joined = |g: &Game| -> Vec<Card> {
            (g.piles.iter().map(|p| p.card))
                .filter(|c| c.def().kingdom && !kingdom.contains(c))
                .collect()
        };
        assert!(
            joined(&g).iter().all(|c| left.contains(c)),
            "{:?}",
            joined(&g)
        );
        g.prophecy = Some((DivineWind, 1));
        hand(&mut g, P0, &[TeaHouse]);
        g.start();
        play(&mut g, TeaHouse);
        // Divine Wind sets up what it may, fewer than ten piles here.
        assert!(
            joined(&g).iter().all(|c| left.contains(c)),
            "{:?}",
            joined(&g)
        );
        assert!(g.pending().is_some());
    }
}

#[test]
fn a_given_choice_may_be_empty_only_where_cards_can_be_excluded() {
    use crate::chance::{Outcomes, Site};
    use Card::*;
    let boons: Vec<Card> = (Card::ALL.iter().copied())
        .filter(|c| c.kind() == Kind::Boon)
        .collect();
    let refused = |by: Card, landscapes: &[Card]| {
        let mut outcomes = Outcomes::default();
        outcomes.push(Site::Fates { hexes: false }, boons.clone(), None);
        outcomes.push(Site::Choice(by), vec![], None);
        let kingdom = match landscapes {
            [] => vec![by, Village],
            _ => vec![Village],
        };
        let g = Game::new_given(config(&kingdom, landscapes, &[]), outcomes).unwrap();
        // The opening decks, which weren't given, are refused when nothing before them is.
        g.chance_refused().unwrap().site == Site::Choice(by)
    };
    assert!(refused(Druid, &[]));
    assert!(refused(Obelisk, &[Obelisk]));
    assert!(refused(Fated, &[Fated]));
    for by in [YoungWitch, Ferryman, Riverboat, BlackMarket] {
        assert!(!refused(by, &[]), "{by:?}");
    }
    assert!(!refused(WayOfTheMouse, &[WayOfTheMouse]));
}

#[test]
fn a_settled_config_names_the_only_card_left() {
    use Card::*;
    let left = [Poet, Underling, DivineWind, CityState];
    let excluded = (Card::ALL.iter().copied())
        .filter(|c| (c.def().kingdom || c.kind().is_landscape()) && !left.contains(c));
    let settled = GameConfig {
        excluded: excluded.collect(),
        ..config(&[Poet, Underling], &[], &[])
    }
    .settled()
    .unwrap();
    let mut landscapes = settled.landscapes;
    landscapes.sort_by_key(|c| c.name());
    assert_eq!(landscapes, [CityState, DivineWind]);
}

#[test]
fn a_settled_config_makes_the_same_game_under_any_seed() {
    let made = |config: &GameConfig| {
        let g = crate::setup::build(config.clone()).unwrap();
        let mut piles: Vec<_> = (g.piles().iter())
            .map(|p| {
                let mut cards: Vec<Card> = p.cards.iter().map(|&c| g.printed(c)).collect();
                cards.sort();
                if p.card == Card::Ruins {
                    cards = vec![Card::Ruins; cards.len()];
                }
                (p.card, cards, p.in_supply, p.traits.clone())
            })
            .collect();
        piles.sort();
        let mut landscapes = g.landscapes().to_vec();
        landscapes.sort();
        let mut notes: Vec<_> = (crate::cards::notes(&g).into_iter())
            .map(|n| (n.source, n.pile.map(|p| g.pile(p).card), n.card, n.count))
            .collect();
        notes.sort();
        (piles, landscapes, g.prophecy(), notes)
    };
    let mut chosen = 0;
    let deciders = [
        Card::YoungWitch,
        Card::Ferryman,
        Card::BlackMarket,
        Card::Druid,
        Card::Riverboat,
    ];
    for seed in 0..400 {
        let mut dealt = GameConfig::random(2, IMPLEMENTED, seed);
        let by = deciders[seed as usize % deciders.len()];
        if !dealt.kingdom.contains(&by) {
            dealt.kingdom[0] = by;
        }
        let settled = dealt.settled().unwrap();
        chosen += settled.setup_choices.len();
        let first = made(&dealt);
        for other in [seed, seed + 10_000] {
            let again = GameConfig {
                seed: other,
                ..settled.clone()
            };
            assert!(made(&again) == first, "seed {seed}: {settled:?}");
        }
    }
    assert!(chosen >= 400, "{chosen}");
}
