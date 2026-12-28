use super::*;
use crate::game::{Phase, Pos};

fn buy_landscape(g: &mut Game, card: Card) {
    respond(g, Response::Move(Move::BuyLandscape(card)));
}

fn give_project(g: &mut Game, p: PlayerId, project: Card) {
    g.players[p.index()].projects.push(project);
}

fn in_play_kinds(g: &Game, p: PlayerId) -> Vec<Card> {
    kinds(g, g.in_play(p))
}

fn discard_kinds(g: &Game, p: PlayerId) -> Vec<Card> {
    kinds(g, &g.player(p).discard)
}

fn trash_kinds(g: &Game) -> Vec<Card> {
    kinds(g, g.trash())
}

fn clear_trash(g: &mut Game) {
    for c in std::mem::take(&mut g.trash) {
        g.zones[c.index()] = Zone::SetAside(P1);
        g.players[1].set_aside.push(c);
    }
}

fn to_buy(g: &mut Game) {
    if let Some(DecisionKind::Turn {
        phase: Phase::Action,
        ..
    }) = g.pending().map(|d| &d.kind)
    {
        end_phase(g);
    }
}

/// Accepts the pending trigger of `card`.
fn trigger(g: &mut Game, card: Card) {
    let d = g.pending().expect("a decision is pending");
    assert_eq!(d.purpose, Purpose::Trigger, "{d:?}");
    let DecisionKind::Choose {
        options, labels, ..
    } = &d.kind
    else {
        panic!("expected a Choose decision")
    };
    let i = labels
        .iter()
        .position(|l| l.starts_with(card.name()))
        .unwrap_or_else(|| panic!("no {card} trigger among {labels:?}"));
    respond(g, Response::option(options[i]));
}

fn moves(g: &Game) -> Vec<Move> {
    match &g.pending().expect("a decision is pending").kind {
        DecisionKind::Turn { moves, .. } => moves.clone(),
        other => panic!("expected Turn decision, got {other:?}"),
    }
}

fn choose_mode(g: &mut Game, mode: u8) {
    respond(g, Response::option(Opt::Mode(mode)));
}

fn turn_starts(g: &Game) -> usize {
    g.log()
        .iter()
        .filter(|e| matches!(e, Event::TurnStart { .. }))
        .count()
}

fn next_turn(g: &mut Game) {
    let n = turn_starts(g);
    while turn_starts(g) == n {
        end_phase(g);
    }
}

#[test]
fn settlement_gives_another_action_once_anyone_has_gained_a_province() {
    let mut g = setup(&[Card::Settlement]);
    hand(
        &mut g,
        P0,
        &[
            Card::Settlement,
            Card::Gold,
            Card::Gold,
            Card::Gold,
            Card::Copper,
        ],
    );
    hand(
        &mut g,
        P1,
        &[
            Card::Settlement,
            Card::Copper,
            Card::Copper,
            Card::Copper,
            Card::Copper,
        ],
    );
    g.start();
    play(&mut g, Card::Settlement);
    assert_eq!(g.turn.actions, 1);
    to_buy(&mut g);
    for _ in 0..3 {
        play(&mut g, Card::Gold);
    }
    // The last Buy used, the turn ends by itself.
    buy(&mut g, Card::Province);
    assert_eq!(g.turn.player, P1);
    play(&mut g, Card::Settlement);
    assert_eq!(g.turn.actions, 2);
}

#[test]
fn survey_trashes_itself_and_comes_back_when_a_victory_card_is_gained() {
    let mut g = setup(&[Card::Survey]);
    hand(
        &mut g,
        P0,
        &[
            Card::Survey,
            Card::Copper,
            Card::Copper,
            Card::Estate,
            Card::Estate,
        ],
    );
    deck(&mut g, P0, &[Card::Copper, Card::Copper, Card::Copper]);
    g.start();
    clear_trash(&mut g);
    play(&mut g, Card::Survey);
    assert_eq!(g.hand(P0).len(), 7);
    assert_eq!(g.turn.actions, 1);
    assert_eq!(trash_kinds(&g), [Card::Survey]);
    to_buy(&mut g);
    play(&mut g, Card::Copper);
    play(&mut g, Card::Copper);
    buy(&mut g, Card::Estate);
    trigger(&mut g, Card::Survey);
    assert!(trash_kinds(&g).is_empty());
    assert_eq!(g.count_owned(P0, Card::Survey), 1);
}

#[test]
fn survey_replayed_is_trashed_once() {
    let mut g = setup(&[Card::Survey, Card::ThroneRoom]);
    hand(&mut g, P0, &[Card::ThroneRoom, Card::Survey]);
    deck(&mut g, P0, &[Card::Copper; 6]);
    g.start();
    clear_trash(&mut g);
    play(&mut g, Card::ThroneRoom);
    choose_kinds(&mut g, &[Card::Survey]);
    assert_eq!(g.hand(P0).len(), 6);
    assert_eq!(g.turn.actions, 2);
    assert_eq!(trash_kinds(&g), [Card::Survey]);
}

#[test]
fn lab_rats_trashed_other_than_in_cleanup_is_played() {
    let mut g = setup(&[Card::LabRats]);
    hand(&mut g, P0, &[Card::LabRats, Card::LabRats]);
    deck(
        &mut g,
        P0,
        &[Card::Copper, Card::Estate, Card::Copper, Card::Silver],
    );
    g.start();
    clear_trash(&mut g);
    play(&mut g, Card::LabRats);
    choose_kinds(&mut g, &[Card::LabRats]);
    // The trashed Lab Rats is played from the trash: +2 Cards, then a trash of its own.
    assert_eq!(in_play_kinds(&g, P0), [Card::LabRats, Card::LabRats]);
    assert_eq!(g.hand(P0).len(), 4);
    choose_kinds(&mut g, &[Card::Estate]);
    assert_eq!(trash_kinds(&g), [Card::Estate]);
}

#[test]
fn lab_rats_trashed_in_cleanup_stays_in_the_trash() {
    let mut g = setup(&[Card::LabRats]);
    let rats = hand(&mut g, P0, &[Card::LabRats])[0];
    g.start();
    clear_trash(&mut g);
    g.turn.phase = Phase::Cleanup;
    g.stack.push(crate::frame::Frame::trash(P0, vec![rats]));
    g.pending = None;
    g.run(crate::frame::Input::Start);
    assert_eq!(trash_kinds(&g), [Card::LabRats]);
}

#[test]
fn scribe_draws_another_card_once_a_card_has_been_gained_this_turn() {
    let mut g = setup(&[Card::Scribe, Card::Village, Card::Workshop]);
    hand(
        &mut g,
        P0,
        &[Card::Village, Card::Scribe, Card::Workshop, Card::Scribe],
    );
    deck(&mut g, P0, &[Card::Copper; 6]);
    g.start();
    play(&mut g, Card::Village);
    play(&mut g, Card::Scribe);
    assert_eq!(g.hand(P0).len(), 4);
    assert_eq!(g.turn.buys, 2);
    play(&mut g, Card::Workshop);
    choose_pile(&mut g, Card::Silver);
    play(&mut g, Card::Scribe);
    assert_eq!(g.hand(P0).len(), 4);
}

#[test]
fn scribe_counts_its_players_gains_on_another_players_turn() {
    let mut g = setup(&[Card::Ambassador, Card::Gondola, Card::Scribe]);
    hand(&mut g, P0, &[Card::Ambassador, Card::Gondola]);
    hand(&mut g, P1, &[Card::Scribe]);
    deck(&mut g, P1, &[Card::Copper, Card::Silver]);
    g.start();
    play_on_another_players_turn(&mut g);
    assert_eq!(hand_kinds(&g, P1), [Card::Copper, Card::Silver]);
}

#[test]
fn witchs_apprentice_games_start_with_its_cards_and_six_card_hands() {
    let mut g = setup(&[Card::WitchsApprentice]);
    for p in [P0, P1] {
        assert_eq!(g.hand(p).len(), 6);
        assert_eq!(g.player(p).owned().count(), 12);
        assert_eq!(g.count_owned(p, Card::WitchsTower), 1);
        assert_eq!(g.count_owned(p, Card::HerbGarden), 1);
        assert_eq!(g.count_owned(p, Card::Copper), 7);
    }
    g.start();
    next_turn(&mut g);
    assert_eq!(g.hand(P0).len(), 6);
}

#[test]
fn outpost_still_draws_three_cards_with_six_card_hands() {
    let mut g = setup(&[Card::WitchsApprentice, Card::Outpost]);
    hand(&mut g, P0, &[Card::Outpost]);
    g.start();
    play(&mut g, Card::Outpost);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    assert_eq!(g.hand(P0).len(), 3);
}

#[test]
fn witchs_apprentice_curses_only_with_four_cards_in_play() {
    let mut g = setup(&[Card::WitchsApprentice, Card::Village]);
    hand(
        &mut g,
        P0,
        &[
            Card::Village,
            Card::Village,
            Card::WitchsApprentice,
            Card::WitchsApprentice,
        ],
    );
    deck(&mut g, P0, &[Card::Copper; 6]);
    g.start();
    play(&mut g, Card::Village);
    play(&mut g, Card::Village);
    play(&mut g, Card::WitchsApprentice);
    assert_eq!(g.count_owned(P1, Card::Curse), 0);
    assert_eq!(g.turn.buys, 2);
    play(&mut g, Card::WitchsApprentice);
    assert_eq!(g.count_owned(P1, Card::Curse), 1);
}

#[test]
fn witchs_tower_draws_and_discards_only_with_an_attack_in_play() {
    let mut g = setup(&[Card::WitchsApprentice]);
    hand(
        &mut g,
        P0,
        &[Card::WitchsTower, Card::WitchsApprentice, Card::WitchsTower],
    );
    deck(
        &mut g,
        P0,
        &[Card::Copper, Card::Estate, Card::Copper, Card::Copper],
    );
    g.start();
    play(&mut g, Card::WitchsTower);
    assert_eq!(g.hand(P0).len(), 2);
    assert_eq!(g.turn.actions, 1);
    play(&mut g, Card::WitchsApprentice);
    // A Witch's Apprentice can't play the second Tower: the Village-less turn has no
    // Actions left, so the Tower is played as an effect would.
    play_out_of_turn(&mut g, P0, Card::WitchsTower);
    assert_eq!(g.hand(P0).len(), 4);
    assert_eq!(purpose(&g), Purpose::Discard);
    choose_kinds(&mut g, &[Card::Estate]);
    assert_eq!(g.hand(P0).len(), 3);
    assert_eq!(discard_kinds(&g, P0), [Card::Estate]);
}

#[test]
fn herb_garden_is_worth_five_without_silver_or_gold() {
    let mut g = setup(&[Card::WitchsApprentice]);
    assert_eq!(g.score(P0), 3 + 5);
    discard(&mut g, P0, &[Card::Silver]);
    assert_eq!(g.score(P0), 3);
}

#[test]
fn cairn_draws_a_card_for_each_card_trashed() {
    let mut g = setup(&[Card::Chapel]);
    give_project(&mut g, P0, Card::Cairn);
    hand(
        &mut g,
        P0,
        &[Card::Chapel, Card::Estate, Card::Estate, Card::Copper],
    );
    deck(&mut g, P0, &[Card::Silver, Card::Silver, Card::Silver]);
    g.start();
    play(&mut g, Card::Chapel);
    choose_kinds(&mut g, &[Card::Estate, Card::Estate]);
    assert_eq!(
        hand_kinds(&g, P0),
        [Card::Copper, Card::Silver, Card::Silver]
    );
}

#[test]
fn geology_gains_a_gold_with_the_first_treasure_each_turn() {
    let mut g = setup(&[Card::Village]);
    give_project(&mut g, P0, Card::Geology);
    hand(&mut g, P0, &[Card::Gold, Card::Gold, Card::Silver]);
    deck(&mut g, P0, &[Card::Copper; 5]);
    g.start();
    g.turn.buys = 2;
    to_buy(&mut g);
    play(&mut g, Card::Gold);
    play(&mut g, Card::Gold);
    play(&mut g, Card::Silver);
    buy(&mut g, Card::Silver);
    assert_eq!(discard_kinds(&g, P0), [Card::Silver, Card::Gold]);
    buy(&mut g, Card::Silver);
    assert_eq!(g.count_owned(P0, Card::Gold), 3);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    to_buy(&mut g);
    for _ in 0..3 {
        play(&mut g, Card::Copper);
    }
    buy(&mut g, Card::Silver);
    assert_eq!(g.count_owned(P0, Card::Gold), 4);
}

#[test]
fn expertise_draws_first_for_an_action_from_an_empty_pile() {
    let mut g = setup(&[Card::Village, Card::Smithy]);
    give_project(&mut g, P0, Card::Expertise);
    hand(&mut g, P0, &[Card::Village, Card::Smithy]);
    deck(&mut g, P0, &[Card::Copper; 8]);
    let villages = g.supply_pile(Card::Village).unwrap();
    for c in g.pile(villages).cards.clone() {
        g.move_card(c, Zone::Trash, crate::game::Pos::Top);
    }
    g.start();
    play(&mut g, Card::Village);
    assert_eq!(g.hand(P0).len(), 3);
    play(&mut g, Card::Smithy);
    assert_eq!(g.hand(P0).len(), 5);
}

#[test]
fn learning_cards_put_out_their_studies_and_share_the_two_project_cubes() {
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Fair, Card::Coinage],
        ..GameConfig::new(2, vec![Card::Footman, Card::Archivist, Card::Potter], 1)
    });
    assert!(g.landscapes().contains(&Card::Hunting));
    assert!(g.landscapes().contains(&Card::ArtOfMemory));
    assert!(g.landscapes().contains(&Card::Pottery));

    // P0 already holds two Projects: booking Footman cannot place a third cube.
    give_project(&mut g, P0, Card::Fair);
    give_project(&mut g, P0, Card::Coinage);
    hand(
        &mut g,
        P0,
        &[
            Card::Village,
            Card::Village,
            Card::Village,
            Card::Village,
            Card::Footman,
        ],
    );
    deck(&mut g, P0, &[Card::Copper; 6]);
    g.start();
    for _ in 0..4 {
        play(&mut g, Card::Village);
    }
    play(&mut g, Card::Footman);
    choose_mode(&mut g, 0);
    assert!(!g.player(P0).projects.contains(&Card::Hunting));
    assert_eq!(g.player(P0).projects.len(), 2);

    // A Study uses one of the two cubes, leaving room for only one Project.
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Fair, Card::Coinage],
        ..GameConfig::new(2, vec![Card::Footman], 2)
    });
    give_project(&mut g, P0, Card::Hunting);
    give_project(&mut g, P0, Card::Fair);
    hand(&mut g, P0, &[Card::Gold, Card::Gold]);
    g.start();
    to_buy(&mut g);
    play(&mut g, Card::Gold);
    assert!(!moves(&g).contains(&Move::BuyLandscape(Card::Coinage)));
}

#[test]
fn footman_modes_elder_and_hunting() {
    let mut g = setup(&[Card::Footman, Card::Village, Card::Townsfolk, Card::Smithy]);
    hand(
        &mut g,
        P0,
        &[
            Card::Village,
            Card::Village,
            Card::Village,
            Card::Footman,
            Card::Elder,
            Card::Footman,
            Card::Footman,
            Card::Smithy,
            Card::Estate,
        ],
    );
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    clear_trash(&mut g);
    // 3 Villages + 1st Footman = 4 cards in play: no Hunting yet.
    for _ in 0..3 {
        play(&mut g, Card::Village);
    }
    play(&mut g, Card::Footman);
    choose_mode(&mut g, 0); // +1 Buy
    assert_eq!(g.turn.buys, 2);
    assert!(!g.player(P0).projects.contains(&Card::Hunting));

    // Elder plays 2nd Footman (6 cards in play): pick 2 modes (trash + gain Silver),
    // then learn Hunting.
    play(&mut g, Card::Elder);
    choose_kinds(&mut g, &[Card::Footman]);
    respond(&mut g, Response::Options(vec![Opt::Mode(1), Opt::Mode(2)]));
    choose_kinds(&mut g, &[Card::Estate]);
    assert_eq!(trash_kinds(&g), [Card::Estate]);
    assert_eq!(discard_kinds(&g, P0), [Card::Silver]);
    assert!(g.player(P0).projects.contains(&Card::Hunting));

    // Hunting: playing an Action costing up to $2 draws 1 card first; $4 does not.
    let before = g.hand(P0).len();
    play(&mut g, Card::Footman);
    // Before Footman even asks its mode, Hunting already drew 1 card (net 0 with Footman leaving hand).
    assert_eq!(g.hand(P0).len(), before);
    choose_mode(&mut g, 0);
    let before = g.hand(P0).len();
    play(&mut g, Card::Smithy);
    assert_eq!(g.hand(P0).len(), before - 1 + 3);
}

#[test]
fn archivist_learns_art_of_memory_on_gold_and_draws_with_empty_hand() {
    let mut g = setup(&[Card::Archivist, Card::Village]);
    hand(
        &mut g,
        P0,
        &[
            Card::Village,
            Card::Archivist,
            Card::Archivist,
            Card::Copper,
        ],
    );
    deck(
        &mut g,
        P0,
        &[
            Card::Gold,
            Card::Estate,
            Card::Silver,
            Card::Copper,
            Card::Copper,
        ],
    );
    g.start();
    play(&mut g, Card::Village);
    // Discard Copper: +2 Cards, no Art of Memory.
    play(&mut g, Card::Archivist);
    choose_kinds(&mut g, &[Card::Copper]);
    assert!(!g.player(P0).projects.contains(&Card::ArtOfMemory));
    // Discard Gold: +2 Cards, then learn Art of Memory (the Gold stays in discard).
    play(&mut g, Card::Archivist);
    choose_kinds(&mut g, &[Card::Gold]);
    assert!(g.player(P0).projects.contains(&Card::ArtOfMemory));
    assert!(g.player(P0).set_aside.is_empty());
    assert!(discard_kinds(&g, P0).contains(&Card::Gold));

    // Empty hand: Archivist still draws +2 Cards.
    let mut g = setup(&[Card::Archivist]);
    hand(&mut g, P0, &[Card::Archivist]);
    deck(&mut g, P0, &[Card::Silver, Card::Gold]);
    g.start();
    play(&mut g, Card::Archivist);
    assert_eq!(g.hand(P0).len(), 2);
    assert!(!g.player(P0).projects.contains(&Card::ArtOfMemory));
}

#[test]
fn art_of_memory_sets_aside_action_phase_discards_only_and_returns_next_turn() {
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::CropRotation],
        ..GameConfig::new(2, vec![Card::Archivist, Card::Cellar, Card::Militia], 3)
    });
    give_project(&mut g, P0, Card::ArtOfMemory);
    give_project(&mut g, P0, Card::CropRotation);
    hand(
        &mut g,
        P0,
        &[
            Card::Cellar,
            Card::Gold,
            Card::Silver,
            Card::Estate,
            Card::Copper,
        ],
    );
    deck(&mut g, P0, &[Card::Copper; 12]);
    hand(
        &mut g,
        P1,
        &[
            Card::Militia,
            Card::Copper,
            Card::Copper,
            Card::Copper,
            Card::Copper,
        ],
    );
    g.start();
    // Skip Crop Rotation at start of turn 1.
    assert_eq!(purpose(&g), Purpose::Trigger);
    respond(&mut g, Response::option(Opt::No));
    // Discard Gold and Silver in Action phase -> both set aside for next turn.
    play(&mut g, Card::Cellar);
    choose_kinds(&mut g, &[Card::Gold, Card::Silver]);
    assert_eq!(
        kinds(&g, &g.player(P0).set_aside),
        [Card::Gold, Card::Silver]
    );
    assert!(discard_kinds(&g, P0).is_empty());

    // End P0's turn (Clean-up discards do NOT trigger Art of Memory).
    next_turn(&mut g);
    assert_eq!(g.turn.player, P1);
    assert_eq!(
        kinds(&g, &g.player(P0).set_aside),
        [Card::Gold, Card::Silver]
    );
    // P1 plays Militia: P0's 5 Coppers are identical, so discarding 2 is forced;
    // discards on P1's turn do NOT trigger Art of Memory (5 from Clean-up + 2 from Militia).
    play(&mut g, Card::Militia);
    assert_eq!(
        kinds(&g, &g.player(P0).set_aside),
        [Card::Gold, Card::Silver]
    );
    assert_eq!(g.player(P0).discard.len(), 7);

    // P0's next turn starts: Art of Memory returns Gold & Silver to P0's 3-card hand (5 total).
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    assert!(g.player(P0).set_aside.is_empty());
    assert!(hand_kinds(&g, P0).contains(&Card::Gold));
    assert!(hand_kinds(&g, P0).contains(&Card::Silver));
    assert_eq!(g.hand(P0).len(), 5);
}

#[test]
fn art_of_memory_returns_can_be_ordered_around_guide() {
    let mut g = setup(&[Card::Archivist, Card::Guide, Card::Cellar]);
    give_project(&mut g, P0, Card::ArtOfMemory);
    hand(
        &mut g,
        P0,
        &[Card::Guide, Card::Cellar, Card::Estate, Card::Gold],
    );
    deck(&mut g, P0, &[Card::Copper; 16]);
    g.start();
    play(&mut g, Card::Guide);
    play(&mut g, Card::Cellar);
    choose_kinds(&mut g, &[Card::Estate, Card::Gold]);
    next_turn(&mut g);
    next_turn(&mut g);

    // Return the Estate, discard it to Guide, then return the Gold.
    trigger(&mut g, Card::ArtOfMemory);
    assert!(hand_kinds(&g, P0).contains(&Card::Estate));
    assert_eq!(kinds(&g, &g.player(P0).set_aside), [Card::Gold]);
    trigger(&mut g, Card::Guide);
    assert!(hand_kinds(&g, P0).contains(&Card::Gold));
    assert_eq!(g.hand(P0).len(), 6);
    assert!(kinds(&g, &g.player(P0).set_aside).contains(&Card::Estate));
}

#[test]
fn art_of_memory_takes_discards_from_the_deck_and_exile_but_not_gains() {
    let mut g = setup(&[
        Card::Archivist,
        Card::HuntingParty,
        Card::Workshop,
        Card::BountyHunter,
    ]);
    give_project(&mut g, P0, Card::ArtOfMemory);
    hand(&mut g, P0, &[Card::HuntingParty, Card::Workshop]);
    deck(&mut g, P0, &[Card::Copper, Card::Copper, Card::Gold]);
    replace(
        &mut g,
        Zone::Mat(P0, crate::game::Mat::Exile),
        &[Card::Silver],
    );
    g.start();
    play(&mut g, Card::HuntingParty);
    assert_eq!(kinds(&g, &g.player(P0).set_aside), [Card::Copper]);
    play(&mut g, Card::Workshop);
    choose_pile(&mut g, Card::Silver);
    respond(&mut g, Response::option(Opt::Trigger(0)));
    assert_eq!(
        kinds(&g, &g.player(P0).set_aside),
        [Card::Copper, Card::Silver]
    );
    assert_eq!(discard_kinds(&g, P0), [Card::Silver]);
}

#[test]
fn art_of_memory_discard_at_start_of_turn_waits_for_following_turn() {
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::CropRotation],
        ..GameConfig::new(2, vec![Card::Archivist], 4)
    });
    give_project(&mut g, P0, Card::ArtOfMemory);
    give_project(&mut g, P0, Card::CropRotation);
    hand(
        &mut g,
        P0,
        &[
            Card::Estate,
            Card::Copper,
            Card::Copper,
            Card::Copper,
            Card::Copper,
        ],
    );
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    // Accept Crop Rotation; the sole Victory card (Estate) is discarded automatically
    // during StartTurn (which is in the Action phase).
    trigger(&mut g, Card::CropRotation);
    // Estate was set aside by Art of Memory and must NOT return during this same StartTurn.
    assert_eq!(kinds(&g, &g.player(P0).set_aside), [Card::Estate]);
    assert!(!hand_kinds(&g, P0).contains(&Card::Estate));
    // Wait until P0's next turn: now Estate returns to hand.
    next_turn(&mut g);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    while purpose(&g) == Purpose::Trigger {
        let opt = {
            let d = g.pending().unwrap();
            let DecisionKind::Choose {
                options, labels, ..
            } = &d.kind
            else {
                panic!("expected trigger choice");
            };
            labels
                .iter()
                .position(|l| l.starts_with("Art of Memory"))
                .map(|i| options[i])
        };
        match opt {
            Some(o) => respond(&mut g, Response::option(o)),
            None => respond(&mut g, Response::option(Opt::No)),
        }
    }
    assert!(g.player(P0).set_aside.is_empty());
    assert!(hand_kinds(&g, P0).contains(&Card::Estate));
}

#[test]
fn potter_books_pottery_on_third_gain_and_pottery_discounts_only_action_phase() {
    let mut g = setup(&[Card::Potter, Card::Village]);
    hand(
        &mut g,
        P0,
        &[
            Card::Village,
            Card::Potter,
            Card::Potter,
            Card::Gold,
            Card::Copper,
        ],
    );
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    play(&mut g, Card::Village);
    // 1st gain via Potter: sets lasting, not learned yet.
    play(&mut g, Card::Potter);
    choose_pile(&mut g, Card::Silver);
    assert!(!g.player(P0).projects.contains(&Card::Pottery));
    // 2nd gain via Potter: still only 2 gains.
    play(&mut g, Card::Potter);
    choose_pile(&mut g, Card::Silver);
    assert!(!g.player(P0).projects.contains(&Card::Pottery));
    // 3rd gain in Buy phase triggers Potter's lasting and learns Pottery.
    to_buy(&mut g);
    play(&mut g, Card::Gold);
    buy(&mut g, Card::Silver);
    assert!(g.player(P0).projects.contains(&Card::Pottery));

    // Verify Pottery discounts cards by $2 in P0's Action phase, NOT Buy phase or P1's turn.
    let mut g = setup(&[Card::Potter, Card::Village]);
    give_project(&mut g, P0, Card::Pottery);
    hand(
        &mut g,
        P0,
        &[
            Card::Potter,
            Card::Copper,
            Card::Copper,
            Card::Copper,
            Card::Copper,
        ],
    );
    hand(
        &mut g,
        P1,
        &[
            Card::Potter,
            Card::Copper,
            Card::Copper,
            Card::Copper,
            Card::Copper,
        ],
    );
    g.start();
    // Action phase: Gold ($6) costs $4, so Potter can gain Gold!
    assert_eq!(g.cost(Card::Gold), Cost::coins(4));
    play(&mut g, Card::Potter);
    choose_pile(&mut g, Card::Gold);
    assert_eq!(discard_kinds(&g, P0), [Card::Gold]);
    // Buy phase: Gold is back to $6.
    to_buy(&mut g);
    assert_eq!(g.cost(Card::Gold), Cost::coins(6));
    // P1's Action phase: Gold is $6 for P1.
    next_turn(&mut g);
    assert_eq!(g.turn.player, P1);
    assert_eq!(g.cost(Card::Gold), Cost::coins(6));
}

#[test]
fn potter_counts_nested_gains_on_another_players_turn() {
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Geology],
        ..GameConfig::new(2, vec![Card::Ambassador, Card::Gondola, Card::Potter], 7)
    });
    give_project(&mut g, P1, Card::Geology);
    hand(&mut g, P0, &[Card::Ambassador, Card::Gondola]);
    hand(&mut g, P1, &[Card::Potter]);
    g.start();
    play(&mut g, Card::Ambassador);
    choose(&mut g, &[]);
    // Gain Gondola, play Potter for a Silver, then take Geology's Gold.
    trigger(&mut g, Card::Gondola);
    choose_pile(&mut g, Card::Silver);
    assert_eq!(
        discard_kinds(&g, P1),
        [Card::Gondola, Card::Silver, Card::Gold]
    );
    assert_eq!(g.player(P1).projects, [Card::Geology, Card::Pottery]);
    assert_eq!(g.cost(Card::Gold), Cost::coins(6));
}

#[test]
fn potter_books_immediately_when_three_cards_already_gained() {
    let mut g = setup(&[Card::Potter, Card::Workshop, Card::Village]);
    hand(
        &mut g,
        P0,
        &[
            Card::Village,
            Card::Village,
            Card::Workshop,
            Card::Workshop,
            Card::Potter,
        ],
    );
    deck(&mut g, P0, &[Card::Copper; 6]);
    g.start();
    play(&mut g, Card::Village);
    play(&mut g, Card::Village);
    play(&mut g, Card::Workshop);
    choose_pile(&mut g, Card::Silver);
    play(&mut g, Card::Workshop);
    choose_pile(&mut g, Card::Silver);
    assert!(!g.player(P0).projects.contains(&Card::Pottery));
    // Potter's own gain is the 3rd gain this turn -> learns Pottery immediately.
    play(&mut g, Card::Potter);
    choose_pile(&mut g, Card::Silver);
    assert!(g.player(P0).projects.contains(&Card::Pottery));
}

#[test]
fn coinage_gives_a_buy_per_silver_played() {
    let mut g = setup(&[Card::Village]);
    give_project(&mut g, P0, Card::Coinage);
    hand(
        &mut g,
        P0,
        &[Card::Silver, Card::Silver, Card::Copper, Card::Gold],
    );
    g.start();
    to_buy(&mut g);
    play(&mut g, Card::Copper);
    play(&mut g, Card::Gold);
    assert_eq!(g.turn.buys, 1);
    play(&mut g, Card::Silver);
    assert_eq!(g.turn.buys, 2);
    play(&mut g, Card::Silver);
    assert_eq!(g.turn.buys, 3);
}

#[test]
fn quadrangle_stores_cards_across_turns_and_plays_them_in_chosen_order() {
    let mut g = setup(&[Card::Village, Card::Smithy]);
    give_project(&mut g, P0, Card::Quadrangle);
    hand(
        &mut g,
        P0,
        &[
            Card::Smithy,
            Card::Silver,
            Card::Estate,
            Card::Estate,
            Card::Estate,
        ],
    );
    deck(&mut g, P0, &[Card::Copper; 20]);
    g.start();
    // Turn 1: set aside Smithy.
    choose_mode(&mut g, 0);
    choose_kinds(&mut g, &[Card::Smithy]);
    assert_eq!(kinds(&g, &g.player(P0).set_aside), [Card::Smithy]);
    // Put Silver + 4 Estates on top of P0's deck for turn 2.
    next_turn(&mut g);
    hand(
        &mut g,
        P0,
        &[
            Card::Silver,
            Card::Estate,
            Card::Estate,
            Card::Estate,
            Card::Estate,
        ],
    );
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    // Turn 2: set aside Silver too (now Smithy and Silver are set aside).
    choose_mode(&mut g, 0);
    // Only 1 Action/Treasure in hand (Silver), so it is forced and set aside automatically.
    assert_eq!(
        kinds(&g, &g.player(P0).set_aside),
        [Card::Smithy, Card::Silver]
    );

    // Turn 3: P0 has 5 Estates in hand, chooses "Set aside" to keep the set-aside cards.
    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Estate; 5]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    choose_mode(&mut g, 0);
    assert_eq!(
        kinds(&g, &g.player(P0).set_aside),
        [Card::Smithy, Card::Silver]
    );

    // Turn 4: play the set-aside cards in chosen order (Silver first, then Smithy).
    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Estate; 5]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    choose_mode(&mut g, 1);
    choose_kinds(&mut g, &[Card::Silver]);
    // Smithy is the only card left, so it plays automatically.
    assert!(g.player(P0).set_aside.is_empty());
    assert_eq!(in_play_kinds(&g, P0), [Card::Silver, Card::Smithy]);
    assert_eq!(g.turn.coins, 2);
    assert_eq!(g.hand(P0).len(), 8);

    // Turn 5: with nothing set aside, choosing "Play (none)" skips setting aside.
    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Copper; 5]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    choose_mode(&mut g, 1);
    assert!(g.player(P0).set_aside.is_empty());
    assert_eq!(g.hand(P0).len(), 5);
}

#[test]
fn art_of_memory_respects_stop_moving_with_faithful_hound() {
    let mut g = setup(&[Card::Archivist, Card::Cellar, Card::FaithfulHound]);
    give_project(&mut g, P0, Card::ArtOfMemory);
    hand(
        &mut g,
        P0,
        &[Card::Cellar, Card::FaithfulHound, Card::Copper],
    );
    deck(&mut g, P0, &[Card::Copper; 5]);
    g.start();
    play(&mut g, Card::Cellar);
    choose_kinds(&mut g, &[Card::FaithfulHound]);
    // Both Art of Memory (mandatory) and Faithful Hound (optional) trigger.
    // Choose Faithful Hound first -> Art of Memory loses track of it!
    trigger(&mut g, Card::FaithfulHound);
    assert_eq!(kinds(&g, &g.player(P0).set_aside), [Card::FaithfulHound]);
    assert!(g.lasting().iter().all(|l| l.card != Card::ArtOfMemory));
    // At end of turn, Faithful Hound returns it to hand (not next turn).
    next_turn(&mut g);
    assert!(g.player(P0).set_aside.is_empty());
}

#[test]
fn archivist_with_way_of_the_chameleon_gains_coins_and_still_books() {
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::WayOfTheChameleon],
        ..GameConfig::new(2, vec![Card::Archivist], 7)
    });
    hand(&mut g, P0, &[Card::Archivist, Card::Gold]);
    deck(&mut g, P0, &[Card::Copper; 5]);
    g.start();
    play(&mut g, Card::Archivist);
    // Choose Way of the Chameleon.
    respond(&mut g, Response::option(Opt::Card(Card::WayOfTheChameleon)));
    // Gold is the only card in hand -> discarded automatically; +2 Cards becomes +$2,
    // and discarding Gold still learns Art of Memory.
    assert_eq!(g.turn.coins, 2);
    assert_eq!(g.hand(P0).len(), 0);
    assert!(g.player(P0).projects.contains(&Card::ArtOfMemory));
}

#[test]
fn cart_pile_setup_and_play() {
    assert!(setup(&[Card::Smithy]).pile_of(Card::Cart).is_none());

    for kingdom in [
        vec![Card::Bourg],
        vec![Card::CarriageHouse],
        vec![Card::Trinkets],
    ] {
        let g = setup(&kingdom);
        let cart = g.pile_of(Card::Cart).expect("a Cart pile");
        assert!(!g.pile(cart).in_supply);
        assert_eq!(g.pile(cart).cards.len(), 40);
    }

    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Transportation],
        ..GameConfig::new(2, vec![Card::Smithy], 10)
    });
    let cart = g.pile_of(Card::Cart).expect("Transportation adds Carts");
    assert!(!g.pile(cart).in_supply);
    assert_eq!(g.pile(cart).cards.len(), 40);

    hand(&mut g, P0, &[Card::Cart, Card::Gold, Card::Gold]);
    deck(&mut g, P0, &[Card::Copper]);
    g.start();
    play(&mut g, Card::Cart);
    assert_eq!(g.turn.actions, 1);
    assert_eq!(g.turn.coins, 1);
    assert_eq!(hand_kinds(&g, P0), [Card::Gold, Card::Gold, Card::Copper]);
    // Cart is not in the Supply, so it cannot be bought even with enough $.
    to_buy(&mut g);
    play(&mut g, Card::Gold);
    assert!(!moves(&g).contains(&Move::Buy(cart)));
}

#[test]
fn bourg_modes_and_elder() {
    let mut g = setup(&[Card::Bourg, Card::Townsfolk]);
    hand(
        &mut g,
        P0,
        &[Card::Bourg, Card::Bourg, Card::Elder, Card::Bourg],
    );
    deck(&mut g, P0, &[Card::Copper; 4]);
    g.start();

    // Mode 0: +1 Card, +2 Actions.
    play(&mut g, Card::Bourg);
    choose_mode(&mut g, 0);
    assert_eq!(g.turn.actions, 2);
    assert!(discard_kinds(&g, P0).is_empty());

    // Mode 1: +1 Card, gain a Cart.
    play(&mut g, Card::Bourg);
    choose_mode(&mut g, 1);
    assert_eq!(g.turn.actions, 1);
    assert_eq!(discard_kinds(&g, P0), [Card::Cart]);

    // Elder plays Bourg and chooses both modes (+2 Actions and gain a Cart).
    play(&mut g, Card::Elder);
    choose_kinds(&mut g, &[Card::Bourg]);
    respond(&mut g, Response::Options(vec![Opt::Mode(0), Opt::Mode(1)]));
    assert_eq!(g.turn.actions, 2);
    assert_eq!(discard_kinds(&g, P0), [Card::Cart, Card::Cart]);
}

#[test]
fn trinkets_gives_coin_and_gains_carts_on_gain_and_trash() {
    let mut g = setup(&[Card::Trinkets, Card::Chapel, Card::Watchtower]);
    hand(
        &mut g,
        P0,
        &[
            Card::Chapel,
            Card::Trinkets,
            Card::Trinkets,
            Card::Gold,
            Card::Watchtower,
        ],
    );
    clear_trash(&mut g);
    g.start();

    // Trashing Trinkets gains a Cart (decline Watchtower on the gained Cart).
    play(&mut g, Card::Chapel);
    choose_kinds(&mut g, &[Card::Trinkets]);
    respond(&mut g, Response::option(Opt::No));
    assert_eq!(trash_kinds(&g), [Card::Trinkets]);
    assert_eq!(discard_kinds(&g, P0), [Card::Cart]);

    // Playing Trinkets produces $1; buying Trinkets gains a Cart.
    to_buy(&mut g);
    play(&mut g, Card::Trinkets);
    assert_eq!(g.turn.coins, 1);
    play(&mut g, Card::Gold);
    assert_eq!(g.turn.coins, 4);
    buy(&mut g, Card::Trinkets);
    // Watchtower trashes the gained Trinkets -> both gain and trash triggers fire (2 Carts).
    trigger(&mut g, Card::Watchtower);
    choose_mode(&mut g, 0); // Trash it
    // Decline Watchtower on each of the 2 Carts gained.
    respond(&mut g, Response::option(Opt::No));
    respond(&mut g, Response::option(Opt::No));
    assert_eq!(
        g.count_owned(P0, Card::Cart),
        3,
        "1 from Chapel trash + 1 from gain + 1 from Watchtower trash"
    );
    assert_eq!(trash_kinds(&g), [Card::Trinkets, Card::Trinkets]);
}

#[test]
fn carriage_house_trashes_cart_for_cards_or_otherwise_gains_cart() {
    let mut g = setup(&[Card::CarriageHouse, Card::Trinkets]);
    hand(
        &mut g,
        P0,
        &[
            Card::CarriageHouse,
            Card::CarriageHouse,
            Card::CarriageHouse,
            Card::Copper,
            Card::Cart,
            Card::Trinkets,
        ],
    );
    deck(&mut g, P0, &[Card::Silver; 5]);
    g.start();

    // Trash Copper -> not a Cart -> gain a Cart, +1 Action.
    play(&mut g, Card::CarriageHouse);
    choose_kinds(&mut g, &[Card::Copper]);
    assert_eq!(g.turn.actions, 1);
    assert_eq!(discard_kinds(&g, P0), [Card::Cart]);

    // Trash Trinkets -> Trinkets gains a Cart AND Carriage House gains a Cart.
    play(&mut g, Card::CarriageHouse);
    choose_kinds(&mut g, &[Card::Trinkets]);
    assert_eq!(discard_kinds(&g, P0), [Card::Cart, Card::Cart, Card::Cart]);

    // Trash Cart (only card left in hand, so forced) -> +4 Cards, no Cart gained.
    play(&mut g, Card::CarriageHouse);
    assert_eq!(hand_kinds(&g, P0), [Card::Silver; 4]);
    assert_eq!(discard_kinds(&g, P0), [Card::Cart, Card::Cart, Card::Cart]);

    // Empty hand -> didn't trash a Cart -> Otherwise, gain a Cart.
    let mut g = setup(&[Card::CarriageHouse]);
    hand(&mut g, P0, &[Card::CarriageHouse]);
    g.start();
    play(&mut g, Card::CarriageHouse);
    assert_eq!(discard_kinds(&g, P0), [Card::Cart]);

    // Way of the Chameleon turns trashing a Cart's +4 Cards into +$4.
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::WayOfTheChameleon],
        ..GameConfig::new(2, vec![Card::CarriageHouse], 11)
    });
    hand(&mut g, P0, &[Card::CarriageHouse, Card::Cart]);
    deck(&mut g, P0, &[Card::Copper; 5]);
    g.start();
    play(&mut g, Card::CarriageHouse);
    respond(&mut g, Response::option(Opt::Card(Card::WayOfTheChameleon)));
    assert_eq!(g.turn.coins, 4);
    assert!(g.hand(P0).is_empty());
}

#[test]
fn transportation_gains_cart_on_cards_costing_five_or_more() {
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Transportation],
        ..GameConfig::new(2, vec![Card::Potter, Card::Festival, Card::Smithy], 12)
    });
    give_project(&mut g, P0, Card::Transportation);
    hand(&mut g, P0, &[Card::Potter, Card::Gold, Card::Gold]);
    g.start();

    // Pottery discounts Festival ($5 -> $3) in Action phase, so gaining Festival with Potter
    // does not trigger Transportation.
    give_project(&mut g, P0, Card::Pottery);
    play(&mut g, Card::Potter);
    choose_pile(&mut g, Card::Festival);
    assert_eq!(g.count_owned(P0, Card::Cart), 0);

    // In Buy phase, Pottery does not apply: buying Festival ($5) triggers Transportation.
    to_buy(&mut g);
    play(&mut g, Card::Gold);
    play(&mut g, Card::Gold);
    buy(&mut g, Card::Festival);
    assert_eq!(g.count_owned(P0, Card::Cart), 1);

    // Buying a $4 card (Smithy) does not trigger Transportation.
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Transportation],
        ..GameConfig::new(2, vec![Card::Smithy], 13)
    });
    give_project(&mut g, P0, Card::Transportation);
    hand(&mut g, P0, &[Card::Gold, Card::Copper]);
    g.start();
    to_buy(&mut g);
    play(&mut g, Card::Gold);
    play(&mut g, Card::Copper);
    buy(&mut g, Card::Smithy);
    assert_eq!(g.count_owned(P0, Card::Cart), 0);
}

#[test]
fn chemistry_may_trash_a_treasure_at_start_of_turn_for_a_card() {
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Chemistry],
        ..GameConfig::new(2, vec![Card::Trinkets, Card::Smithy], 14)
    });
    give_project(&mut g, P0, Card::Chemistry);
    hand(
        &mut g,
        P0,
        &[
            Card::Copper,
            Card::Trinkets,
            Card::Estate,
            Card::Estate,
            Card::Estate,
        ],
    );
    deck(
        &mut g,
        P0,
        &[
            Card::Gold,
            Card::Silver,
            Card::Silver,
            Card::Silver,
            Card::Silver,
            Card::Silver,
        ],
    );
    clear_trash(&mut g);
    g.start();

    // Accept Chemistry and trash Trinkets -> Trinkets gains a Cart, Chemistry draws Gold.
    trigger(&mut g, Card::Chemistry);
    choose_kinds(&mut g, &[Card::Trinkets]);
    assert_eq!(trash_kinds(&g), [Card::Trinkets]);
    assert_eq!(discard_kinds(&g, P0), [Card::Cart]);
    assert_eq!(
        hand_kinds(&g, P0),
        [
            Card::Copper,
            Card::Estate,
            Card::Estate,
            Card::Estate,
            Card::Gold
        ]
    );

    // Next turn of P0: decline Chemistry and keep the Treasures.
    next_turn(&mut g);
    hand(
        &mut g,
        P0,
        &[
            Card::Copper,
            Card::Estate,
            Card::Estate,
            Card::Estate,
            Card::Estate,
        ],
    );
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    respond(&mut g, Response::option(Opt::No));
    assert_eq!(
        hand_kinds(&g, P0),
        [
            Card::Copper,
            Card::Estate,
            Card::Estate,
            Card::Estate,
            Card::Estate
        ]
    );

    // With no Treasures in hand, Chemistry does not ask at start of turn.
    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Estate; 5]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    assert!(matches!(
        g.pending().unwrap().kind,
        DecisionKind::Turn { .. }
    ));
}

#[test]
fn statue_garden_scores_cards_costing_exactly_four() {
    // 3 cards costing $4 -> 0 VP; 4 cards costing $4 (counting Statue Garden itself) -> 1 VP each.
    // Clear starting deck and give P0 2 Statue Gardens + 1 Smithy ($4) + 1 Golem ($4P) + 1 Bridge ($4).
    // Note Golem costs $4 + Potion, NOT exactly $4!
    let mut g = setup(&[Card::StatueGarden, Card::Smithy, Card::Golem, Card::Bridge]);
    for c in g.player(P0).owned().collect::<Vec<_>>() {
        g.move_card(c, Zone::Trash, Pos::Top);
    }
    hand(&mut g, P0, &[Card::Bridge]);
    deck(
        &mut g,
        P0,
        &[
            Card::StatueGarden,
            Card::StatueGarden,
            Card::Smithy,
            Card::Golem,
        ],
    );
    g.start();
    // 4 cards costing exactly $4 (2 Statue Gardens, 1 Smithy, 1 Bridge) -> 1 VP per Statue Garden = 2 VP.
    assert_eq!(g.score(P0), 2);

    // Adding a $5 card (Festival) and playing Bridge this turn (temporary discount) does NOT change score.
    g.create(Card::Festival, Zone::Discard(P0));
    g.create(Card::Festival, Zone::Discard(P0));
    g.create(Card::Festival, Zone::Discard(P0));
    g.create(Card::Festival, Zone::Discard(P0));
    play(&mut g, Card::Bridge);
    assert_eq!(g.cost(Card::Festival), Cost::coins(4));
    assert_eq!(g.score(P0), 2);

    // Adding 4 more $4 cards brings the count to 8 -> 2 VP per Statue Garden = 4 VP.
    for _ in 0..4 {
        g.create(Card::Smithy, Zone::Discard(P0));
    }
    assert_eq!(g.score(P0), 4);

    // Permanent cost reduction (Cheap trait on a $5 pile) counts when scoring.
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Cheap],
        ..GameConfig::new(2, vec![Card::StatueGarden, Card::Festival], 21)
    });
    for pile in &mut g.piles {
        pile.traits.clear();
    }
    let fest_pile = g.pile_of(Card::Festival).unwrap();
    g.piles[fest_pile.index()].traits.push(Card::Cheap);
    g.start();
    for c in g.player(P0).owned().collect::<Vec<_>>() {
        g.move_card(c, Zone::Trash, Pos::Top);
    }
    deck(
        &mut g,
        P0,
        &[
            Card::StatueGarden,
            Card::Festival,
            Card::Festival,
            Card::Festival,
        ],
    );
    // 1 Statue Garden ($4) + 3 Cheap Festivals ($4) = 4 cards costing $4 -> 1 VP.
    assert_eq!(g.score(P0), 1);
}

#[test]
fn frontier_scores_distinct_types_and_returns_to_hand_when_trashed() {
    let mut g = setup(&[Card::Frontier, Card::Chapel, Card::Moat, Card::Gallery]);
    hand(&mut g, P0, &[Card::Chapel, Card::Frontier, Card::Copper]);
    deck(&mut g, P0, &[Card::Estate; 5]);
    g.start();

    // Starting types owned by P0: Copper (Treasure), Estate (Victory), Chapel (Action), Frontier (Victory) -> 3 types -> 1 VP.
    // Clear everything else to control exact owned cards.
    for c in g.player(P0).owned().collect::<Vec<_>>() {
        if g.zone(c) != Zone::Hand(P0) {
            g.move_card(c, Zone::Trash, Pos::Top);
        }
    }
    deck(&mut g, P0, &[Card::Estate; 5]);
    // 3 types (Action, Treasure, Victory) -> 3 / 2 = 1 VP from Frontier + 5 Estates = 6 VP.
    assert_eq!(g.score(P0), 6);

    // Adding Moat (Action, Reaction) -> 4 types -> 2 VP from Frontier (+ 5 Estates = 7 VP).
    g.create(Card::Moat, Zone::Discard(P0));
    assert_eq!(g.score(P0), 7);

    // Adding Gallery (Action, Victory, Duration) -> 5 types -> still 2 VP (round down).
    g.create(Card::Gallery, Zone::Discard(P0));
    assert_eq!(g.score(P0), 7);

    // Adding Curse (Curse) -> 6 types -> 3 VP from Frontier (+ 5 Estates - 1 Curse = 7 VP).
    g.create(Card::Curse, Zone::Discard(P0));
    assert_eq!(g.score(P0), 7);

    // Trash Frontier with Chapel -> set aside face up (not left in trash!), still owned and scores!
    clear_trash(&mut g);
    play(&mut g, Card::Chapel);
    choose_kinds(&mut g, &[Card::Frontier]);
    assert!(trash_kinds(&g).is_empty());
    assert_eq!(
        kinds(&g, g.player(P0).set_aside.as_slice()),
        [Card::Frontier]
    );
    assert_eq!(g.score(P0), 7);

    // At the start of P0's next turn, Frontier returns to P0's hand (making 6 cards in hand).
    next_turn(&mut g);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    assert!(g.player(P0).set_aside.is_empty());
    assert!(hand_kinds(&g, P0).contains(&Card::Frontier));
    assert_eq!(g.hand(P0).len(), 6);
}

#[test]
fn frontier_trashed_from_supply_by_salt_the_earth_goes_to_trashers_hand() {
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::SaltTheEarth],
        ..GameConfig::new(2, vec![Card::Frontier], 22)
    });
    hand(&mut g, P0, &[Card::Gold, Card::Copper]);
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();

    to_buy(&mut g);
    play(&mut g, Card::Gold);
    play(&mut g, Card::Copper);
    buy_landscape(&mut g, Card::SaltTheEarth);
    choose_pile(&mut g, Card::Frontier);
    assert_eq!(
        kinds(&g, g.player(P0).set_aside.as_slice()),
        [Card::Frontier]
    );

    // Buying Salt the Earth spends P0's only Buy, advancing to P1's turn.
    assert_eq!(g.turn.player, P1);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    assert!(hand_kinds(&g, P0).contains(&Card::Frontier));
    assert_eq!(g.count_owned(P0, Card::Frontier), 1);
}

#[test]
fn gallery_sets_aside_cards_each_turn_and_scores_per_type() {
    let mut g = setup(&[Card::Gallery, Card::Moat, Card::ThroneRoom]);
    hand(&mut g, P0, &[Card::Gallery, Card::Copper, Card::Estate]);
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    // Play Gallery on Turn 1 -> stays in play for the rest of the game.
    play(&mut g, Card::Gallery);
    assert_eq!(kinds(&g, g.in_play(P0)), [Card::Gallery]);
    assert_eq!(g.score(P0), 1); // 1 Estate in hand, 0 on Gallery.

    // Turn 2 of P0: set aside Moat (Action, Reaction -> 2 types -> +2 VP).
    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Moat, Card::Copper, Card::Copper]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    assert_eq!(kinds(&g, g.in_play(P0)), [Card::Gallery]);
    choose_kinds(&mut g, &[Card::Moat]);
    assert_eq!(kinds(&g, g.player(P0).set_aside.as_slice()), [Card::Moat]);
    let gallery_part = g
        .score_parts(P0)
        .into_iter()
        .find(|s| s.card == Card::Gallery)
        .unwrap();
    assert_eq!((gallery_part.count, gallery_part.vp), (1, 2));

    // Turn 3 of P0: decline setting aside a card (choose 0). Gallery stays in play.
    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Estate, Card::Copper]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    choose_kinds(&mut g, &[]);
    assert_eq!(kinds(&g, g.player(P0).set_aside.as_slice()), [Card::Moat]);
    assert_eq!(kinds(&g, g.in_play(P0)), [Card::Gallery]);

    // Turn 4 of P0: set aside Gallery (Action, Victory, Duration -> adds Victory + Duration -> 4 types total!).
    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Gallery, Card::Copper]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    choose_kinds(&mut g, &[Card::Gallery]);
    let gallery_part = g
        .score_parts(P0)
        .into_iter()
        .find(|s| s.card == Card::Gallery)
        .unwrap();
    // 2 Galleries owned (1 in play with 4 types, 1 set aside on it with 0 on itself) -> 4 VP total.
    assert_eq!((gallery_part.count, gallery_part.vp), (2, 4));
}

#[test]
fn gallery_throne_room_piazza_and_multiple_galleries() {
    // Throne Room + Gallery sets aside up to 2 cards on the SAME Gallery without double-counting types.
    let mut g = setup(&[Card::Gallery, Card::ThroneRoom]);
    hand(&mut g, P0, &[Card::ThroneRoom, Card::Gallery]);
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    play(&mut g, Card::ThroneRoom);
    choose_kinds(&mut g, &[Card::Gallery]);
    assert_eq!(kinds(&g, g.in_play(P0)), [Card::ThroneRoom, Card::Gallery]);

    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Copper, Card::Copper, Card::Estate]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    // Two start-of-turn triggers for the one Gallery: set aside two Coppers (still only 1 type: Treasure!).
    choose_kinds(&mut g, &[Card::Copper]);
    choose_kinds(&mut g, &[Card::Copper]);
    let gallery_part = g
        .score_parts(P0)
        .into_iter()
        .find(|s| s.card == Card::Gallery)
        .unwrap();
    assert_eq!((gallery_part.count, gallery_part.vp), (1, 1));

    // Gallery played at the start of turn (Piazza) triggers on that same turn.
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Piazza],
        ..GameConfig::new(2, vec![Card::Gallery], 23)
    });
    give_project(&mut g, P0, Card::Piazza);
    hand(&mut g, P0, &[Card::Copper, Card::Estate]);
    deck(&mut g, P0, &[Card::Gallery, Card::Copper]);
    g.start();
    assert_eq!(kinds(&g, g.in_play(P0)), [Card::Gallery]);
    choose_kinds(&mut g, &[Card::Estate]);
    let gallery_part = g
        .score_parts(P0)
        .into_iter()
        .find(|s| s.card == Card::Gallery)
        .unwrap();
    assert_eq!((gallery_part.count, gallery_part.vp), (1, 1));

    // Two separate Galleries in play track their own set-aside cards independently.
    let mut g = setup(&[Card::Gallery, Card::Village]);
    hand(&mut g, P0, &[Card::Village, Card::Gallery, Card::Gallery]);
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    play(&mut g, Card::Village);
    play(&mut g, Card::Gallery);
    play(&mut g, Card::Gallery);
    assert_eq!(
        kinds(&g, g.in_play(P0)),
        [Card::Village, Card::Gallery, Card::Gallery]
    );
    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Copper, Card::Estate, Card::Village]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    // Gallery 1 gets Copper (1 type: Treasure); Gallery 2 gets Estate (1 type: Victory) -> 2 VP total.
    choose_kinds(&mut g, &[Card::Copper]);
    choose_kinds(&mut g, &[Card::Estate]);
    let gallery_part = g
        .score_parts(P0)
        .into_iter()
        .find(|s| s.card == Card::Gallery)
        .unwrap();
    assert_eq!((gallery_part.count, gallery_part.vp), (2, 2));

    // A Gallery that leaves play stops triggering and no longer scores its old set-aside cards.
    let mut g = setup(&[Card::Gallery]);
    hand(&mut g, P0, &[Card::Gallery, Card::Copper]);
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    play(&mut g, Card::Gallery);
    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Estate, Card::Copper]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    choose_kinds(&mut g, &[Card::Estate]);
    let gallery_id = g.in_play(P0)[0];
    assert_eq!(
        g.score_parts(P0)
            .into_iter()
            .find(|s| s.card == Card::Gallery)
            .unwrap()
            .vp,
        1
    );
    // Gallery leaves play (e.g., moved to discard): lasting ends with this turn, scores 0 VP,
    // and no longer triggers on future turns.
    g.move_card(gallery_id, Zone::Discard(P0), Pos::Top);
    assert_eq!(
        g.score_parts(P0)
            .into_iter()
            .find(|s| s.card == Card::Gallery)
            .unwrap()
            .vp,
        0
    );
    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Copper; 5]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    assert!(g.lasting().is_empty());
    assert!(matches!(
        g.pending().unwrap().kind,
        DecisionKind::Turn { .. }
    ));
}

#[test]
fn storage_removes_cube_at_start_of_buy_phase_and_can_be_rebought() {
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Storage, Card::Cairn],
        ..GameConfig::new(2, vec![Card::Smithy], 24)
    });
    give_project(&mut g, P0, Card::Cairn);
    hand(&mut g, P0, &[Card::Gold, Card::Gold]);
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();

    // Buy Storage ($3) -> now P0 has 2 cubes placed (Cairn + Storage), and turn advances to P1.
    to_buy(&mut g);
    play(&mut g, Card::Gold);
    buy_landscape(&mut g, Card::Storage);
    assert_eq!(g.player(P0).projects, [Card::Cairn, Card::Storage]);
    assert_eq!(g.turn.player, P1);

    // Next turn of P0: decline Storage at start of Buy phase -> cube stays, no bonus.
    hand(&mut g, P0, &[Card::Smithy, Card::Copper, Card::Copper]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    to_buy(&mut g);
    respond(&mut g, Response::option(Opt::No));
    assert_eq!(g.player(P0).projects, [Card::Cairn, Card::Storage]);
    assert_eq!((g.turn.buys, g.turn.coins), (1, 0));

    // Following turn of P0: accept Storage -> cube removed, +1 Buy and +$3, and Storage can be bought again!
    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Smithy, Card::Copper, Card::Copper]);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    to_buy(&mut g);
    trigger(&mut g, Card::Storage);
    assert_eq!(g.player(P0).projects, [Card::Cairn]);
    assert_eq!((g.turn.buys, g.turn.coins), (2, 3));
    assert!(g.log().contains(&Event::Returned {
        player: P0,
        card: Card::Storage,
    }));

    // Re-buy Storage in the same Buy phase with the $3 it gave!
    buy_landscape(&mut g, Card::Storage);
    assert_eq!(g.player(P0).projects, [Card::Cairn, Card::Storage]);
    assert_eq!((g.turn.buys, g.turn.coins), (1, 0));
}

#[test]
fn forestry_scores_one_vp_per_victory_card() {
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Forestry],
        ..GameConfig::new(2, vec![Card::Gallery, Card::StatueGarden], 25)
    });
    give_project(&mut g, P0, Card::Forestry);
    g.start();

    // P0 starts with 3 Estates (3 VP from Estates + 3 VP from Forestry = 6 VP); P1 has no Forestry (3 VP).
    assert_eq!(g.score(P0), 6);
    assert_eq!(g.score(P1), 3);

    // Multi-type Victory cards (Gallery) and other Victory cards (Province) also count for Forestry.
    g.create(Card::Gallery, Zone::Discard(P0));
    g.create(Card::Province, Zone::Discard(P0));
    // 3 Estates (3) + 1 Province (6) + 1 Gallery (0) + Forestry (5 Victory cards = 5) = 14 VP.
    assert_eq!(g.score(P0), 14);
    let forestry = g
        .score_parts(P0)
        .into_iter()
        .find(|s| s.card == Card::Forestry)
        .unwrap();
    assert_eq!((forestry.count, forestry.vp), (0, 5));
}

#[test]
fn frontier_start_of_turn_multiple_trashes_and_storage_second_buy_phase() {
    // Trashing Frontier at the start of your own turn (Cathedral) waits for the FOLLOWING turn.
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Cathedral],
        ..GameConfig::new(2, vec![Card::Frontier, Card::Chapel], 27)
    });
    give_project(&mut g, P0, Card::Cathedral);
    hand(&mut g, P0, &[Card::Frontier, Card::Copper, Card::Copper]);
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    choose_kinds(&mut g, &[Card::Frontier]);
    assert_eq!(
        kinds(&g, g.player(P0).set_aside.as_slice()),
        [Card::Frontier]
    );
    assert!(!hand_kinds(&g, P0).contains(&Card::Frontier));
    next_turn(&mut g);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    // Frontier returns at start of P0's next turn (ordered with Cathedral).
    if purpose(&g) == Purpose::Trigger {
        trigger(&mut g, Card::Frontier);
    }
    assert!(hand_kinds(&g, P0).contains(&Card::Frontier));

    // Trashing two Frontiers together returns both without asking to order them.
    let mut g = setup(&[Card::Frontier, Card::Chapel]);
    hand(
        &mut g,
        P0,
        &[Card::Chapel, Card::Frontier, Card::Frontier, Card::Copper],
    );
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    play(&mut g, Card::Chapel);
    choose_kinds(&mut g, &[Card::Frontier, Card::Frontier]);
    assert_eq!(
        kinds(&g, g.player(P0).set_aside.as_slice()),
        [Card::Frontier, Card::Frontier]
    );
    next_turn(&mut g);
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    assert!(matches!(
        g.pending().unwrap().kind,
        DecisionKind::Turn { .. }
    ));
    assert_eq!(
        hand_kinds(&g, P0)
            .into_iter()
            .filter(|&c| c == Card::Frontier)
            .count(),
        2
    );

    // Storage can be bought in Buy phase 1, then Villa returns to Action phase, and Buy phase 2
    // triggers Storage immediately in the same turn!
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Storage],
        ..GameConfig::new(2, vec![Card::Villa, Card::Market], 29)
    });
    hand(&mut g, P0, &[Card::Market, Card::Gold, Card::Gold]);
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    play(&mut g, Card::Market);
    to_buy(&mut g);
    play(&mut g, Card::Gold);
    play(&mut g, Card::Gold);
    // $7, 2 Buys: buy Storage ($3), then buy Villa ($4) -> returns to Action phase!
    buy_landscape(&mut g, Card::Storage);
    assert_eq!(g.player(P0).projects, [Card::Storage]);
    buy(&mut g, Card::Villa);
    assert_eq!(g.turn.phase, Phase::Action);
    // Enter second Buy phase (0 Buys left after buying Storage and Villa) -> Storage triggers
    // in the same turn, giving +1 Buy and +$3!
    to_buy(&mut g);
    trigger(&mut g, Card::Storage);
    assert!(g.player(P0).projects.is_empty());
    assert_eq!((g.turn.buys, g.turn.coins), (1, 3));
}

#[test]
fn retriever_may_play_an_action_or_treasure_from_the_discard_pile() {
    let mut g = setup(&[Card::Retriever, Card::Smithy]);
    hand(&mut g, P0, &[Card::Retriever, Card::Retriever]);
    deck(&mut g, P0, &[Card::Copper; 5]);
    discard(&mut g, P0, &[Card::Gold, Card::Estate, Card::Smithy]);
    g.start();
    g.turn.actions = 2;
    play(&mut g, Card::Retriever);
    let mut offered = kinds(&g, &candidates(&g));
    offered.sort();
    let mut playable = [Card::Gold, Card::Smithy];
    playable.sort();
    assert_eq!(offered, playable);
    choose_kinds(&mut g, &[Card::Gold]);
    assert_eq!(g.turn.coins, 3);
    assert_eq!(in_play_kinds(&g, P0), [Card::Retriever, Card::Gold]);

    // It may be declined.
    play(&mut g, Card::Retriever);
    choose(&mut g, &[]);
    assert_eq!(discard_kinds(&g, P0), [Card::Estate, Card::Smithy]);
}

#[test]
fn retriever_leaps_from_the_hand_to_play_the_card_just_gained() {
    let mut g = setup(&[Card::Retriever, Card::Bourg]);
    hand(&mut g, P0, &[Card::Bourg, Card::Retriever]);
    deck(&mut g, P0, &[Card::Copper; 5]);
    g.start();
    play(&mut g, Card::Bourg);
    choose_mode(&mut g, 1);
    trigger(&mut g, Card::Retriever);
    choose_kinds(&mut g, &[Card::Cart]);
    assert_eq!(
        in_play_kinds(&g, P0),
        [Card::Bourg, Card::Retriever, Card::Cart]
    );
    // Playing Retriever as a Reaction took no Action, and the Cart gave one.
    assert_eq!((g.turn.actions, g.turn.coins), (1, 1));
}

#[test]
fn retriever_reacts_to_its_owners_gains_on_other_players_turns_only() {
    let mut g = setup(&[Card::Retriever, Card::Witch, Card::Village]);
    hand(&mut g, P0, &[Card::Witch, Card::Retriever]);
    deck(&mut g, P0, &[Card::Copper; 5]);
    hand(&mut g, P1, &[Card::Retriever]);
    deck(&mut g, P1, &[Card::Copper; 5]);
    discard(&mut g, P1, &[Card::Village]);
    g.start();
    play(&mut g, Card::Witch);
    let d = g.pending().unwrap();
    assert_eq!((d.player, d.purpose), (P1, Purpose::Trigger));
    trigger(&mut g, Card::Retriever);
    choose_kinds(&mut g, &[Card::Village]);
    assert_eq!(hand_kinds(&g, P1), [Card::Copper]);
    assert_eq!(in_play_kinds(&g, P1), [Card::Retriever, Card::Village]);
    assert_eq!(g.pending().unwrap().player, P0);
    assert_eq!(g.turn.actions, 0);
}

#[test]
fn piper_draws_through_cards_costing_four() {
    let mut g = setup(&[Card::Piper, Card::Smithy]);
    hand(&mut g, P0, &[Card::Piper]);
    deck(&mut g, P0, &[Card::Smithy, Card::Smithy]);
    discard(&mut g, P0, &[Card::Smithy]);
    g.start();
    play(&mut g, Card::Piper);
    assert_eq!(hand_kinds(&g, P0), [Card::Smithy; 3]);
    let revealed = |g: &Game| {
        g.log()
            .iter()
            .filter(|e| matches!(e, Event::Revealed { player: P0, .. }))
            .count()
    };
    assert_eq!(revealed(&g), 3);
    assert_eq!(g.turn.actions, 1);

    let mut g = setup(&[Card::Piper, Card::Smithy]);
    hand(&mut g, P0, &[Card::Piper]);
    deck(&mut g, P0, &[Card::Smithy, Card::Copper, Card::Estate]);
    // The -1 Card token costs a draw, not the ones after it.
    g.players[0].minus_card = true;
    g.start();
    play(&mut g, Card::Piper);
    assert!(!g.player(P0).minus_card);
    assert_eq!(hand_kinds(&g, P0), [Card::Smithy, Card::Copper]);
}

#[test]
fn gambler_books_with_an_empty_hand_and_gains_a_cart_with_one_or_two_cards() {
    for (rest, books, carts) in [(0, true, 0), (1, false, 1), (2, false, 1), (3, false, 0)] {
        let mut g = setup(&[Card::Gambler]);
        let mut cards = vec![Card::Gambler];
        cards.extend(vec![Card::Copper; rest]);
        hand(&mut g, P0, &cards);
        g.start();
        play(&mut g, Card::Gambler);
        assert_eq!(
            g.player(P0).projects.contains(&Card::Mathematics),
            books,
            "{rest}"
        );
        assert_eq!(discard_kinds(&g, P0), vec![Card::Cart; carts], "{rest}");
        // Mathematics doubles the $2 and the Buy as soon as the Buy phase starts.
        assert_eq!(g.turn.coins, if books { 4 } else { 2 }, "{rest}");
        assert_eq!(g.turn.buys, if books { 2 } else { 1 }, "{rest}");
    }
}

#[test]
fn mathematics_doubles_once_per_turn_after_coffers_and_storage() {
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Storage],
        ..GameConfig::new(2, vec![Card::Gambler, Card::Villa, Card::Festival], 30)
    });
    give_project(&mut g, P0, Card::Mathematics);
    give_project(&mut g, P0, Card::Storage);
    hand(&mut g, P0, &[Card::Festival]);
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.players[0].coffers = 1;
    g.start();
    play(&mut g, Card::Festival);
    trigger(&mut g, Card::Storage);
    respond(&mut g, Response::Number(1));
    // ($2 + $1 + $3) and (2 + 1) Buys, doubled.
    assert_eq!((g.turn.coins, g.turn.buys), (12, 6));

    // Villa's second Buy phase doubles nothing, so Coffers can wait for it.
    g.players[0].coffers = 1;
    buy(&mut g, Card::Villa);
    assert_eq!((g.turn.coins, g.turn.buys), (8, 5));
    to_buy(&mut g);
    assert_eq!(g.turn.phase, Phase::Buy);
    assert_eq!((g.turn.coins, g.turn.buys), (8, 5));

    // The next turn doubles again.
    hand(&mut g, P0, &[Card::Festival]);
    next_turn(&mut g);
    hand(&mut g, P0, &[Card::Festival]);
    g.players[0].coffers = 0;
    next_turn(&mut g);
    assert_eq!(g.turn.player, P0);
    play(&mut g, Card::Festival);
    assert_eq!((g.turn.coins, g.turn.buys), (4, 4));
}

#[test]
fn mathematics_doubles_coffers_gained_at_the_start_of_the_same_buy_phase() {
    for spent in [0, 1] {
        let mut g = setup(&[Card::Gambler, Card::Swashbuckler]);
        give_project(&mut g, P0, Card::Mathematics);
        give_project(&mut g, P0, Card::Guildhall);
        for (artifact, holder) in &mut g.artifacts {
            if *artifact == Card::TreasureChest {
                *holder = Some(P0);
            }
        }
        g.start();
        to_buy(&mut g);
        // The Treasure Chest's Gold gives a Coffer (Guildhall).
        trigger(&mut g, Card::TreasureChest);
        respond(&mut g, Response::Number(spent));
        assert_eq!((g.turn.coins, g.turn.buys), (2 * spent as u32, 2));
        assert_eq!(g.player(P0).coffers, 1 - spent as u32);
    }
}

#[test]
fn fortune_doubles_nothing_after_mathematics() {
    let mut g = setup(&[Card::Gambler, Card::Gladiator, Card::Festival]);
    give_project(&mut g, P0, Card::Mathematics);
    hand(&mut g, P0, &[Card::Festival, Card::Fortune]);
    g.start();
    play(&mut g, Card::Festival);
    to_buy(&mut g);
    assert_eq!((g.turn.coins, g.turn.buys), (4, 4));
    play(&mut g, Card::Fortune);
    assert_eq!((g.turn.coins, g.turn.buys), (4, 5));
}

#[test]
fn lecture_hall_trades_the_hand_down_to_one_card_for_any_action() {
    let game = |cards: &[Card]| {
        let mut g = setup_with(GameConfig {
            landscapes: vec![Card::LectureHall],
            ..GameConfig::new(2, vec![Card::KingsCourt, Card::Smithy], 31)
        });
        give_project(&mut g, P0, Card::LectureHall);
        hand(&mut g, P0, cards);
        g.start();
        g
    };
    let start = [Card::Smithy, Card::Copper, Card::Copper, Card::Estate];
    let mut g = game(&start);
    trigger(&mut g, Card::LectureHall);
    choose_kinds(&mut g, &[Card::Copper, Card::Copper, Card::Estate]);
    choose_pile(&mut g, Card::KingsCourt);
    assert_eq!(hand_kinds(&g, P0), [Card::Smithy]);
    assert!(discard_kinds(&g, P0).contains(&Card::KingsCourt));

    let mut g = game(&start);
    respond(&mut g, Response::option(Opt::No));
    assert_eq!(g.hand(P0).len(), 4);

    // A hand of one card has nothing to discard.
    let g = game(&[Card::Smithy]);
    assert!(matches!(
        g.pending().unwrap().kind,
        DecisionKind::Turn { .. }
    ));
}

#[test]
fn banking_takes_coppers_from_the_discard_pile_at_the_start_of_the_turn() {
    let mut g = setup_with(GameConfig {
        landscapes: vec![Card::Banking],
        ..GameConfig::new(2, vec![Card::Smithy], 32)
    });
    give_project(&mut g, P0, Card::Banking);
    hand(&mut g, P0, &[Card::Estate]);
    discard(
        &mut g,
        P0,
        &[Card::Copper, Card::Silver, Card::Copper, Card::Copper],
    );
    g.start();
    assert_eq!(kinds(&g, &candidates(&g)), [Card::Copper; 3]);
    choose_kinds(&mut g, &[Card::Copper, Card::Copper]);
    assert_eq!(
        hand_kinds(&g, P0),
        [Card::Estate, Card::Copper, Card::Copper]
    );
    assert_eq!(discard_kinds(&g, P0), [Card::Silver, Card::Copper]);
}
