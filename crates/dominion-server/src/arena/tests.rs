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
    arena.leave_table(&bo).unwrap();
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

#[cfg(unix)]
#[test]
fn a_table_waits_for_its_games_end_to_be_durable() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = Hub::open(dir.path(), Duration::from_secs(3600)).unwrap();
    let arena = Arena::open(Arc::new(hub), Settings::default()).unwrap();
    let host = player(&arena, "Ada");
    let bo = player(&arena, "Bo");
    let id = arena.new_table(&host, &NewTable::default()).unwrap().id;
    arena.join_table(&bo, &id, None).unwrap();
    arena.ready(&bo, &id, true).unwrap();
    let game = arena.ready(&host, &id, true).unwrap().game.unwrap();
    let seat = arena.hub.owned_in(&game, &host.user).pop().unwrap();
    let store = arena.hub.store().unwrap();
    store
        .fail_syncs
        .store(2, std::sync::atomic::Ordering::SeqCst);
    assert!(matches!(
        arena.hub.resign(&seat, "resigned"),
        Err(HubError::Indeterminate(_))
    ));
    arena.release_expired_tables();
    assert_eq!(arena.table(&id).unwrap().game.as_ref(), Some(&game));
    arena.hub.retry_snapshots();
    let table = arena.table(&id).unwrap();
    assert_eq!((table.game, table.last_game), (None, Some(game)));
}

#[test]
fn expiring_an_idle_game_releases_its_table() {
    let settings = Settings {
        keep_idle: Duration::ZERO,
        ..Default::default()
    };
    let arena = Arena::open(Default::default(), settings).unwrap();
    let host = player(&arena, "Ada");
    let bo = player(&arena, "Bo");
    let id = arena.new_table(&host, &NewTable::default()).unwrap().id;
    arena.join_table(&bo, &id, None).unwrap();
    arena.ready(&bo, &id, true).unwrap();
    let game = arena.ready(&host, &id, true).unwrap().game.unwrap();
    arena.sweep();
    assert!(!arena.hub.holds_table(&game));
    assert!(arena.table(&id).unwrap().game.is_none());
    arena.ready(&host, &id, true).unwrap();
    let next = arena.ready(&bo, &id, true).unwrap().game.unwrap();
    assert_ne!(next, game);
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

#[test]
fn provisional_ratings_follow_ranked_players_before_paging_in_each_pool() {
    use dominion_protocol::lobby::LeaderboardQuery;

    let arena = Arena::open(Default::default(), Settings::default()).unwrap();
    let ada = player(&arena, "Ada");
    let bo = player(&arena, "Bo");
    let cy = player(&arena, "Cy");
    for pool in [Pool::Wide, Pool::BasePlusFive] {
        for (id, rating, games, deviation) in [
            (&ada.user, 2000., 4, 100.),
            (&bo.user, 1900., 20, 151.),
            (&cy.user, 1500., 5, 150.),
        ] {
            let standing = db::Standing {
                rating: crate::rating::Rating {
                    rating,
                    deviation,
                    ..Default::default()
                },
                games,
                ..Default::default()
            };
            arena
                .db
                .transaction(|tx| db::set_rating(tx, id, &pool.slug(), &standing))
                .unwrap();
        }
        for (offset, expected, provisional) in [(0, "Cy", false), (1, "Ada", true), (2, "Bo", true)]
        {
            let board = arena
                .leaderboard(&LeaderboardQuery {
                    pool,
                    offset,
                    limit: Some(1),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(board.players.len(), 1);
            let row = &board.players[0];
            assert_eq!(
                (row.user.name.as_str(), row.provisional),
                (expected, provisional)
            );
        }
    }
}
