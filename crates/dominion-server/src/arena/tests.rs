use super::*;
use crate::house::Offer;
use dominion_protocol::lobby::{MatchRequest, NewTable, SeatEdit, SeatKind};
use std::collections::HashSet;

pub(super) fn player(arena: &Arena, name: &str) -> Ident {
    let user = arena
        .db
        .add_user(name, &Login::Password(String::new()), 0)
        .unwrap();
    Ident {
        user: user.id,
        agent: false,
    }
}

fn with_runner() -> Arc<Arena> {
    runner_with(Settings {
        agent_seats_per_day: 2,
        ..Default::default()
    })
}

fn runner_with(settings: Settings) -> Arc<Arena> {
    let arena = Arena::open(Default::default(), settings).unwrap();
    let (send, _rx) = tokio::sync::mpsc::unbounded_channel();
    let offer = Offer {
        name: "Agent".into(),
        ..Default::default()
    };
    arena.runner_connected(vec![offer], send);
    arena
}

fn limited_runner() -> Arc<Arena> {
    runner_with(Settings {
        agent_limits: vec![AgentLimit {
            player: "Ada".into(),
            games_at_once: 1,
        }],
        ..Default::default()
    })
}

#[test]
fn attaching_a_model_to_an_agent_game_still_counts_as_one_game() {
    let arena = limited_runner();
    let ada = player(&arena, "Ada");
    let table = arena
        .new_table(
            &ada,
            &NewTable {
                seats: Some(vec![SeatEdit::Agent("Agent".into())]),
                ..Default::default()
            },
        )
        .unwrap();
    let game = arena.ready(&ada, &table.id, true).unwrap().game.unwrap();
    let own = arena.hub.owned_in(&game, &ada.user).pop().unwrap();
    arena
        .attach_model(&ada, &game, own.seat.0, "Agent", Default::default())
        .unwrap();
    assert_eq!(
        arena.hub.agent_games_of(&HashSet::from([ada.user.clone()])),
        1
    );
    assert!(matches!(
        arena.reserve(&ada.user, 1),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn reopening_an_agent_game_respects_the_accounts_limit() {
    let arena = limited_runner();
    let ada = player(&arena, "Ada");
    let request = crate::hub::NewGame {
        players: 2,
        agents: vec![None, Some("Agent".into())],
        turn_limit: Some(2),
        seed: Some(5),
        ..Default::default()
    };
    let create = || {
        let made = arena.create_game(Some(&ada), &request).unwrap();
        arena
            .hub
            .claim(&made.game_id, &made.seats[0].token)
            .unwrap()
    };
    let first = create();
    let agent = crate::hub::Seat {
        seat: dominion_engine::PlayerId(1),
        ..first.clone()
    };
    arena.hub.steps(&first, "next").unwrap();
    arena.hub.steps(&agent, "next").unwrap();
    assert!(!arena.hub.seat_view(&first, None).unwrap().view.game.running);
    let second = create();
    assert!(matches!(
        arena.hub.undo(&first, None),
        Err(HubError::Conflict(_))
    ));
    assert!(!arena.hub.seat_view(&first, None).unwrap().view.game.running);
    arena.hub.resign(&second, "resigned").unwrap();
    assert!(arena.hub.undo(&first, None).unwrap());
}

#[test]
fn pending_seats_count_towards_the_daily_limit_until_released() {
    let arena = with_runner();
    let ada = player(&arena, "Ada");
    let left = || arena.lobby(Some(&ada)).house.left.unwrap();
    let first = arena.reserve(&ada.user, 1).unwrap();
    assert!(matches!(
        arena.reserve(&ada.user, 2),
        Err(Error::TooMany(..))
    ));
    assert_eq!(left(), 1);
    let second = arena.reserve(&ada.user, 1).unwrap();
    second.keep();
    assert_eq!(left(), 0);
    drop(first);
    assert_eq!(left(), 1);
    arena.reserve(&ada.user, 1).unwrap().keep();
    assert!(matches!(
        arena.reserve(&ada.user, 1),
        Err(Error::TooMany(..))
    ));
}

#[test]
fn a_departing_spectators_agent_plays_out_only_the_current_game() {
    let arena = with_runner();
    let host = player(&arena, "Ada");
    let bo = player(&arena, "Bo");
    let id = arena.new_table(&host, &NewTable::default()).unwrap().id;
    arena.spectate_table(&bo, &id).unwrap();
    arena
        .set_table_seat(&bo, &id, 1, &SeatEdit::Agent("Agent".into()))
        .unwrap();
    let game = arena.ready(&host, &id, true).unwrap().game.unwrap();
    arena.leave_table(&bo);
    let seat = arena.hub.owned_in(&game, &host.user).pop().unwrap();
    assert!(arena.hub.meta(&game).unwrap().agents.contains(&true));
    arena.hub.resign(&seat, "resigned").unwrap();
    assert!(arena.ready(&host, &id, true).unwrap().game.is_none());
    assert_eq!(arena.table(&id).unwrap().seats[1].kind, SeatKind::Open);
    assert_eq!(arena.lobby(Some(&bo)).house.left, Some(1));
}

#[test]
fn removing_a_player_also_removes_their_agent() {
    let arena = with_runner();
    let host = player(&arena, "Ada");
    let bo = player(&arena, "Bo");
    let new = NewTable {
        seats: Some(vec![SeatEdit::Open, SeatEdit::Open]),
        ..NewTable::default()
    };
    let id = arena.new_table(&host, &new).unwrap().id;
    let agent = SeatEdit::Agent("Agent".into());
    for bulk in [false, true] {
        arena.join_table(&bo, &id, Some(1)).unwrap();
        arena.set_table_seat(&bo, &id, 2, &agent).unwrap();
        let table = if bulk {
            let seats = [
                SeatEdit::Player("Ada".into()),
                SeatEdit::Open,
                agent.clone(),
            ];
            arena.set_seats(&host, &id, &seats).unwrap()
        } else {
            arena.remove_player(&host, &id, &bo.user).unwrap()
        };
        assert_eq!(table.seats[2].kind, SeatKind::Open);
        assert!(arena.lobby(Some(&bo)).table.is_none());
    }
}

#[test]
fn a_player_cannot_also_match_while_their_table_is_starting() {
    let arena = Arena::open(Default::default(), Settings::default()).unwrap();
    let host = player(&arena, "Ada");
    let bo = player(&arena, "Bo");
    let cy = player(&arena, "Cy");
    arena.search(&cy, &MatchRequest::default()).unwrap();
    let id = arena.new_table(&host, &NewTable::default()).unwrap().id;
    arena.join_table(&bo, &id, None).unwrap();
    arena.ready(&bo, &id, true).unwrap();
    let _check = arena.check_starts(&bo, {
        let arena = arena.clone();
        let bo = bo.clone();
        Arc::new(move |_, _| {
            assert!(matches!(
                arena.search(&bo, &MatchRequest::default()),
                Err(Error::Conflict(_))
            ));
            Ok(())
        })
    });
    let game = arena.ready(&host, &id, true).unwrap().game.unwrap();
    let games = arena.hub.seats_of(&bo.user, Duration::ZERO);
    assert_eq!(games.len(), 1);
    assert_eq!(games[0].game_id, game);
    assert!(arena.queue_status(&bo).is_none());
}
