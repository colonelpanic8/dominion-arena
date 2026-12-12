use super::*;

#[test]
fn throne_room_plays_twice() {
    let mut g = setup(&[Card::ThroneRoom, Card::Smithy]);
    hand(&mut g, P0, &[Card::ThroneRoom, Card::Smithy, Card::Estate]);
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    play(&mut g, Card::ThroneRoom);
    choose_kinds(&mut g, &[Card::Smithy]);
    assert_eq!(g.hand(P0).len(), 1 + 6);
    assert_eq!(kinds(&g, g.in_play(P0)), [Card::ThroneRoom, Card::Smithy]);
    assert_eq!(
        g.turn().played,
        [Card::ThroneRoom, Card::Smithy, Card::Smithy]
    );
}

#[test]
fn moat_blocks_militia() {
    let mut g = setup(&[Card::Militia, Card::Moat]);
    hand(&mut g, P0, &[Card::Militia]);
    hand(
        &mut g,
        P1,
        &[
            Card::Moat,
            Card::Copper,
            Card::Copper,
            Card::Estate,
            Card::Estate,
        ],
    );
    g.start();
    play(&mut g, Card::Militia);
    let d = g.pending().unwrap();
    assert_eq!((d.player, d.purpose), (P1, Purpose::Trigger));
    respond(&mut g, Response::option(Opt::Trigger(0)));
    assert_eq!(g.hand(P1).len(), 5);
    assert_eq!(g.turn().coins, 2);
    assert_eq!(g.pending().unwrap().player, P0);
    let revealed = Event::Revealed {
        player: P1,
        card: Card::Moat,
    };
    let unaffected = Event::Unaffected {
        player: P1,
        attack: Card::Militia,
        by: Card::Moat,
    };
    assert!(logged_in_order(&g, &[revealed, unaffected]));
}

/// Two Moats are one option; once one is revealed the other can't matter and isn't offered.
#[test]
fn two_moats_are_one_option() {
    let mut g = setup(&[Card::Militia, Card::Moat]);
    hand(&mut g, P0, &[Card::Militia]);
    hand(
        &mut g,
        P1,
        &[
            Card::Moat,
            Card::Moat,
            Card::Copper,
            Card::Estate,
            Card::Estate,
        ],
    );
    g.start();
    play(&mut g, Card::Militia);
    assert_eq!(
        super::intrigue::trigger_labels(&g),
        ["Moat: reveal it to be unaffected (optional)", "Decline"]
    );
    respond(&mut g, Response::option(Opt::Trigger(0)));
    assert_eq!(g.hand(P1).len(), 5);
    assert_eq!(g.pending().unwrap().player, P0);
}

#[test]
fn declining_two_moats_declines_both() {
    let mut g = setup(&[Card::Militia, Card::Moat]);
    hand(&mut g, P0, &[Card::Militia]);
    hand(
        &mut g,
        P1,
        &[
            Card::Moat,
            Card::Moat,
            Card::Copper,
            Card::Estate,
            Card::Estate,
        ],
    );
    g.start();
    play(&mut g, Card::Militia);
    no(&mut g);
    assert_eq!(
        (g.pending().unwrap().player, purpose(&g)),
        (P1, Purpose::Discard)
    );
}

#[test]
fn militia_without_moat_discards_to_three() {
    let mut g = setup(&[Card::Militia, Card::Moat]);
    hand(&mut g, P0, &[Card::Militia]);
    hand(
        &mut g,
        P1,
        &[
            Card::Moat,
            Card::Copper,
            Card::Copper,
            Card::Estate,
            Card::Estate,
        ],
    );
    g.start();
    play(&mut g, Card::Militia);
    no(&mut g);
    assert_eq!(
        (g.pending().unwrap().player, purpose(&g)),
        (P1, Purpose::Discard)
    );
    choose_kinds(&mut g, &[Card::Estate, Card::Estate]);
    assert_eq!(hand_kinds(&g, P1), [Card::Moat, Card::Copper, Card::Copper]);
}

#[test]
fn merchant_boosts_first_silver_only() {
    let mut g = setup(&[Card::Merchant]);
    hand(
        &mut g,
        P0,
        &[Card::Merchant, Card::Silver, Card::Silver, Card::Copper],
    );
    deck(&mut g, P0, &[Card::Estate; 5]);
    g.start();
    play(&mut g, Card::Merchant);
    play(&mut g, Card::Silver);
    play(&mut g, Card::Silver);
    play(&mut g, Card::Copper);
    assert_eq!(g.turn().coins, 2 + 1 + 2 + 1);
}

#[test]
fn merchant_after_a_silver_does_nothing() {
    let mut g = setup(&[Card::Merchant, Card::Village]);
    hand(&mut g, P0, &[Card::Village, Card::Merchant, Card::Silver]);
    deck(&mut g, P0, &[Card::Estate, Card::Silver, Card::Estate]);
    g.start();
    play(&mut g, Card::Village);
    play(&mut g, Card::Merchant);
    play(&mut g, Card::Silver);
    play(&mut g, Card::Silver);
    assert_eq!(g.turn().coins, 2 + 1 + 2);
}

/// Merchant's page: "if playing a Silver causes you to play a Merchant (e.g. you trash a
/// Catacombs with Sauna, gain a Merchant, and play it with Innovation), you'll get +$1."
#[test]
fn merchant_played_while_the_first_silver_resolves_boosts_it() {
    let mut g = setup(&[Card::Sauna, Card::Catacombs, Card::Merchant]);
    g.players[0].projects.push(Card::Innovation);
    hand(&mut g, P0, &[Card::Sauna, Card::Silver, Card::Catacombs]);
    deck(&mut g, P0, &[Card::Estate; 3]);
    g.start();
    play(&mut g, Card::Sauna);
    end_phase(&mut g);
    play(&mut g, Card::Silver);
    super::intrigue::trigger(&mut g, Card::Sauna);
    choose_kinds(&mut g, &[Card::Catacombs]);
    choose_pile(&mut g, Card::Merchant);
    super::intrigue::trigger(&mut g, Card::Innovation);
    assert_eq!(g.turn().played, [Card::Sauna, Card::Silver, Card::Merchant]);
    assert_eq!(g.turn().coins, 2 + 1);
}

/// The first Silver is the one played first, even when Kiln's copy of it is played (Mining
/// Road) while it is resolved.
#[test]
fn merchant_boosts_the_first_silver_played_when_kiln_plays_a_copy_first() {
    let mut g = setup(&[Card::Merchant, Card::Kiln, Card::MiningRoad]);
    hand(
        &mut g,
        P0,
        &[Card::Merchant, Card::MiningRoad, Card::Kiln, Card::Silver],
    );
    deck(&mut g, P0, &[Card::Estate; 5]);
    g.start();
    play(&mut g, Card::Merchant);
    play(&mut g, Card::MiningRoad);
    play(&mut g, Card::Kiln);
    play(&mut g, Card::Silver);
    super::intrigue::trigger(&mut g, Card::Kiln);
    yes(&mut g);
    super::intrigue::trigger(&mut g, Card::MiningRoad);
    while purpose(&g) == Purpose::Trigger {
        respond(&mut g, Response::option(Opt::Trigger(0)));
    }
    assert_eq!(g.turn().coins, 4 + 2 + 2 + 1);
}

/// "This turn" is anyone's: played on another player's turn, Merchant's +$1 is $ got,
/// though it is no one's to spend.
#[test]
fn merchant_on_another_players_turn_boosts_its_players_first_silver() {
    let mut g = setup(&[Card::Merchant]);
    hand(&mut g, P1, &[Card::Merchant, Card::Silver, Card::Silver]);
    g.start();
    play_out_of_turn(&mut g, P1, Card::Merchant);
    play_out_of_turn(&mut g, P1, Card::Silver);
    play_out_of_turn(&mut g, P1, Card::Silver);
    assert_eq!(g.player(P1).coins_got, 2 + 1 + 2);
    assert_eq!(g.turn().coins, 0);
}

#[test]
fn thief_resumes_each_opponents_trash_and_gain_choices() {
    let mut g = setup_with(GameConfig::new(3, vec![Card::Thief], 7));
    hand(&mut g, P0, &[Card::Thief]);
    hand(&mut g, P1, &[]);
    hand(&mut g, P2, &[]);
    let first = deck(&mut g, P1, &[Card::Silver, Card::Gold]);
    let second = deck(&mut g, P2, &[Card::Gold, Card::Copper]);
    g.start();
    play(&mut g, Card::Thief);
    for (cards, gain) in [(&first, true), (&second, false)] {
        assert_eq!(purpose(&g), Purpose::Trash);
        g = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
        choose(&mut g, &[cards[1]]);
        assert_eq!(purpose(&g), Purpose::Gain);
        g = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
        if gain {
            yes(&mut g);
        } else {
            no(&mut g);
        }
    }
    assert_eq!(g.player(P0).discard, [first[1]]);
    assert_eq!(g.player(P1).discard, [first[0]]);
    assert_eq!(g.player(P2).discard, [second[0]]);
    assert!(g.trash().contains(&second[1]));
}

#[test]
fn library_sets_aside_actions_and_discards_them() {
    let mut g = setup(&[Card::Library, Card::Village]);
    hand(&mut g, P0, &[Card::Library, Card::Copper, Card::Copper]);
    deck(
        &mut g,
        P0,
        &[
            Card::Village,
            Card::Copper,
            Card::Copper,
            Card::Copper,
            Card::Copper,
            Card::Gold,
            Card::Silver,
        ],
    );
    g.start();
    play(&mut g, Card::Library);
    assert_eq!(purpose(&g), Purpose::SetAside);
    yes(&mut g);
    assert_eq!(g.hand(P0).len(), 7);
    assert_eq!(kinds(&g, &g.player(P0).discard), [Card::Village]);
    assert_eq!(deck_kinds(&g, P0), [Card::Silver]);
}

#[test]
fn sentry_trashes_and_reorders() {
    let mut g = setup(&[Card::Sentry]);
    hand(&mut g, P0, &[Card::Sentry]);
    deck(
        &mut g,
        P0,
        &[
            Card::Copper,
            Card::Curse,
            Card::Gold,
            Card::Estate,
            Card::Silver,
        ],
    );
    g.start();
    play(&mut g, Card::Sentry);
    assert_eq!(kinds(&g, &candidates(&g)), [Card::Curse, Card::Gold]);
    choose_kinds(&mut g, &[Card::Curse]);
    choose(&mut g, &[]);
    assert_eq!(kinds(&g, g.trash()).last(), Some(&Card::Curse));
    assert_eq!(deck_kinds(&g, P0), [Card::Gold, Card::Estate, Card::Silver]);
}

/// A game saved mid-look before holds had marks goes on as if it had them.
#[test]
fn a_look_saved_before_holds_had_marks_still_ends() {
    let mut g = setup(&[Card::Sentry]);
    hand(&mut g, P0, &[Card::Sentry]);
    deck(
        &mut g,
        P0,
        &[Card::Copper, Card::Estate, Card::Silver, Card::Gold],
    );
    g.start();
    play(&mut g, Card::Sentry);
    let mut save = serde_json::to_value(&g).unwrap();
    for key in ["moved", "clock", "last_put"] {
        save.as_object_mut().unwrap().remove(key);
    }
    for hold in save["holds"].as_array_mut().unwrap() {
        hold.as_object_mut().unwrap().remove("at");
    }
    let mut g: Game = serde_json::from_value(save).unwrap();
    choose_kinds(&mut g, &[Card::Estate]);
    choose(&mut g, &[]);
    assert_eq!(kinds(&g, g.trash()).last(), Some(&Card::Estate));
    assert_eq!(deck_kinds(&g, P0), [Card::Silver, Card::Gold]);
    assert!(g.player(P0).looking.is_empty());
}

/// Trashing an Overgrown Estate draws a card in the middle of Sentry: the cards Sentry
/// looks at are off the deck, so it draws the next one down.
#[test]
fn a_draw_in_the_middle_of_sentry_takes_the_card_under_the_ones_it_looks_at() {
    let mut g = setup(&[Card::Sentry]);
    hand(&mut g, P0, &[Card::Sentry]);
    deck(
        &mut g,
        P0,
        &[
            Card::Copper,
            Card::OvergrownEstate,
            Card::Gold,
            Card::Silver,
        ],
    );
    g.start();
    play(&mut g, Card::Sentry);
    choose_kinds(&mut g, &[Card::OvergrownEstate]);
    // Discard nothing and put back whatever Sentry still has.
    while g.pending().is_some_and(|d| d.source == Some(Card::Sentry)) {
        let keep = match purpose(&g) {
            Purpose::Discard => vec![],
            _ => candidates(&g),
        };
        choose(&mut g, &keep);
    }
    assert_eq!(hand_kinds(&g, P0), [Card::Copper, Card::Silver]);
    assert_eq!(deck_kinds(&g, P0), [Card::Gold]);
    assert!(g.player(P0).discard.is_empty());
}

/// P1's Silver is trashed: Market Square gains a Gold, which lets Sheepdog draw 2. The
/// cards Bandit revealed are off the deck, so those are the two under them; Bandit then
/// discards the Estate.
#[test]
fn a_draw_in_the_middle_of_bandit_takes_the_cards_under_the_revealed_ones() {
    let mut g = setup(&[Card::Bandit, Card::MarketSquare, Card::Sheepdog]);
    hand(&mut g, P0, &[Card::Bandit]);
    hand(&mut g, P1, &[Card::MarketSquare, Card::Sheepdog]);
    deck(
        &mut g,
        P1,
        &[Card::Silver, Card::Estate, Card::Copper, Card::Copper],
    );
    discard(&mut g, P1, &[]);
    g.start();
    play(&mut g, Card::Bandit);
    super::intrigue::trigger(&mut g, Card::MarketSquare);
    super::intrigue::trigger(&mut g, Card::Sheepdog);
    assert_eq!(hand_kinds(&g, P1), [Card::Copper, Card::Copper]);
    assert_eq!(
        kinds(&g, &g.player(P1).discard),
        [Card::MarketSquare, Card::Gold, Card::Estate]
    );
}

#[test]
fn vassal_shuffles_and_plays_the_discarded_action() {
    let mut g = setup(&[Card::Vassal, Card::Smithy]);
    hand(&mut g, P0, &[Card::Vassal]);
    deck(&mut g, P0, &[]);
    discard(&mut g, P0, &[Card::Smithy]);
    g.start();
    play(&mut g, Card::Vassal);
    let d = g.pending().unwrap();
    assert_eq!((d.purpose, d.source), (Purpose::Play, Some(Card::Vassal)));
    yes(&mut g);
    assert!(g.log().contains(&Event::Shuffled { player: P0 }));
    assert_eq!(kinds(&g, g.in_play(P0)), [Card::Vassal, Card::Smithy]);
}

/// Vassal discards the top card without revealing it, so a Patron gives no Coffers.
#[test]
fn vassal_does_not_reveal_the_card_it_discards() {
    let mut g = setup(&[Card::Vassal, Card::Patron]);
    hand(&mut g, P0, &[Card::Vassal]);
    deck(&mut g, P0, &[Card::Patron, Card::Copper]);
    g.start();
    play(&mut g, Card::Vassal);
    assert_eq!(purpose(&g), Purpose::Play);
    assert!(g.log().contains(&Event::Discarded {
        player: P0,
        card: Card::Patron
    }));
    assert_eq!(g.player(P0).coffers, 0);
}

#[test]
fn gardens_count_owned_cards() {
    let mut g = setup(&[Card::Gardens]);
    g.start();
    for _ in 0..19 {
        g.create(Card::Gardens, Zone::Discard(P0));
    }
    // 10 starting cards + 19 Gardens = 29 cards: 3 Estates + 19 * 2.
    assert_eq!(g.score(P0), 3 + 19 * 2);
}

#[test]
fn feast_trashes_itself_and_gains() {
    let mut g = setup(&[Card::Feast, Card::Laboratory]);
    hand(&mut g, P0, &[Card::Feast]);
    g.start();
    play(&mut g, Card::Feast);
    choose_pile(&mut g, Card::Laboratory);
    assert_eq!(kinds(&g, g.trash()).last(), Some(&Card::Feast));
    assert_eq!(kinds(&g, &g.player(P0).discard), [Card::Laboratory]);
}

#[test]
fn adventurer_digs_for_two_treasures() {
    let mut g = setup(&[Card::Adventurer]);
    hand(&mut g, P0, &[Card::Adventurer]);
    deck(
        &mut g,
        P0,
        &[
            Card::Estate,
            Card::Silver,
            Card::Estate,
            Card::Gold,
            Card::Copper,
        ],
    );
    g.start();
    play(&mut g, Card::Adventurer);
    assert_eq!(hand_kinds(&g, P0), [Card::Silver, Card::Gold]);
    assert_eq!(
        kinds(&g, &g.player(P0).discard),
        [Card::Estate, Card::Estate]
    );
    assert_eq!(deck_kinds(&g, P0), [Card::Copper]);
}

/// Remodel reads the trashed card's cost when it gains, after what the trash set off: a
/// Market Square discarded for a Gold makes the trashed Destrier cost $5, so Remodel gains
/// up to $7, not a Province.
#[test]
fn remodel_reads_the_trashed_cards_cost_when_it_gains() {
    let mut g = setup(&[Card::Remodel, Card::Destrier, Card::MarketSquare]);
    hand(
        &mut g,
        P0,
        &[Card::Remodel, Card::Destrier, Card::MarketSquare],
    );
    g.start();
    play(&mut g, Card::Remodel);
    choose_kinds(&mut g, &[Card::Destrier]);
    super::intrigue::trigger(&mut g, Card::MarketSquare);
    assert_eq!(g.cost(Card::Destrier), Cost::coins(5));
    let piles = super::prosperity::pile_choices(&g);
    assert!(piles.contains(&Card::Gold), "{piles:?}");
    assert!(!piles.contains(&Card::Province), "{piles:?}");
}

#[test]
fn harbinger_search_does_not_reveal_the_discard_taken() {
    let world = |pick: usize| {
        let mut g = setup(&[Card::Harbinger]);
        hand(&mut g, P0, &[Card::Harbinger]);
        deck(&mut g, P0, &[Card::Copper; 5]);
        let pile = discard(&mut g, P0, &[Card::Gold, Card::Curse, Card::Curse]);
        g.start();
        play(&mut g, Card::Harbinger);
        choose(&mut g, &[pile[pick]]);
        g
    };
    let (curse, gold) = (world(2), world(0));
    assert_eq!(public_table(&curse, P1), public_table(&gold, P1));
    assert_eq!(
        curse.log().last(),
        Some(&Event::TopDecked {
            player: P0,
            card: None
        })
    );
    assert_eq!(curse.log(), gold.log());
}

/// A card revealed where it lay in the discard pile is no exception.
#[test]
fn harbinger_search_does_not_name_a_card_revealed_in_the_discard_pile() {
    let world = |take: Card| {
        let mut g = setup(&[Card::Cellar, Card::Tunnel, Card::Harbinger]);
        hand(
            &mut g,
            P0,
            &[Card::Cellar, Card::Tunnel, Card::Copper, Card::Harbinger],
        );
        deck(&mut g, P0, &[Card::Estate; 6]);
        g.start();
        super::hinterlands::tunnel_under_a_gold(&mut g);
        play(&mut g, Card::Harbinger);
        choose_kinds(&mut g, &[take]);
        g
    };
    let (tunnel, copper) = (world(Card::Tunnel), world(Card::Copper));
    assert_eq!(public_table(&tunnel, P1), public_table(&copper, P1));
    assert_eq!(
        tunnel.log().last(),
        Some(&Event::TopDecked {
            player: P0,
            card: None
        })
    );
    assert_eq!(tunnel.log(), copper.log());
}
