//! Interactions between cards of several sets, from bugs players reported in other
//! implementations of the game.

use super::intrigue::trigger_labels as labels;
use super::*;
use crate::game::Mat;

/// What plays a card more than once, but for Procession, which plays no Durations.
const THRONES: &[Card] = &[
    Card::ThroneRoom,
    Card::KingsCourt,
    Card::Disciple,
    Card::RoyalCarriage,
    Card::Crown,
    Card::Joust,
    Card::Ghost,
    Card::Citadel,
    Card::Scepter,
    Card::Mastermind,
    Card::Specialist,
    Card::Flagship,
    Card::Reckless,
    Card::Daimyo,
];

fn game(kingdom: &[Card], landscapes: &[Card]) -> Game {
    setup_with(GameConfig {
        colonies: Some(false),
        shelters: Some(false),
        landscapes: landscapes.to_vec(),
        ..GameConfig::new(2, kingdom.to_vec(), 7)
    })
}

/// Asks the pending turn decision again after a test changed the turn's resources.
fn reask(g: &mut Game) {
    assert_eq!(purpose(g), Purpose::Turn);
    g.pending = None;
    g.run(crate::frame::Input::Start);
}

/// Goes to the Buy phase, if it isn't yet, with `coins` and `buys` to spend.
fn to_buy(g: &mut Game, coins: u32, buys: u32) {
    g.turn.coins = coins;
    g.turn.buys = buys;
    if g.turn().phase == Phase::Action {
        end_phase(g);
    } else {
        reask(g);
    }
    assert_eq!(g.turn().phase, Phase::Buy);
}

fn buy_landscape(g: &mut Game, card: Card) {
    respond(g, Response::Move(Move::BuyLandscape(card)));
}

fn at_turn(g: &Game) -> bool {
    g.pending().is_none_or(|d| d.purpose == Purpose::Turn)
}

/// Accepts the pending trigger of `card`.
fn trigger(g: &mut Game, card: Card) {
    let i = trigger_cards(g)
        .iter()
        .position(|&c| c == card)
        .unwrap_or_else(|| panic!("no {card} trigger: {:?}", g.pending()));
    respond(g, Response::option(Opt::Trigger(i as u16)));
}

/// Ends phases until a new turn starts or a decision other than the turn's own comes up.
fn next_turn(g: &mut Game) {
    let starts = |g: &Game| {
        let is_start = |e: &&Event| matches!(e, Event::TurnStart { .. });
        g.log().iter().filter(is_start).count()
    };
    let n = starts(g);
    while starts(g) == n && g.outcome().is_none() && at_turn(g) {
        end_phase(g);
    }
}

/// P0 has had `by` play `card` more than once, and has another `card` in hand with
/// Actions left to play it.
fn throned(by: Card, card: Card) -> Game {
    let landscapes: &[Card] = match by {
        Card::Citadel | Card::Reckless => &[by],
        _ => &[],
    };
    let mut kingdom = vec![card, Card::Village];
    match by {
        Card::Disciple => kingdom.push(Card::Peasant),
        Card::Ghost => kingdom.push(Card::Exorcist),
        Card::Citadel | Card::Reckless => {}
        _ => kingdom.push(by),
    }
    let mut config = GameConfig {
        colonies: Some(false),
        shelters: Some(false),
        landscapes: landscapes.to_vec(),
        ..GameConfig::new(2, kingdom, 7)
    };
    if by == Card::Reckless {
        config.setup_choices.insert(by, vec![card]);
    }
    let mut g = setup_with(config);
    deck(&mut g, P0, &[Card::Copper; 30]);
    let mut cards = vec![card, card];
    match by {
        Card::Citadel => g.players[0].projects.push(by),
        Card::Reckless => {}
        Card::RoyalCarriage => {
            g.create(by, Zone::Mat(P0, Mat::Tavern));
        }
        Card::Joust => cards.extend([by, Card::Province]),
        Card::Ghost => {
            cards = vec![by];
            deck(&mut g, P0, &[card]);
            discard(&mut g, P0, &[Card::Copper; 30]);
        }
        _ => cards.push(by),
    }
    hand(&mut g, P0, &cards);
    g.start();
    g.turn.actions = 9;
    reask(&mut g);
    match by {
        Card::Citadel | Card::Reckless => play(&mut g, card),
        Card::RoyalCarriage => {
            play(&mut g, card);
            trigger(&mut g, by);
        }
        Card::Joust => {
            play(&mut g, by);
            choose_kinds(&mut g, &[Card::Province]);
            choose_pile(&mut g, Card::Coronet);
            play(&mut g, Card::Coronet);
            choose_kinds(&mut g, &[card]);
        }
        Card::Flagship | Card::Daimyo => {
            play(&mut g, by);
            play(&mut g, card);
        }
        Card::Scepter => {
            play(&mut g, card);
            // Without ending the Action phase, as Storyteller would.
            play_out_of_turn(&mut g, P0, by);
            respond(&mut g, Response::option(Opt::Mode(1)));
            if !at_turn(&g) {
                choose_kinds(&mut g, &[card]);
            }
        }
        Card::Specialist => {
            play(&mut g, by);
            choose_kinds(&mut g, &[card]);
            respond(&mut g, Response::option(Opt::Mode(0)));
        }
        Card::Ghost | Card::Mastermind => {
            while by == Card::Ghost && g.turn().phase != Phase::Night {
                end_phase(&mut g);
            }
            play(&mut g, by);
            while g.turn().player == P0 {
                end_phase(&mut g);
            }
            hand(&mut g, P0, &[card, card]);
            while g.turn().player == P1 {
                end_phase(&mut g);
            }
            if by == Card::Mastermind {
                choose_kinds(&mut g, &[card]);
            }
        }
        _ => {
            play(&mut g, by);
            choose_kinds(&mut g, &[card]);
        }
    }
    g
}

/// Chooses `card` if asked for cards: a forced choice is made without asking.
fn choose_if_asked(g: &mut Game, card: Card) {
    if matches!(g.pending().unwrap().kind, DecisionKind::Cards { .. }) {
        choose_kinds(g, &[card]);
    }
}

/// Gains from the Supply pile with `card` on top.
fn gain_top(g: &mut Game, card: Card) {
    let on_top = |p: &Pile| p.cards.last().is_some_and(|&c| g.card(c) == card);
    let at = g
        .piles()
        .iter()
        .position(on_top)
        .expect("a pile's top card");
    respond(g, Response::Pile(Some(PileId(at as u8))));
}

/// Answers questions until a turn decision, doing as little as possible.
fn settle(g: &mut Game) {
    while !at_turn(g) {
        let r = match &g.pending().unwrap().kind {
            DecisionKind::Cards {
                candidates, min, ..
            } => Response::Cards(candidates[..*min].to_vec()),
            DecisionKind::Choose { options, .. } if options.contains(&Opt::No) => {
                Response::option(Opt::No)
            }
            DecisionKind::Choose { options, .. } => Response::option(*options.last().unwrap()),
            DecisionKind::Pile { piles, optional } => {
                Response::Pile((!optional).then_some(piles[0]))
            }
            k => panic!("unexpected {k:?}"),
        };
        respond(g, r);
    }
}

// ---- Cargo Ship ----

/// How many Cargo Ships stay in play after two gains are both set aside, for every way of
/// choosing the Cargo Ships. Options must also read differently.
fn ships_kept(g: &Game, gains: usize, out: &mut Vec<usize>) {
    let mut g = g.clone();
    if at_turn(&g) {
        if gains > 0 {
            buy(&mut g, Card::Copper);
            return ships_kept(&g, gains - 1, out);
        }
        while g.turn().player == P0 {
            end_phase(&mut g);
        }
        let kept = kinds(&g, g.in_play(P0));
        out.push(kept.iter().filter(|&&c| c == Card::CargoShip).count());
        return;
    }
    let names = labels(&g);
    for (i, card) in trigger_cards(&g).into_iter().enumerate() {
        assert_eq!(card, Card::CargoShip);
        assert!(
            !names[..i].contains(&names[i]),
            "same label twice: {names:?}"
        );
        let mut g = g.clone();
        respond(&mut g, Response::option(Opt::Trigger(i as u16)));
        ships_kept(&g, gains, out);
    }
}

/// P0, with a doubled Cargo Ship, plays a plain one and gains two cards: both can go on
/// the doubled one (the plain one is then discarded), or one on each.
fn check_ship_choice(mut g: Game, by: Card) {
    settle(&mut g);
    g.turn.actions = 9;
    reask(&mut g);
    play(&mut g, Card::CargoShip);
    settle(&mut g);
    while g.turn().phase == Phase::Action {
        end_phase(&mut g);
    }
    g.turn.buys = 3;
    reask(&mut g);
    let mut kept = vec![];
    ships_kept(&g, 2, &mut kept);
    assert!(kept.contains(&1), "{by}: can't put both on one: {kept:?}");
    assert!(kept.contains(&2), "{by}: can't put one on each: {kept:?}");
}

#[test]
fn cargo_ship_player_chooses_the_ship_when_one_is_throned() {
    for &by in THRONES {
        check_ship_choice(throned(by, Card::CargoShip), by);
    }
}

/// With Capitalism, a Treasure can play a Cargo Ship. Counterfeit plays no Durations.
#[test]
fn cargo_ship_player_chooses_the_ship_when_a_treasure_doubled_one() {
    for by in [Card::KingsCache, Card::Coronet, Card::Tiara] {
        let pile = if by == Card::Coronet { Card::Joust } else { by };
        let mut g = game(&[Card::CargoShip, pile], &[Card::Capitalism]);
        g.players[0].projects.push(Card::Capitalism);
        hand(&mut g, P0, &[by, Card::CargoShip, Card::CargoShip]);
        deck(&mut g, P0, &[Card::Copper; 20]);
        g.start();
        end_phase(&mut g);
        assert_eq!(g.turn().phase, Phase::Buy);
        play(&mut g, by);
        if by == Card::Coronet {
            // Coronet's Action, then its Treasure.
            choose(&mut g, &[]);
        }
        choose_kinds(&mut g, &[Card::CargoShip]);
        settle(&mut g);
        play(&mut g, Card::CargoShip);
        g.turn.buys = 3;
        reask(&mut g);
        // Tiara's own "put it onto your deck" is another option: leave it out.
        g.lasting.retain(|l| l.card != Card::Tiara);
        let mut kept = vec![];
        ships_kept(&g, 2, &mut kept);
        assert!(kept.contains(&1) && kept.contains(&2), "{by}: {kept:?}");
    }
}

// ---- Royal Carriage ----

/// Plays on, taking `plan`'s cards whenever a question allows, until Royal Carriage can be
/// called on `target`.
fn call_carriage_on(g: &mut Game, target: Card, plan: &[Card], what: Card) {
    let mut plan = plan.to_vec();
    let wanted = format!("replay {target}");
    for _ in 0..60 {
        let d = g.pending().expect("the game goes on").clone();
        let r = match &d.kind {
            DecisionKind::Choose {
                options, labels, ..
            } if d.purpose == Purpose::Trigger => {
                if let Some(i) = (labels.iter())
                    .position(|l| l.starts_with("Royal Carriage") && l.contains(&wanted))
                {
                    let plays = g.turn().played_count(P0, target);
                    respond(g, Response::option(options[i]));
                    // Citadel, or the rest of a throne's plays, may follow at once.
                    assert!(g.turn().played_count(P0, target) > plays, "{what}");
                    return;
                }
                let other = labels
                    .iter()
                    .position(|l| !l.starts_with("Royal Carriage") && !l.starts_with("Decline"));
                Response::option(other.map_or(Opt::No, |i| options[i]))
            }
            DecisionKind::Choose { options, .. } if d.purpose == Purpose::Way => {
                Response::option(*options.last().unwrap())
            }
            DecisionKind::Choose { options, min, .. } => {
                Response::Options(options[..(*min).max(1)].to_vec())
            }
            DecisionKind::Cards {
                candidates,
                min,
                max,
                ..
            } => {
                let mut chosen = vec![];
                for &c in candidates {
                    if chosen.len() < *max
                        && let Some(i) = plan.iter().position(|&k| k == g.card(c))
                    {
                        plan.remove(i);
                        chosen.push(c);
                    }
                }
                for &c in candidates {
                    if chosen.len() < *min && !chosen.contains(&c) {
                        chosen.push(c);
                    }
                }
                Response::Cards(chosen)
            }
            DecisionKind::Pile { piles, .. } => {
                let at = piles
                    .iter()
                    .position(|&p| g.pile_top(p).is_some_and(|c| plan.contains(&g.card(c))));
                Response::Pile(Some(piles[at.unwrap_or(0)]))
            }
            DecisionKind::Turn { .. } => Response::Move(Move::EndPhase),
            k => panic!("{what}: unexpected {k:?}"),
        };
        respond(g, r);
    }
    panic!("{what}: never offered Royal Carriage to replay {target}");
}

/// P0 has a Royal Carriage on the Tavern mat, `cards` in hand and `top` on the deck, in
/// their Action phase with Actions to spare.
fn with_carriage(kingdom: &[Card], landscapes: &[Card], cards: &[Card], top: &[Card]) -> Game {
    let mut kingdom = kingdom.to_vec();
    kingdom.push(Card::RoyalCarriage);
    let mut g = game(&kingdom, landscapes);
    g.create(Card::RoyalCarriage, Zone::Mat(P0, Mat::Tavern));
    hand(&mut g, P0, cards);
    let mut deck_cards = top.to_vec();
    deck_cards.extend([Card::Copper; 20]);
    deck(&mut g, P0, &deck_cards);
    g.start();
    g.turn.actions = 5;
    reask(&mut g);
    g
}

/// An Action that plays another can be replayed itself, and so can the card a Project,
/// Trait or Treasure replays.
#[test]
fn royal_carriage_can_replay_a_throne_or_the_card_it_replayed() {
    use Card::*;
    for by in [
        ThroneRoom, KingsCourt, Disciple, Crown, Specialist, Procession,
    ] {
        let pile = if by == Disciple { Peasant } else { by };
        let mut g = with_carriage(&[pile, Village], &[], &[by, Village, Village], &[]);
        play(&mut g, by);
        call_carriage_on(&mut g, by, &[Village], by);
    }
    // Coronet, Joust's Reward.
    let mut g = with_carriage(&[Joust, Village], &[], &[Coronet, Village, Village], &[]);
    play(&mut g, Coronet);
    call_carriage_on(&mut g, Coronet, &[Village], Coronet);
    // A second Royal Carriage, after the first.
    let mut g = with_carriage(&[Village], &[], &[Village], &[]);
    g.create(RoyalCarriage, Zone::Mat(P0, Mat::Tavern));
    play(&mut g, Village);
    call_carriage_on(&mut g, Village, &[], RoyalCarriage);
    call_carriage_on(&mut g, Village, &[], RoyalCarriage);
    // What replays the Village isn't an Action card just played: the Village is.
    for by in [Citadel, Flagship, Daimyo, Mastermind, Ghost, Reckless] {
        let (kingdom, landscapes): (&[Card], &[Card]) = match by {
            Citadel | Reckless => (&[Village], &[by]),
            Ghost => (&[Village, Exorcist], &[]),
            Flagship => (&[Village, Flagship], &[]),
            Daimyo => (&[Village, Daimyo], &[]),
            _ => (&[Village, Mastermind], &[]),
        };
        let mut g = with_carriage(kingdom, landscapes, &[by, Village], &[Village]);
        match by {
            Citadel => {
                g.players[0].projects.push(by);
                play(&mut g, Village);
            }
            Reckless => play(&mut g, Village),
            Flagship | Daimyo => {
                play(&mut g, by);
                if !at_turn(&g) {
                    no(&mut g);
                }
                play(&mut g, Village);
            }
            Ghost => {
                while g.turn().phase != Phase::Night {
                    end_phase(&mut g);
                }
                play(&mut g, by);
            }
            _ => {
                play(&mut g, by);
                no(&mut g);
                while g.turn().player == P0 {
                    end_phase(&mut g);
                }
                hand(&mut g, P0, &[Village; 3]);
            }
        }
        call_carriage_on(&mut g, Village, &[Village], by);
    }
    // Scepter, replaying the Village in the Buy phase.
    let mut g = with_carriage(&[Village, Scepter], &[], &[Village, Scepter], &[]);
    play(&mut g, Village);
    no(&mut g);
    if g.turn().phase == Phase::Action {
        end_phase(&mut g);
    }
    play(&mut g, Scepter);
    respond(&mut g, Response::option(Opt::Mode(1)));
    call_carriage_on(&mut g, Village, &[Village], Scepter);
}

#[test]
fn royal_carriage_can_replay_a_card_that_played_another() {
    use Card::*;
    // (the pile that brings it, the card, what is on the deck, the card called on)
    for (pile, by, top, target) in [
        (Exorcist, Imp, Copper, Imp),
        (Conclave, Conclave, Copper, Conclave),
        (Shop, Shop, Copper, Shop),
        (Vassal, Vassal, Village, Vassal),
        (Townsfolk, Elder, Copper, Elder),
        (RoyalGalley, RoyalGalley, Copper, RoyalGalley),
        (Courier, Courier, Village, Courier),
        (Herald, Herald, Copper, Herald),
        // Spell Scroll trashes itself, so only the card it plays can be replayed.
        (SackOfLoot, SpellScroll, Copper, Village),
    ] {
        let tops = if by == Herald {
            vec![Copper, Village]
        } else {
            vec![top]
        };
        let mut g = with_carriage(&[pile, Village], &[], &[by, Village], &tops);
        play(&mut g, by);
        call_carriage_on(&mut g, target, &[Village, Village], by);
        assert!(g.turn().played.contains(&Village), "{by}");
    }
    for (by, other) in [(Sauna, Avanto), (Avanto, Sauna)] {
        let mut g = with_carriage(&[Sauna], &[], &[by, other], &[]);
        play(&mut g, by);
        call_carriage_on(&mut g, by, &[other], by);
        assert!(g.turn().played.contains(&other), "{by}");
    }
    // Sailor plays a Duration gained later.
    let mut g = with_carriage(&[Sailor, CargoShip], &[], &[Sailor], &[]);
    play(&mut g, Sailor);
    no(&mut g);
    to_buy(&mut g, 3, 2);
    buy(&mut g, CargoShip);
    call_carriage_on(&mut g, CargoShip, &[], Sailor);
    // Farmhands plays the set-aside card next turn.
    let mut g = with_carriage(&[Farmhands, Village], &[], &[Village], &[]);
    to_buy(&mut g, 4, 1);
    buy(&mut g, Farmhands);
    call_carriage_on(&mut g, Village, &[Village], Farmhands);
    // Continue plays the card it gains.
    let mut g = with_carriage(&[Village], &[Continue], &[], &[]);
    to_buy(&mut g, 0, 1);
    buy_landscape(&mut g, Continue);
    call_carriage_on(&mut g, Village, &[Village], Continue);
    // Riverboat's card is never in play; Riverboat is, the turn it is played.
    let mut g = with_carriage(&[Riverboat], &[], &[Riverboat], &[]);
    play(&mut g, Riverboat);
    call_carriage_on(&mut g, Riverboat, &[], Riverboat);
}

#[test]
fn royal_carriage_can_replay_a_card_that_played_one_left_elsewhere() {
    use Card::*;
    for by in [BandOfMisfits, Overlord, Necromancer, Captain, Prince] {
        let mut g = with_carriage(&[by, Village], &[], &[by, Village], &[]);
        play(&mut g, by);
        call_carriage_on(&mut g, by, &[Village], by);
    }
    let mut g = with_carriage(&[Village], &[WayOfTheMouse], &[Village], &[]);
    play(&mut g, Village);
    call_carriage_on(&mut g, Village, &[], WayOfTheMouse);
    let mut g = with_carriage(&[Village], &[Inheritance], &[Estate], &[]);
    to_buy(&mut g, 7, 2);
    buy_landscape(&mut g, Inheritance);
    settle(&mut g);
    while g.turn().player == P0 {
        end_phase(&mut g);
    }
    hand(&mut g, P0, &[Estate]);
    next_turn(&mut g);
    play(&mut g, Estate);
    call_carriage_on(&mut g, Estate, &[], Inheritance);
}

/// The Treasure isn't an Action (but for Coronet), so the Action it plays is the one
/// replayed. Counterfeit trashes its Action after the plays, each of which can still be
/// followed.
#[test]
fn royal_carriage_can_replay_an_action_a_treasure_played() {
    use Card::*;
    for by in [Counterfeit, KingsCache, Coronet, Tiara] {
        let pile = if by == Coronet { Joust } else { by };
        let mut g = with_carriage(&[pile, Militia], &[Capitalism], &[by, Militia], &[]);
        g.players[0].projects.push(Capitalism);
        hand(&mut g, P1, &[Copper; 3]);
        end_phase(&mut g);
        play(&mut g, by);
        call_carriage_on(&mut g, Militia, &[Militia], by);
    }
    let mut g = with_carriage(&[Joust, Militia], &[Capitalism], &[Coronet, Militia], &[]);
    g.players[0].projects.push(Capitalism);
    hand(&mut g, P1, &[Copper; 3]);
    end_phase(&mut g);
    play(&mut g, Coronet);
    call_carriage_on(&mut g, Coronet, &[Militia], Coronet);
}

#[test]
fn royal_carriage_can_replay_an_action_that_played_a_treasure() {
    use Card::*;
    for (by, pile) in [(FortuneHunter, FortuneHunter), (HerbGatherer, Augurs)] {
        for target in [by, Militia] {
            let mut g = with_carriage(&[pile, Militia], &[Capitalism], &[by], &[Militia]);
            g.players[0].projects.push(Capitalism);
            hand(&mut g, P1, &[Copper; 3]);
            play(&mut g, by);
            call_carriage_on(&mut g, target, &[Militia], by);
            assert!(g.turn().played.contains(&Militia), "{by}");
        }
    }
}

// ---- Returning to the Action phase ----

/// P0 gains `villa` in the middle of an effect in their Buy phase (Crown playing Hammer
/// twice, or Continue playing a Workshop) and is asked what to gain next.
fn gaining_after(villa: Card, kingdom: &[Card], landscapes: &[Card], played: &[Card]) -> Game {
    let mut kingdom = kingdom.to_vec();
    let mut landscapes = landscapes.to_vec();
    let mut cards = played.to_vec();
    if villa == Card::Continue {
        kingdom.push(Card::Workshop);
        landscapes.push(villa);
    } else {
        kingdom.extend([villa, Card::Crown, Card::SackOfLoot]);
        cards.extend([Card::Crown, Card::Hammer]);
    }
    let mut g = game(&kingdom, &landscapes);
    hand(&mut g, P0, &cards);
    deck(&mut g, P0, &[Card::Copper; 20]);
    if landscapes.contains(&Card::Pageant) {
        g.players[0].projects.push(Card::Pageant);
    }
    if kingdom.contains(&Card::WineMerchant) {
        g.create(Card::WineMerchant, Zone::Mat(P0, Mat::Tavern));
    }
    if kingdom.contains(&Card::Catapult) {
        let pile = g.pile_of(Card::Catapult).unwrap();
        while g
            .pile_top(pile)
            .is_some_and(|c| g.card(c) == Card::Catapult)
        {
            let top = g.pile_top(pile).unwrap();
            g.move_card(top, Zone::Trash, crate::game::Pos::Top);
        }
    }
    g.start();
    for &c in played {
        g.turn.actions = 5;
        reask(&mut g);
        play(&mut g, c);
    }
    to_buy(&mut g, 3, 1);
    if villa == Card::Continue {
        buy_landscape(&mut g, villa);
        if purpose(&g) == Purpose::Gain && g.turn().phase == Phase::Buy {
            choose_pile(&mut g, Card::Workshop);
        }
    } else {
        play(&mut g, Card::Crown);
        choose_kinds(&mut g, &[Card::Hammer]);
        choose_pile(&mut g, villa);
    }
    while purpose(&g) == Purpose::Trigger {
        // The return to the Action phase before anything else about the gain.
        let i = trigger_cards(&g).iter().position(|&c| c == villa);
        respond(
            &mut g,
            Response::option(Opt::Trigger(i.unwrap_or(0) as u16)),
        );
    }
    assert_eq!(purpose(&g), Purpose::Gain, "{villa}: {:?}", g.pending());
    assert_eq!(g.turn().phase, Phase::Action, "{villa}");
    g
}

/// The phase changes at once, so what the rest of the effect gains is not gained in the
/// Buy phase.
#[test]
fn returning_to_the_action_phase_takes_effect_in_the_middle_of_an_effect() {
    use Card::*;
    for villa in [Villa, Cavalry, Continue] {
        // At the end of the Buy phase, which is before the second gain.
        let mut g = gaining_after(villa, &[MerchantGuild], &[], &[MerchantGuild]);
        assert_eq!(g.player(P0).coffers, 1, "{villa}");
        choose_pile(&mut g, Copper);
        next_turn(&mut g);
        assert_eq!(g.player(P0).coffers, 1, "{villa}");
        let g = gaining_after(villa, &[WineMerchant], &[], &[]);
        assert!(
            kinds(&g, &g.player(P0).discard).contains(&WineMerchant),
            "{villa}"
        );
        let g = gaining_after(villa, &[Village], &[Pageant], &[]);
        assert_eq!(g.player(P0).coffers, 1, "{villa}");

        // Treasury: a Victory card gained outside the Buy phase doesn't matter.
        let mut g = gaining_after(villa, &[Treasury], &[], &[Treasury]);
        choose_pile(&mut g, Estate);
        while at_turn(&g) {
            assert_eq!(g.turn().player, P0, "{villa}: Treasury not offered");
            end_phase(&mut g);
        }
        assert_eq!(trigger_cards(&g), [Treasury], "{villa}");

        // Rocks: the Silver goes to the hand.
        let mut g = gaining_after(villa, &[Catapult], &[], &[]);
        gain_top(&mut g, Rocks);
        assert!(hand_kinds(&g, P0).contains(&Silver), "{villa}");

        // Peddler costs less only in the Buy phase.
        let g = gaining_after(villa, &[Peddler], &[], &[]);
        assert!(g.in_play(P0).iter().any(|&c| g.is(c, Types::ACTION)));
        assert_eq!(g.cost(Peddler).coins, 8, "{villa}");

        // Tax, Basilica, Colonnade and Defiled Shrine look for gains in the Buy phase.
        for (landscape, played, gained) in [
            (Tax, None, Copper),
            (Basilica, None, Copper),
            (Colonnade, Some(Village), Village),
            (DefiledShrine, None, Curse),
        ] {
            let mut g = gaining_after(villa, &[Village], &[landscape], played.as_slice());
            let had = (g.player(P0).debt, g.player(P0).vp_tokens);
            assert!(g.turn().coins >= 2);
            choose_pile(&mut g, gained);
            assert!(g.count_owned(P0, gained) > 0);
            assert_eq!(
                (g.player(P0).debt, g.player(P0).vp_tokens),
                had,
                "{villa} {landscape}"
            );
        }
    }
}

#[test]
fn crown_played_after_a_return_to_the_action_phase_plays_an_action() {
    use Card::*;
    for villa in [Villa, Cavalry] {
        let mut g = game(&[villa, Crown, KingsCache, SackOfLoot], &[]);
        hand(&mut g, P0, &[KingsCache, Crown, Hammer, Moat]);
        deck(&mut g, P0, &[Copper; 10]);
        g.start();
        to_buy(&mut g, 0, 1);
        play(&mut g, KingsCache);
        choose_kinds(&mut g, &[Crown]);
        choose_kinds(&mut g, &[Hammer]);
        choose_pile(&mut g, villa);
        choose_pile(&mut g, Copper);
        // King's Cache's second Crown.
        assert_eq!(purpose(&g), Purpose::Play, "{villa}");
        assert!(kinds(&g, &candidates(&g)).contains(&Moat), "{villa}");
        assert!(!kinds(&g, &candidates(&g)).contains(&Copper), "{villa}");
    }
    let mut g = game(&[Conclave, Crown], &[Continue]);
    hand(&mut g, P0, &[Crown, Moat, Copper]);
    g.start();
    to_buy(&mut g, 0, 1);
    buy_landscape(&mut g, Continue);
    choose_kinds(&mut g, &[Crown]);
    assert_eq!(kinds(&g, &candidates(&g)), [Moat]);
}

// ---- Way of the Chameleon ----

fn way(g: &mut Game, way: Option<Card>) {
    assert_eq!(purpose(g), Purpose::Way);
    respond(g, Response::option(way.map_or(Opt::No, Opt::Card)));
}

// ---- Trashing ----

fn trashed(g: &Game, card: Card) -> usize {
    kinds(g, g.trash()).iter().filter(|&&c| c == card).count()
}

/// The two Maps are trashed together, before anything that trashing one of them sets off.
#[test]
fn both_treasure_maps_are_trashed_before_sewers_trashes_more() {
    use Card::*;
    for (pile, card) in [
        (Catacombs, Catacombs),
        (Trail, Trail),
        (Cultist, Cultist),
        (Feodum, Feodum),
        (Wizards, Lich),
        (Squire, Squire),
        (HuntingGrounds, HuntingGrounds),
        (Knights, SirVander),
        (JewelledEgg, JewelledEgg),
        (Cemetery, HauntedMirror),
        (Rats, Rats),
    ] {
        let mut g = game(&[TreasureMap, pile], &[Sewers]);
        g.players[0].projects.push(Sewers);
        hand(&mut g, P0, &[TreasureMap, TreasureMap, card, Copper]);
        deck(&mut g, P0, &[Copper; 20]);
        g.start();
        play(&mut g, TreasureMap);
        choose_if_asked(&mut g, TreasureMap);
        // The first Sewers.
        assert_eq!(trashed(&g, TreasureMap), 2, "{card}");
        trigger(&mut g, Sewers);
        if !at_turn(&g) && purpose(&g) == Purpose::Trash {
            choose_kinds(&mut g, &[card]);
        }
        let was_trashed = |e: &Event| matches!(e, Event::Trashed { card: c, .. } if *c == card);
        assert!(g.log().iter().any(was_trashed), "{card}: {:?}", g.pending());
        settle(&mut g);
        let gold = Event::Gained {
            player: P0,
            card: Gold,
            to: Dest::DeckTop,
        };
        assert_eq!(g.log().iter().filter(|&e| *e == gold).count(), 4, "{card}");
    }
}

#[test]
fn both_treasure_maps_are_trashed_before_a_priest_draws() {
    let mut g = game(
        &[Card::TreasureMap, Card::Priest],
        &[Card::WayOfTheChameleon],
    );
    let cards = [
        Card::Priest,
        Card::TreasureMap,
        Card::TreasureMap,
        Card::Estate,
    ];
    hand(&mut g, P0, &cards);
    deck(&mut g, P0, &[Card::Copper; 20]);
    g.start();
    g.turn.actions = 2;
    reask(&mut g);
    play(&mut g, Card::Priest);
    way(&mut g, Some(Card::WayOfTheChameleon));
    choose_kinds(&mut g, &[Card::Estate]);
    let (had, from) = (g.hand(P0).len(), g.log().len());
    play(&mut g, Card::TreasureMap);
    way(&mut g, None);
    choose_if_asked(&mut g, Card::TreasureMap);
    settle(&mut g);
    // Less the two Maps, 2 Cards for each.
    assert_eq!(g.hand(P0).len(), had - 2 + 4);
    let log = &g.log()[from..];
    let last_trash = log.iter().rposition(|e| matches!(e, Event::Trashed { .. }));
    let first_draw = log.iter().position(|e| matches!(e, Event::Drew { .. }));
    assert!(last_trash.unwrap() < first_draw.unwrap(), "{log:?}");
}

// ---- Gaining ----

/// The second may be discarded too, though the first has already moved the card.
#[test]
fn a_second_sleigh_can_react_to_the_same_gain() {
    let mut g = game(&[Card::Sleigh], &[]);
    hand(&mut g, P0, &[Card::Sleigh, Card::Sleigh]);
    g.start();
    to_buy(&mut g, 0, 1);
    buy(&mut g, Card::Copper);
    for left in [1, 0] {
        assert_eq!(trigger_cards(&g), [Card::Sleigh]);
        trigger(&mut g, Card::Sleigh);
        if !at_turn(&g) && purpose(&g) != Purpose::Trigger {
            // Onto the deck, or into the hand.
            respond(&mut g, Response::option(Opt::Mode(1)));
        }
        let sleighs = Event::Discarded {
            player: P0,
            card: Card::Sleigh,
        };
        assert_eq!(g.log().iter().filter(|&e| *e == sleighs).count(), 2 - left);
    }
}

/// The Estates become Actions, which Quarry makes cheaper, after it was played.
#[test]
fn quarry_played_before_inheritance_makes_estates_free() {
    let mut g = game(&[Card::Quarry, Card::Village], &[Card::Inheritance]);
    hand(&mut g, P0, &[Card::Quarry]);
    g.start();
    play(&mut g, Card::Quarry);
    assert_eq!(g.view(P0).cost(Card::Estate).coins, 2);
    to_buy(&mut g, 7, 2);
    buy_landscape(&mut g, Card::Inheritance);
    settle(&mut g);
    assert_eq!(g.turn().coins, 0);
    // What the player sees, and what they pay.
    assert_eq!(g.view(P0).cost(Card::Estate).coins, 0);
    buy(&mut g, Card::Estate);
    assert_eq!(
        g.log()
            .iter()
            .filter(|e| matches!(e, Event::Gained { .. }))
            .count(),
        1
    );
}

/// The Coronet is played as it is gained, while the first Joust is still resolving.
#[test]
fn a_joust_played_by_the_coronet_a_joust_gained_can_gain_a_reward() {
    for by in [Card::Innovation, Card::CityState] {
        let mut g = game(&[Card::Joust, Card::Underling], &[by]);
        if by == Card::Innovation {
            g.players[0].projects.push(by);
        }
        g.players[0].favors = 2;
        let cards = [Card::Joust, Card::Joust, Card::Province, Card::Province];
        hand(&mut g, P0, &cards);
        deck(&mut g, P0, &[Card::Copper; 10]);
        g.start();
        play(&mut g, Card::Joust);
        choose_kinds(&mut g, &[Card::Province]);
        choose_pile(&mut g, Card::Coronet);
        trigger(&mut g, by);
        choose_kinds(&mut g, &[Card::Joust]);
        choose_kinds(&mut g, &[Card::Province]);
        let DecisionKind::Pile { piles, .. } = &g.pending().unwrap().kind else {
            panic!("{by}: no Reward offered: {:?}", g.pending());
        };
        assert_eq!(piles.len(), 5, "{by}");
        choose_pile(&mut g, Card::Courser);
        assert!(hand_kinds(&g, P0).contains(&Card::Courser), "{by}");
    }
}

#[test]
fn tools_can_name_a_card_whose_pile_is_empty() {
    let mut g = game(&[Card::Tools, Card::Village], &[]);
    let village = g.supply_pile(Card::Village).unwrap();
    for c in g.pile(village).cards.clone() {
        g.move_card(c, Zone::Trash, crate::game::Pos::Top);
    }
    hand(&mut g, P0, &[Card::Village, Card::Tools]);
    g.start();
    play(&mut g, Card::Village);
    to_buy(&mut g, 0, 1);
    play(&mut g, Card::Tools);
    respond(&mut g, Response::option(Opt::Card(Card::Village)));
    assert_eq!(purpose(&g), Purpose::Turn);
    assert!(!g.log().iter().any(|e| matches!(e, Event::Gained { .. })));
}

/// Berserker resolved first, with no Action in play, isn't played, though `by` then plays
/// the Trail that Architects' Guild gained.
fn berserker_can_miss(by: Card) {
    let kingdom = [Card::Berserker, Card::Trail, Card::Underling];
    let mut g = game(&kingdom, &[Card::ArchitectsGuild]);
    if by == Card::Innovation {
        g.players[0].projects.push(by);
    }
    g.players[0].favors = 4;
    hand(&mut g, P0, &[Card::Copper]);
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    to_buy(&mut g, 5, 1);
    buy(&mut g, Card::Berserker);
    let offered = trigger_cards(&g);
    assert!(offered.contains(&Card::Berserker), "{by}: only {offered:?}");
    trigger(&mut g, Card::Berserker);
    trigger(&mut g, Card::ArchitectsGuild);
    choose_pile(&mut g, Card::Trail);
    trigger(&mut g, by);
    settle(&mut g);
    let played = |card| Event::Played { player: P0, card };
    assert!(g.log().contains(&played(Card::Trail)));
    assert!(!g.log().contains(&played(Card::Berserker)));
}

#[test]
fn berserker_can_resolve_before_a_gained_trail_is_played() {
    berserker_can_miss(Card::Trail);
}

#[test]
fn berserker_can_resolve_before_innovation_plays_a_gained_action() {
    berserker_can_miss(Card::Innovation);
}

// ---- Villagers and Patron ----

#[test]
fn an_action_phase_with_only_villagers_to_spend_is_not_skipped() {
    use Card::*;
    for by in [
        Lackeys,
        ActingTroupe,
        Exploration,
        Academy,
        Patron,
        SilkMerchant,
        Recruiter,
        Sculptor,
    ] {
        let mut g = match by {
            Exploration | Academy => game(&[Village], &[by]),
            _ => game(&[by], &[]),
        };
        if matches!(by, Exploration | Academy) {
            g.players[0].projects.push(by);
        }
        let first = if by.def().kingdom { by } else { Copper };
        hand(&mut g, P0, &[first, Silver]);
        deck(&mut g, P0, &[Copper; 20]);
        g.start();
        match by {
            Exploration => {}
            Lackeys | SilkMerchant | Academy => {
                to_buy(&mut g, 4, 1);
                buy(&mut g, if by == Academy { Village } else { by });
            }
            _ => {
                play(&mut g, by);
                if by == Recruiter {
                    choose_if_asked(&mut g, Silver);
                } else if by == Sculptor {
                    choose_pile(&mut g, Silver);
                }
            }
        }
        while g.turn().player == P0 {
            end_phase(&mut g);
        }
        assert!(g.player(P0).villagers > 0, "{by}");
        hand(&mut g, P0, &[Copper; 5]);
        next_turn(&mut g);
        let DecisionKind::Turn { phase, moves } = &g.pending().unwrap().kind else {
            panic!("{by}: {:?}", g.pending());
        };
        assert_eq!(*phase, Phase::Action, "{by}");
        assert_eq!(moves[..], [Move::Villager, Move::EndPhase], "{by}");
    }
}

/// Patron counts only in an Action phase, so a Hex received at Night gives nothing.
#[test]
fn a_patron_bad_omens_reveals_gives_coffers_in_an_action_phase() {
    use Card::*;
    for (by, hexed, coffers) in [
        (Leprechaun, P0, 1),
        (Skulk, P1, 1),
        (CursedVillage, P0, 1),
        (Tormentor, P1, 1),
        (Vampire, P1, 0),
        (Werewolf, P1, 0),
    ] {
        let mut g = game(&[by, Patron, Artisan, Village], &[]);
        g.hexes.draw = vec![BadOmens];
        hand(&mut g, P0, &[Village, by, Artisan]);
        deck(&mut g, P0, &[Copper, Patron, Estate, Copper]);
        deck(&mut g, P1, &[Patron, Estate, Copper]);
        g.start();
        // Tormentor needs another card in play.
        play(&mut g, Village);
        match by {
            CursedVillage => {
                play(&mut g, Artisan);
                choose_pile(&mut g, by);
            }
            Vampire | Werewolf => {
                while g.turn().phase != Phase::Night {
                    end_phase(&mut g);
                }
                play(&mut g, by);
            }
            _ => play(&mut g, by),
        }
        let received = Event::Received {
            player: hexed,
            card: BadOmens,
        };
        assert!(g.log().contains(&received), "{by}");
        assert_eq!(g.player(hexed).coffers, coffers, "{by}");
    }
}

// ---- River Shrine ----

/// P0 has played a River Shrine and is asked, at the start of Clean-up, what to gain.
fn river_shrine_gain(kingdom: &[Card], landscapes: &[Card], cards: &[Card], top: &[Card]) -> Game {
    let mut config = GameConfig {
        colonies: Some(false),
        shelters: Some(false),
        landscapes: landscapes.to_vec(),
        ..GameConfig::new(2, vec![Card::RiverShrine], 7)
    };
    for &c in kingdom {
        if landscapes.contains(&Card::WayOfTheMouse) && c == Card::Vassal {
            config.setup_choices.insert(Card::WayOfTheMouse, vec![c]);
        } else {
            config.kingdom.push(c);
        }
    }
    let mut g = setup_with(config);
    if landscapes.contains(&Card::Innovation) {
        g.players[0].projects.push(Card::Innovation);
    }
    g.players[0].favors = 2;
    let mut hand_cards = vec![Card::RiverShrine];
    hand_cards.extend(cards);
    hand(&mut g, P0, &hand_cards);
    let mut deck_cards = top.to_vec();
    deck_cards.extend([Card::Copper; 10]);
    deck(&mut g, P0, &deck_cards);
    g.start();
    play(&mut g, Card::RiverShrine);
    settle(&mut g);
    if landscapes.contains(&Card::Rush) {
        to_buy(&mut g, 2, 1);
        buy_landscape(&mut g, Card::Rush);
    }
    end_phases(&mut g);
    assert_eq!(
        (g.turn().phase, purpose(&g)),
        (Phase::Cleanup, Purpose::Gain)
    );
    g
}

/// The second River Shrine, just played in that window, gains a card in it too.
fn second_shrine_gains_now(mut g: Game, what: &str) {
    for _ in 0..20 {
        if purpose(&g) == Purpose::Gain {
            break;
        }
        assert!(!at_turn(&g), "{what}: no gain this Clean-up");
        let r = match &g.pending().unwrap().kind {
            DecisionKind::Cards {
                min, candidates, ..
            } => Response::Cards(candidates[..*min].to_vec()),
            DecisionKind::Choose { options, .. } if options.contains(&Opt::No) => {
                Response::option(Opt::No)
            }
            k => panic!("{what}: {k:?}"),
        };
        respond(&mut g, r);
    }
    let shrines = Event::Played {
        player: P0,
        card: Card::RiverShrine,
    };
    assert_eq!(
        g.log().iter().filter(|&e| *e == shrines).count(),
        2,
        "{what}"
    );
    assert_eq!(
        (g.turn().player, g.turn().phase),
        (P0, Phase::Cleanup),
        "{what}"
    );
    choose_pile(&mut g, Card::Silver);
    settle(&mut g);
    assert_eq!(g.count_owned(P0, Card::Silver), 1, "{what}");
    // Nothing is left for the next turn.
    g.players[0].hand.clear();
    assert_eq!(g.turn().player, P1, "{what}");
    assert!(!g.lasting().iter().any(|l| l.card == Card::RiverShrine));
}

/// A River Shrine the first one's gain leads to is played at the start of the same Clean-
/// up.
#[test]
fn a_river_shrine_played_at_the_start_of_clean_up_gains_at_once() {
    use Card::*;
    let mut g = river_shrine_gain(&[], &[Rush], &[], &[]);
    choose_pile(&mut g, RiverShrine);
    second_shrine_gains_now(g, "Rush");

    let mut g = river_shrine_gain(&[Gondola], &[], &[RiverShrine], &[]);
    choose_pile(&mut g, Gondola);
    trigger(&mut g, Gondola);
    if purpose(&g) == Purpose::Play {
        choose_kinds(&mut g, &[RiverShrine]);
    }
    second_shrine_gains_now(g, "Gondola");

    for by in [CityState, Innovation] {
        let mut g = river_shrine_gain(&[Underling], &[by], &[], &[]);
        choose_pile(&mut g, RiverShrine);
        trigger(&mut g, by);
        second_shrine_gains_now(g, by.name());
    }
}

/// A Reaction played as the Mouse's Vassal, or a gained card Innovation plays, plays the
/// second. Trail doesn't react in Clean-up, and Imp, Conclave and Shop can't play a copy
/// of a card in play.
#[test]
fn a_river_shrine_another_card_plays_in_clean_up_gains_at_once() {
    use Card::*;
    for (reaction, gained) in [
        (Sheepdog, Copper),
        (Falconer, RiverShrine),
        (Stowaway, Stowaway),
        (Pirate, Copper),
        (Mapmaker, Estate),
    ] {
        let kingdom = [reaction, Vassal];
        let mut g = river_shrine_gain(&kingdom, &[WayOfTheMouse], &[reaction], &[RiverShrine]);
        choose_pile(&mut g, gained);
        trigger(&mut g, reaction);
        way(&mut g, Some(WayOfTheMouse));
        yes(&mut g);
        way(&mut g, None);
        second_shrine_gains_now(g, reaction.name());
    }
    for by in [Vassal, RoyalGalley, Courier, Herald] {
        let (in_hand, top): (&[Card], &[Card]) = match by {
            Vassal | Courier => (&[], &[RiverShrine]),
            Herald => (&[], &[Copper, RiverShrine]),
            _ => (&[RiverShrine], &[]),
        };
        let mut g = river_shrine_gain(&[by], &[Innovation], in_hand, top);
        choose_pile(&mut g, by);
        trigger(&mut g, Innovation);
        if g.turn().played_count(P0, RiverShrine) < 2 {
            match g.pending().unwrap().kind {
                DecisionKind::Cards { .. } => choose_kinds(&mut g, &[RiverShrine]),
                _ => yes(&mut g),
            }
        }
        second_shrine_gains_now(g, by.name());
    }
}

// ---- The rest ----

#[test]
fn survivors_can_put_back_the_only_card_of_the_deck() {
    for looter in [Card::Marauder, Card::Cultist, Card::DeathCart] {
        let mut g = game(&[looter], &[]);
        hand(&mut g, P0, &[Card::Survivors]);
        deck(&mut g, P0, &[Card::Gold]);
        discard(&mut g, P0, &[]);
        g.start();
        play(&mut g, Card::Survivors);
        respond(&mut g, Response::option(Opt::Mode(1)));
        settle(&mut g);
        assert_eq!(deck_kinds(&g, P0), [Card::Gold], "{looter}");
        assert!(g.player(P0).discard.is_empty(), "{looter}");
    }
}

#[test]
fn only_the_first_of_a_chain_of_crowns_has_a_good_harvest() {
    let mut g = game(&[Card::Crown], &[Card::GoodHarvest]);
    g.prophecy = Some((Card::GoodHarvest, 0));
    let cards = [Card::Crown, Card::Crown, Card::Crown, Card::Copper];
    hand(&mut g, P0, &cards);
    g.start();
    to_buy(&mut g, 0, 1);
    play(&mut g, Card::Crown);
    choose_kinds(&mut g, &[Card::Crown]);
    choose_kinds(&mut g, &[Card::Crown]);
    choose_kinds(&mut g, &[Card::Copper]);
    settle(&mut g);
    // Crown 5 times and Copper twice: one bonus for each name, and $1 for each Copper.
    assert_eq!(g.turn().played_count(P0, Card::Crown), 5);
    assert_eq!((g.turn().coins, g.turn().buys), (2 + 2, 1 + 2));
}

#[test]
fn the_game_goes_on_after_divine_wind_with_capitalism() {
    let mut g = game(&[Card::TeaHouse], &[Card::DivineWind, Card::Capitalism]);
    g.prophecy = Some((Card::DivineWind, 1));
    g.players[0].projects.push(Card::Capitalism);
    hand(&mut g, P0, &[Card::TeaHouse]);
    deck(&mut g, P0, &[Card::Copper; 10]);
    g.start();
    play(&mut g, Card::TeaHouse);
    assert!(g.prophecy_active(Card::DivineWind));
    for p in [P1, P0, P1] {
        next_turn(&mut g);
        settle(&mut g);
        assert!(g.outcome().is_none());
        assert_eq!(g.turn().player, p);
    }
}

/// Has P0, whose turn it is, take an extra turn after this one with `by`.
fn ask_extra_turn(g: &mut Game, by: Card) {
    match by {
        Card::Outpost | Card::Voyage => {
            g.create(by, Zone::Hand(P0));
            play_out_of_turn(g, P0, by);
        }
        Card::Mission | Card::Journey => {
            to_buy(g, 4, 1);
            buy_landscape(g, by);
        }
        _ => g.players[0].favors = 5,
    }
}

/// P0's own extra turn is up first and fails as a third in a row. The turn P1 then takes
/// doesn't make room for it.
#[test]
fn another_players_extra_turn_does_not_allow_a_third_turn_in_a_row() {
    for by in [Card::Mission, Card::Voyage, Card::Outpost] {
        let mut g = game(&[Card::Outpost, Card::Odysseys], &[Card::Mission]);
        for p in [P0, P1] {
            hand(&mut g, p, &[Card::Copper; 5]);
            deck(&mut g, p, &[Card::Copper; 30]);
        }
        g.start();
        ask_extra_turn(&mut g, by);
        if g.turn().extra.is_none() {
            next_turn(&mut g);
        }
        assert_eq!((g.turn().player, g.turn().extra), (P0, Some(by)));
        g.create(Card::Outpost, Zone::Hand(P1));
        play_out_of_turn(&mut g, P1, Card::Outpost);
        ask_extra_turn(&mut g, by);
        if g.turn().player == P0 {
            next_turn(&mut g);
        }
        assert_eq!(
            (g.turn().player, g.turn().extra),
            (P1, Some(Card::Outpost)),
            "{by}"
        );
        assert!(g.log().contains(&Event::ExtraTurnLost {
            player: P0,
            source: by
        }));
        next_turn(&mut g);
        assert_eq!((g.turn().player, g.turn().extra), (P1, None), "{by}");
    }
}

/// The limit holds when the game has ended and the Fleet turns come next.
#[test]
fn no_third_turn_in_a_row_before_the_fleet_turns() {
    for by in [
        Card::Mission,
        Card::Outpost,
        Card::Voyage,
        Card::IslandFolk,
        Card::Journey,
    ] {
        let landscapes: &[Card] = match by {
            Card::Outpost | Card::Voyage => &[Card::Fleet],
            _ => &[Card::Fleet, by],
        };
        let kingdom = [Card::Outpost, Card::Odysseys, Card::Underling];
        let mut g = game(&kingdom, landscapes);
        for p in [P0, P1] {
            g.players[p.index()].projects.push(Card::Fleet);
            hand(&mut g, p, &[Card::Copper; 5]);
            deck(&mut g, p, &[Card::Copper; 30]);
        }
        g.start();
        // Ends the turn, using Island Folk if offered.
        let end = |g: &mut Game| {
            let turns = |g: &Game| {
                let starts = |e: &&Event| matches!(e, Event::TurnStart { .. });
                g.log().iter().filter(starts).count()
            };
            let n = turns(g);
            while turns(g) == n {
                if at_turn(g) {
                    end_phase(g);
                } else {
                    trigger(g, by);
                }
            }
        };
        ask_extra_turn(&mut g, by);
        if g.turn().extra.is_none() {
            end(&mut g);
        }
        assert_eq!((g.turn().player, g.turn().extra), (P0, Some(by)));
        let provinces = g.supply_pile(Card::Province).unwrap();
        for c in g.pile(provinces).cards.clone() {
            g.move_card(c, Zone::Trash, crate::game::Pos::Top);
        }
        ask_extra_turn(&mut g, by);
        if g.turn().player == P0 {
            end(&mut g);
        }
        // The Fleet round: P1's turn, then P0's.
        assert_eq!((g.turn().player, g.turn().extra), (P1, None), "{by}");
        end(&mut g);
        assert_eq!((g.turn().player, g.turn().extra), (P0, None), "{by}");
    }
}

/// The phase changes between the two cards overpaying for Stonemason gains.
#[test]
fn villa_gained_by_overpaying_returns_to_the_action_phase_before_the_next_gain() {
    use Card::*;
    for villa in [Villa, Cavalry] {
        let mut g = game(&[Stonemason, villa, Smithy], &[]);
        hand(&mut g, P0, &[Smithy, Smithy]);
        deck(&mut g, P0, &[Copper; 10]);
        g.start();
        // An Action and a Smithy are left, so the Action phase returned to doesn't pass.
        g.turn.actions = 2;
        reask(&mut g);
        play(&mut g, Smithy);
        to_buy(&mut g, 6, 1);
        buy(&mut g, Stonemason);
        respond(&mut g, Response::Number(4));
        assert_eq!((g.turn().phase, purpose(&g)), (Phase::Buy, Purpose::Gain));
        choose_pile(&mut g, villa);
        // The second card is still to be gained, and not in a Buy phase.
        assert_eq!(purpose(&g), Purpose::Gain, "{villa}: {:?}", g.pending());
        assert_eq!(g.turn().phase, Phase::Action, "{villa}");
        choose_pile(&mut g, Smithy);
        settle(&mut g);
        assert_eq!(g.turn().phase, Phase::Action, "{villa}");
    }
}

/// The Villagers can be spent with no Action to play, for Action plays to use as Buys.
#[test]
fn villagers_are_buys_with_flourishing_trade_and_no_action_to_play() {
    let mut g = game(&[Card::Patron], &[Card::FlourishingTrade]);
    g.prophecy = Some((Card::FlourishingTrade, 0));
    g.players[0].villagers = 1;
    hand(&mut g, P0, &[Card::Copper; 5]);
    g.start();
    assert_eq!(g.turn().phase, Phase::Action);
    respond(&mut g, Response::Move(Move::Villager));
    assert_eq!(g.turn().actions, 2);
    while g.turn().phase == Phase::Action {
        end_phase(&mut g);
    }
    // A Buy and two Action plays.
    let coppers = g.count_owned(P0, Card::Copper);
    for n in 1..=3 {
        buy(&mut g, Card::Copper);
        assert_eq!(g.count_owned(P0, Card::Copper), coppers + n);
    }
    assert_eq!(g.turn().player, P1);
}

/// It looks at what the Action gave when it resolves: Inspiring, resolved first, plays a
/// Courier that plays the Silver a Merchant gives +$1 for.
#[test]
fn harbor_village_counts_coins_an_ability_resolved_before_it_made_the_action_give() {
    use Card::*;
    for (first, coins) in [(Inspiring, 1 + 2 + 1 + 1), (HarborVillage, 1 + 2 + 1)] {
        let mut config = GameConfig::new(2, vec![HarborVillage, Merchant, Courier], 7);
        config.landscapes = vec![Inspiring];
        config.setup_choices.insert(Inspiring, vec![Merchant]);
        let mut g = setup_with(config);
        hand(&mut g, P0, &[HarborVillage, Merchant, Courier]);
        deck(&mut g, P0, &[Copper, Copper, Silver, Copper]);
        discard(&mut g, P0, &[]);
        g.start();
        play(&mut g, HarborVillage);
        play(&mut g, Merchant);
        trigger(&mut g, first);
        if first == HarborVillage {
            trigger(&mut g, Inspiring);
        }
        if g.turn().played_count(P0, Courier) == 0 {
            choose_kinds(&mut g, &[Courier]);
        }
        // Courier discards the Silver and plays it.
        if g.turn().played_count(P0, Silver) == 0 {
            match g.pending().unwrap().kind {
                DecisionKind::Cards { .. } => choose_kinds(&mut g, &[Silver]),
                _ => yes(&mut g),
            }
        }
        settle(&mut g);
        assert_eq!(g.turn().coins, coins, "{first} first");
    }
}

/// A Sleigh that reacted stops moving in the discard pile, so the other can't fetch it.
#[test]
fn two_sleighs_do_not_put_each_other_into_the_hand_forever() {
    let mut g = game(&[Card::Sleigh], &[]);
    let reacting = hand(&mut g, P0, &[Card::Sleigh])[0];
    g.start();
    let pile = g.supply_pile(Card::Sleigh).unwrap();
    let gained = g.pile_top(pile).unwrap();
    to_buy(&mut g, 2, 1);
    buy(&mut g, Card::Sleigh);
    trigger(&mut g, Card::Sleigh);
    respond(&mut g, Response::option(Opt::Mode(0)));
    assert_eq!(g.zone(gained), Zone::Hand(P0));
    assert_eq!(g.zone(reacting), Zone::Discard(P0));
    // The gained one can react to its own gain, from the hand, but moves nothing.
    trigger(&mut g, Card::Sleigh);
    assert_eq!(g.zone(gained), Zone::Discard(P0));
    assert_eq!(g.zone(reacting), Zone::Discard(P0));
    assert!(at_turn(&g), "asked again: {:?}", g.pending());
}

/// The +1 Action is no one's, as on any other player's turn.
#[test]
fn conspirator_played_third_on_another_players_turn_draws() {
    for before in [1, 2, 3] {
        let mut g = game(&[Card::Conspirator, Card::Moat], &[]);
        let mut cards = vec![Card::Festival; before];
        cards.push(Card::Conspirator);
        hand(&mut g, P0, &[Card::Copper; 5]);
        hand(&mut g, P1, &cards);
        deck(&mut g, P1, &[Card::Copper; 5]);
        g.start();
        let actions = g.turn().actions;
        for card in cards {
            play_out_of_turn(&mut g, P1, card);
        }
        assert_eq!(g.hand(P1).len(), usize::from(before >= 2), "after {before}");
        assert_eq!((g.turn().player, g.turn().actions), (P0, actions));
    }
}
