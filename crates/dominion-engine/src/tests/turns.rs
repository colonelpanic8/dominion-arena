//! Turn order across sets: extra turns, skipped turns, the round after the game's end and
//! effects that last until a turn starts.

use super::*;
use crate::game::Pos;

fn game(players: u8, kingdom: &[Card], landscapes: &[Card]) -> Game {
    setup_with(GameConfig {
        colonies: Some(false),
        shelters: Some(false),
        landscapes: landscapes.to_vec(),
        ..GameConfig::new(players, kingdom.to_vec(), 7)
    })
}

fn turn_starts(g: &Game) -> usize {
    g.log()
        .iter()
        .filter(|e| matches!(e, Event::TurnStart { .. }))
        .count()
}

/// Ends phases until the turn is over: the next one has started, the game has ended, or a
/// player is asked which extra turn to take.
fn end_turn(g: &mut Game) {
    let n = turn_starts(g);
    while turn_starts(g) == n
        && let Some(DecisionKind::Turn { .. }) = g.pending().map(|d| &d.kind)
    {
        end_phase(g);
    }
}

/// Answers `p`'s choice among their extra turns with the one from `source`.
fn take_turn(g: &mut Game, p: PlayerId, source: Card) {
    let d = g.pending().expect("a decision is pending");
    assert_eq!((d.player, d.purpose), (p, Purpose::Either), "{d:?}");
    respond(g, Response::option(Opt::Card(source)));
    let chosen = g.log().iter().rev().find_map(|e| match e {
        Event::Chosen {
            player, choices, ..
        } if *player == p => Some(choices.clone()),
        _ => None,
    });
    let take = format!("Take the extra turn from {source}");
    assert!(chosen.is_some_and(|c| c.len() == 1 && c[0].starts_with(&take)));
}

/// What the next turn is: its player and the extra turn's source.
fn turn(g: &Game) -> (PlayerId, Option<Card>) {
    let t = g.turn();
    (t.player, t.extra)
}

fn in_play_kinds(g: &Game, p: PlayerId) -> Vec<Card> {
    kinds(g, g.in_play(p))
}

/// Enters the Buy phase, if the Action phase is still on, with `coins` and `buys`.
fn buy_phase(g: &mut Game, coins: u32, buys: u32) {
    if let Some(DecisionKind::Turn {
        phase: Phase::Action,
        ..
    }) = g.pending().map(|d| &d.kind)
    {
        end_phase(g);
    }
    g.turn.coins = coins;
    g.turn.buys = buys;
    g.pending = None;
    g.run(crate::frame::Input::Start);
}

/// P0 plays `actions`, then buys `events` with their Buys, which ends their first turn.
fn first_turn(kingdom: &[Card], actions: &[Card], events: &[Card]) -> Game {
    let mut g = game(2, kingdom, events);
    hand(&mut g, P0, actions);
    deck(&mut g, P0, &[Card::Copper; 20]);
    g.start();
    for &card in actions {
        play(&mut g, card);
    }
    buy_phase(&mut g, 4 * events.len() as u32, events.len() as u32);
    for &event in events {
        respond(&mut g, Response::Move(Move::BuyLandscape(event)));
    }
    g
}

fn leave_one(g: &mut Game, card: Card) {
    let pile = g.supply_pile(card).unwrap();
    let all = g.pile(pile).cards.clone();
    for &c in &all[1..] {
        g.move_card(c, Zone::Trash, Pos::Top);
    }
}

fn buy_the_last_province(g: &mut Game) {
    buy_phase(g, 8, 1);
    buy(g, Card::Province);
}

#[test]
fn seize_the_days_turn_can_follow_missions_but_not_the_other_way_round() {
    for events in [
        [Card::SeizeTheDay, Card::Mission],
        [Card::Mission, Card::SeizeTheDay],
    ] {
        let mut g = first_turn(&[], &[], &events);
        let d = g.pending().unwrap();
        assert_eq!(
            d.question.as_deref(),
            Some("Between turns: which extra turn do you take next?")
        );
        let mut labels = trigger_labels(&g);
        labels.sort();
        assert_eq!(
            labels,
            [
                "Take the extra turn from Mission",
                "Take the extra turn from Seize the Day (the extra turn from Mission is then lost: no third turn in a row)"
            ]
        );
        take_turn(&mut g, P0, Card::Mission);
        assert_eq!(turn(&g), (P0, Some(Card::Mission)));
        end_turn(&mut g);
        assert_eq!(turn(&g), (P0, Some(Card::SeizeTheDay)));
        end_turn(&mut g);
        assert_eq!(turn(&g), (P1, None));

        let mut g = first_turn(&[], &[], &events);
        take_turn(&mut g, P0, Card::SeizeTheDay);
        assert_eq!(turn(&g), (P0, Some(Card::SeizeTheDay)));
        end_turn(&mut g);
        // Mission's would be a third turn in a row.
        assert_eq!(turn(&g), (P1, None));
        assert!(g.extra_turns().is_empty());
    }
}

#[test]
fn of_missions_and_journeys_turns_the_player_takes_one_and_the_other_fails() {
    for taken in [Card::Mission, Card::Journey] {
        let mut g = first_turn(&[], &[], &[Card::Mission, Card::Journey]);
        take_turn(&mut g, P0, taken);
        assert_eq!(turn(&g), (P0, Some(taken)));
        end_turn(&mut g);
        assert_eq!(turn(&g), (P1, None));
    }
}

/// "If Outpost fails, or its turn is skipped by Lich, you discard it during Clean-up of the
/// next turn, whoever's turn it is." (wiki, Outpost)
#[test]
fn an_outpost_whose_turn_fails_is_discarded_in_the_next_clean_up() {
    let mut g = first_turn(&[Card::Outpost], &[Card::Outpost], &[Card::Mission]);
    take_turn(&mut g, P0, Card::Mission);
    assert_eq!(turn(&g), (P0, Some(Card::Mission)));
    // Outpost still left only 3 cards for this hand.
    assert_eq!(g.hand(P0).len(), 3);
    assert_eq!(in_play_kinds(&g, P0), [Card::Outpost]);
    end_turn(&mut g);
    assert_eq!(turn(&g), (P1, None));
    let lost = Event::ExtraTurnLost {
        player: P0,
        source: Card::Outpost,
    };
    assert_eq!(g.log().iter().filter(|&e| *e == lost).count(), 1);
    assert_eq!(in_play_kinds(&g, P0), [Card::Outpost]);
    end_turn(&mut g);
    assert!(g.in_play(P0).is_empty());
}

#[test]
fn lich_skips_the_extra_turn_its_player_takes_first() {
    let mut g = first_turn(
        &[Card::Wizards, Card::Odysseys],
        &[Card::Voyage, Card::Lich],
        &[Card::Mission],
    );
    take_turn(&mut g, P0, Card::Voyage);
    assert_eq!(turn(&g), (P0, Some(Card::Mission)));
    assert_eq!(g.player(P0).skip_turns, 0);
    assert!(g.log().contains(&Event::TurnSkipped {
        player: P0,
        extra: Some(Card::Voyage),
    }));
    end_turn(&mut g);
    assert_eq!(turn(&g), (P1, None));
    assert!(g.in_play(P0).is_empty());
}

/// A skipped turn isn't taken, so the turns around it are in a row.
#[test]
fn turns_around_another_players_skipped_turn_are_in_a_row() {
    let mut g = game(2, &[Card::Wizards], &[Card::Mission]);
    hand(&mut g, P1, &[Card::Lich]);
    deck(&mut g, P1, &[Card::Copper; 20]);
    g.start();
    end_turn(&mut g);
    play(&mut g, Card::Lich);
    end_turn(&mut g);
    end_turn(&mut g);
    assert_eq!(turn(&g), (P0, None));
    assert_eq!(g.player(P0).turns_taken, 3);
    let skipped = Event::TurnSkipped {
        player: P1,
        extra: None,
    };
    let at = g.log().iter().position(|e| *e == skipped).expect("logged");
    assert!(matches!(
        g.log()[at + 1],
        Event::TurnStart { player: P0, .. }
    ));
    buy_phase(&mut g, 4, 1);
    respond(&mut g, Response::Move(Move::BuyLandscape(Card::Mission)));
    // Mission's would be P0's third turn in a row.
    assert_eq!(turn(&g), (P1, None));
}

#[test]
fn lich_skips_a_fleet_turn() {
    let mut g = game(3, &[Card::Wizards], &[Card::Fleet]);
    g.players[0].projects.push(Card::Fleet);
    g.players[1].projects.push(Card::Fleet);
    leave_one(&mut g, Card::Province);
    hand(&mut g, P0, &[Card::Lich]);
    deck(&mut g, P0, &[Card::Copper; 20]);
    g.start();
    play(&mut g, Card::Lich);
    buy_the_last_province(&mut g);
    assert_eq!(turn(&g), (P1, None));
    end_turn(&mut g);
    let outcome = g.outcome().expect("P0's Fleet turn is skipped");
    assert_eq!(outcome.turns, [1, 0, 0]);
}

#[test]
fn extra_turns_are_taken_between_fleet_turns_but_not_after_the_last() {
    let mut g = game(2, &[Card::Outpost], &[Card::Fleet]);
    g.players[1].projects.push(Card::Fleet);
    leave_one(&mut g, Card::Province);
    hand(&mut g, P0, &[Card::Outpost]);
    hand(&mut g, P1, &[Card::Outpost]);
    g.start();
    play(&mut g, Card::Outpost);
    buy_the_last_province(&mut g);
    assert_eq!(turn(&g), (P0, Some(Card::Outpost)));
    end_turn(&mut g);
    assert_eq!(turn(&g), (P1, None));
    play(&mut g, Card::Outpost);
    end_turn(&mut g);
    assert!(g.outcome().is_some());
    // Neither turn after P0's first counts: each is logged as the card that gave it.
    let starts: Vec<_> = (g.log().iter())
        .filter_map(|e| match e {
            Event::TurnStart {
                player,
                number,
                extra,
                ..
            } => Some((*player, *number, *extra)),
            _ => None,
        })
        .collect();
    assert_eq!(
        starts,
        [
            (P0, 1, None),
            (P0, 1, Some(Card::Outpost)),
            (P1, 0, Some(Card::Fleet)),
        ]
    );
}

#[test]
fn no_extra_turn_is_taken_once_the_game_has_ended() {
    let mut g = game(2, &[Card::Outpost], &[]);
    leave_one(&mut g, Card::Province);
    hand(&mut g, P0, &[Card::Outpost]);
    g.start();
    play(&mut g, Card::Outpost);
    buy_the_last_province(&mut g);
    assert!(g.outcome().is_some());
}

#[test]
fn frigate_played_at_the_start_of_a_turn_lasts_until_the_next_turn() {
    let mut g = game(2, &[Card::Frigate, Card::Village], &[Card::Piazza]);
    g.players[0].projects.push(Card::Piazza);
    hand(&mut g, P0, &[Card::Copper]);
    deck(&mut g, P0, &[Card::Frigate]);
    let mut cards = vec![Card::Village];
    cards.extend([Card::Copper; 4]);
    hand(&mut g, P1, &cards);
    deck(&mut g, P1, &[Card::Copper; 5]);
    g.start();
    // Piazza plays the Frigate at the start of P0's turn.
    assert_eq!(in_play_kinds(&g, P0), [Card::Frigate]);
    end_turn(&mut g);
    assert_eq!(in_play_kinds(&g, P0), [Card::Frigate]);
    play(&mut g, Card::Village);
    // P1 has 5 cards in hand after the Village and discards down to 4.
    assert_eq!(g.hand(P1).len(), 4);
    end_turn(&mut g);
    end_turn(&mut g);
    assert_eq!(turn(&g), (P1, None));
    assert!(g.in_play(P0).is_empty());
}

#[test]
fn outpost_played_at_the_start_of_a_turn_stays_in_play_through_its_extra_turn() {
    let mut g = game(2, &[Card::Outpost], &[Card::Piazza]);
    g.players[0].projects.push(Card::Piazza);
    deck(
        &mut g,
        P0,
        &[Card::Outpost, Card::Copper, Card::Copper, Card::Copper],
    );
    g.start();
    assert_eq!(in_play_kinds(&g, P0), [Card::Outpost]);
    end_turn(&mut g);
    assert_eq!(turn(&g), (P0, Some(Card::Outpost)));
    assert_eq!(in_play_kinds(&g, P0), [Card::Outpost]);
    end_turn(&mut g);
    assert!(g.in_play(P0).is_empty());
}

/// "Until your next turn" ends the instant that turn starts. Lighthouse's page: "if you
/// trash a Hunting Grounds with Donate and gain a Duchy, Lighthouse won't protect you from
/// Black Cat"; Frigate's attack is over by then too.
#[test]
fn until_your_next_turn_effects_are_over_during_the_start_of_that_turn() {
    let mut g = game(
        2,
        &[
            Card::Lighthouse,
            Card::Frigate,
            Card::Workshop,
            Card::Farmhands,
            Card::BlackCat,
        ],
        &[],
    );
    hand(
        &mut g,
        P0,
        &[
            Card::Lighthouse,
            Card::Frigate,
            Card::Workshop,
            Card::Gold,
            Card::Gold,
        ],
    );
    deck(&mut g, P0, &[Card::Copper; 10]);
    hand(&mut g, P1, &[Card::Copper; 5]);
    let mut cards = vec![Card::BlackCat];
    cards.extend([Card::Copper; 6]);
    deck(&mut g, P1, &cards);
    g.start();
    play(&mut g, Card::Lighthouse);
    play(&mut g, Card::Frigate);
    play(&mut g, Card::Gold);
    play(&mut g, Card::Gold);
    buy(&mut g, Card::Farmhands);
    // Farmhands sets the Workshop aside to play at the start of the next turn.
    super::intrigue::trigger(&mut g, Card::Farmhands);
    assert_eq!(turn(&g), (P1, None));
    end_turn(&mut g);
    assert_eq!(turn(&g), (P0, None));
    super::intrigue::trigger(&mut g, Card::Farmhands);
    // P0 gains an Estate, and P1 plays Black Cat.
    choose_pile(&mut g, Card::Estate);
    super::intrigue::trigger(&mut g, Card::BlackCat);
    assert_eq!(g.count_owned(P0, Card::Curse), 1);
    assert_eq!(g.hand(P1).len(), 5 - 1 + 2, "no discarding down to 4");
}

fn turns_started(g: &Game) -> usize {
    g.log()
        .iter()
        .filter(|e| matches!(e, Event::TurnStart { .. }))
        .count()
}

/// Ends phases until the next turn has started.
fn to_next_turn(g: &mut Game) {
    let n = turns_started(g);
    while turns_started(g) == n
        && let Some(DecisionKind::Turn { .. }) = g.pending().map(|d| &d.kind)
    {
        end_phase(g);
    }
}

/// Wiki, Outpost: "If multiple players play Outpost on the same turn, the extra turns go in
/// turn order, starting with the player who took the most recent regular turn."
#[test]
fn extra_turns_go_in_turn_order_from_the_last_regular_turn() {
    let mut g = crate::tests::intrigue::setup3(&[Card::Outpost]);
    for p in [P0, P1, P2] {
        hand(&mut g, p, &[Card::Outpost]);
        deck(&mut g, p, &[Card::Copper; 20]);
    }
    g.start();
    // P0's regular turn: P1 plays an Outpost.
    play_out_of_turn(&mut g, P1, Card::Outpost);
    to_next_turn(&mut g);
    assert_eq!((g.turn().player, g.turn().extra), (P1, Some(Card::Outpost)));
    hand(&mut g, P0, &[Card::Outpost]);
    hand(&mut g, P2, &[Card::Outpost]);
    // P1's extra turn: P2 and P0 play an Outpost. The most recent regular turn was P0's.
    play_out_of_turn(&mut g, P2, Card::Outpost);
    play_out_of_turn(&mut g, P0, Card::Outpost);
    to_next_turn(&mut g);
    assert_eq!((g.turn().player, g.turn().extra), (P0, Some(Card::Outpost)));
}

/// Two Outposts played on another player's turn give two extra turns, neither a third in a
/// row, and then their player's regular turn still comes. Both shrink the same next hand,
/// the one drawn in the first extra turn's Clean-up.
#[test]
fn two_outposts_on_another_players_turn_give_two_turns_before_the_regular_one() {
    let mut g = game(2, &[Card::Outpost], &[]);
    let outposts = [Card::Outpost, Card::Outpost];
    hand(&mut g, P1, &[&outposts[..], &[Card::Copper; 3]].concat());
    for p in [P0, P1] {
        deck(&mut g, p, &[Card::Copper; 30]);
    }
    g.start();
    play_out_of_turn(&mut g, P1, Card::Outpost);
    let first = g.in_play(P1)[0];
    play_out_of_turn(&mut g, P1, Card::Outpost);
    let second = *g.in_play(P1).iter().find(|&&c| c != first).unwrap();
    assert_eq!(turn(&g), (P0, None));
    end_turn(&mut g);

    // The first Outpost turn, with what was left of the hand.
    assert_eq!(turn(&g), (P1, Some(Card::Outpost)));
    assert_eq!(g.hand(P1).len(), 3);
    assert_eq!(g.in_play(P1), [first, second]);
    let drew = |g: &Game| {
        let draws = g.log().iter().rev().find_map(|e| match e {
            Event::Drew { player: P1, count } => Some(*count),
            _ => None,
        });
        draws.expect("P1 has drawn")
    };
    end_turn(&mut g);

    // The second, with the 3 cards the first one's Clean-up drew.
    assert_eq!(turn(&g), (P1, Some(Card::Outpost)));
    assert_eq!((drew(&g), g.hand(P1).len()), (3, 3));
    // Only the Outpost whose turn that was has been discarded.
    assert_eq!(g.zone(first), Zone::Discard(P1));
    assert_eq!(g.in_play(P1), [second]);
    end_turn(&mut g);

    // P1's regular turn, their third in a row, with a full hand.
    assert_eq!(turn(&g), (P1, None));
    assert_eq!((drew(&g), g.hand(P1).len()), (5, 5));
    assert_eq!(g.zone(second), Zone::Discard(P1));
    let lost = |e: &Event| matches!(e, Event::ExtraTurnLost { .. });
    assert!(!g.log().iter().any(lost));
    end_turn(&mut g);

    assert_eq!(turn(&g), (P0, None));
    assert!(g.in_play(P1).is_empty());
}

/// Wiki, Outpost: an extra turn that would be a third in a row fails only once it is up
/// next: "Outpost hasn't failed yet because another player might somehow be able to take an
/// extra turn first." With extra turns in turn order from the most recent regular turn's
/// player, another player's extra turn can come between.
#[test]
fn an_extra_turn_fails_only_when_it_is_up_next() {
    let mut g = crate::tests::intrigue::setup3(&[Card::Outpost, Card::Odysseys]);
    for p in [P0, P1, P2] {
        deck(&mut g, p, &[Card::Copper; 30]);
    }
    hand(&mut g, P1, &[Card::Outpost, Card::Outpost]);
    g.start();
    // P0's regular turn: P1 plays two Outposts, for two turns in a row.
    play_out_of_turn(&mut g, P1, Card::Outpost);
    play_out_of_turn(&mut g, P1, Card::Outpost);
    to_next_turn(&mut g);
    assert_eq!((g.turn().player, g.turn().extra), (P1, Some(Card::Outpost)));
    to_next_turn(&mut g);
    assert_eq!((g.turn().player, g.turn().extra), (P1, Some(Card::Outpost)));
    // P1's second Outpost turn: P1 plays a Voyage, P0 an Outpost.
    hand(&mut g, P1, &[Card::Voyage]);
    hand(&mut g, P0, &[Card::Outpost]);
    play_out_of_turn(&mut g, P1, Card::Voyage);
    play_out_of_turn(&mut g, P0, Card::Outpost);
    to_next_turn(&mut g);
    // P0's turn first (the most recent regular turn was theirs), then P1's Voyage turn,
    // which is no longer a third turn in a row.
    assert_eq!((g.turn().player, g.turn().extra), (P0, Some(Card::Outpost)));
    to_next_turn(&mut g);
    assert_eq!((g.turn().player, g.turn().extra), (P1, Some(Card::Voyage)));
}

/// Both players with no cards at all and nothing left at $0: no one is ever asked
/// anything again.
fn stuck(kingdom: &[Card]) -> Game {
    let mut g = game(2, kingdom, &[]);
    for p in [P0, P1] {
        hand(&mut g, p, &[]);
        deck(&mut g, p, &[]);
        discard(&mut g, p, &[]);
    }
    for card in [Card::Copper, Card::Curse] {
        leave_one(&mut g, card);
        let pile = g.supply_pile(card).unwrap();
        let last = g.pile(pile).cards[0];
        g.move_card(last, Zone::Trash, Pos::Top);
    }
    g
}

#[test]
fn a_game_where_nobody_can_be_asked_anything_ends_stalled() {
    let g = stuck(&[Card::Village, Card::Smithy]);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut g = g;
        g.start();
        let _ = tx.send(g);
    });
    let g = rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the game never stops running");
    let o = g.outcome().expect("the game is over");
    assert_eq!(o.reason, EndReason::Stalled);
    assert_eq!(o.winners, vec![P0, P1]);
    assert_eq!(turn_starts(&g), (STALL_ROUNDS * 2) as usize);
    assert!(g.pending().is_none());
}

#[test]
fn a_decision_now_and_then_keeps_the_game_going() {
    let mut g = stuck(&[Card::Village, Card::Smithy]);
    deck(&mut g, P0, &[Card::Village]);
    g.start();
    for _ in 0..(STALL_ROUNDS * 4) {
        assert_eq!(g.pending().map(|d| d.player), Some(P0));
        end_phase(&mut g);
    }
    assert!(g.outcome().is_none());
}
