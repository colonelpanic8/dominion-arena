use super::*;
use crate::game::Phase;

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
