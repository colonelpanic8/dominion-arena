use super::*;
use crate::position::PlayerZones;
use crate::stage::{Stage, StageError, StagedPlayer};

fn config(kingdom: &[Card]) -> GameConfig {
    GameConfig {
        colonies: Some(false),
        shelters: Some(false),
        ..GameConfig::new(2, kingdom.to_vec(), 7)
    }
}

fn having(zones: PlayerZones) -> StagedPlayer {
    StagedPlayer {
        zones: Some(zones),
        ..StagedPlayer::default()
    }
}

fn left(g: &Game, card: Card) -> usize {
    g.pile(g.pile_of(card).unwrap()).cards.len()
}

#[test]
fn staged_cards_come_from_their_piles_beyond_what_players_start_with() {
    let mut stage = Stage::new(config(&[Card::Smithy, Card::Encampment]));
    stage.players = vec![having(PlayerZones {
        hand: vec![Card::Smithy, Card::Smithy, Card::Encampment, Card::Estate],
        deck: vec![Card::Gold, Card::Copper],
        ..PlayerZones::default()
    })];
    stage.trash = vec![Card::Smithy];
    stage.piles.insert(Card::Province, 1);
    let g = Game::staged(stage).unwrap();
    check_zones(&g);
    assert_eq!(left(&g, Card::Smithy), 7);
    assert_eq!(left(&g, Card::Gold), 29);
    assert_eq!(left(&g, Card::Estate), 8);
    assert_eq!(left(&g, Card::Copper), 46);
    assert_eq!(left(&g, Card::Province), 1);
    assert_eq!(left(&g, Card::Encampment), 9);
    assert_eq!(g.names_in(Zone::Deck(P0)), [Card::Gold, Card::Copper]);
    assert_eq!(g.player(P1).hand.len(), 5);
}

#[test]
fn a_card_with_no_pile_in_the_game_is_refused() {
    let mut stage = Stage::new(config(&[Card::Smithy]));
    stage.trash = vec![Card::Horse];
    assert!(matches!(
        Game::staged(stage),
        Err(StageError::NotInGame(Card::Horse))
    ));
}

#[test]
fn setup_holders_keep_their_cards_once() {
    let mut mouse = config(&[Card::BlackMarket, Card::Smithy]);
    mouse.landscapes = vec![Card::WayOfTheMouse];
    let dealt = crate::setup::build(mouse.clone()).unwrap();
    let g = Game::staged(Stage::new(mouse)).unwrap();
    check_zones(&g);
    let sizes = |g: &Game| -> Vec<usize> { g.piles().iter().map(|p| p.cards.len()).collect() };
    assert_eq!(sizes(&g), sizes(&dealt));
}

/// Random kingdoms staged as dealt play on with every invariant kept.
#[test]
fn staged_games_play_on() {
    for seed in 0..fuzz_seeds(60) {
        let g = Game::staged(Stage::new(GameConfig::random(
            2 + (seed % 3) as u8,
            IMPLEMENTED,
            seed,
        )))
        .unwrap();
        check_zones(&g);
        drive_randomly(g, seed);
    }
}
