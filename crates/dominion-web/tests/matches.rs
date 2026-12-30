//! What a table's match says of itself, and how its table is listed while it runs.

use dominion_protocol::lobby::{Lobby, SeatKind, TableInfo, TableSeat, TableSpec, UserRef};
use dominion_protocol::matches::{
    MatchGameInfo, MatchSettings, MatchStage, MatchSummary, MatchView,
};
use dominion_web::lobby::rules::{TableStatus, waiting_for};
use dominion_web::lobby::tables::listing;
use dominion_web::matches::{by_kingdom, standing};

fn user(name: &str) -> UserRef {
    serde_json::from_value(serde_json::json!({ "name": name, "kind": "registered" })).unwrap()
}

fn played() -> MatchSummary {
    MatchSummary {
        id: "m1".into(),
        table: "t1".into(),
        host: "Ada".into(),
        players: vec![user("Ada"), user("Bo")],
        settings: MatchSettings::default(),
        stage: MatchStage::Playing,
        score: [1.5, 1.5],
        counted: 3,
        number: 4,
        game: None,
        winner: None,
        conceded: None,
        next_at: None,
        waiting: None,
        started: 0,
        ended: None,
        now: 0,
    }
}

fn table(match_played: Option<MatchSummary>) -> TableInfo {
    let seat = |name: &str| TableSeat {
        kind: SeatKind::Player,
        user: Some(user(name)),
        ..TableSeat::default()
    };
    TableInfo {
        id: "t1".into(),
        host: "Ada".into(),
        spec: TableSpec {
            match_settings: Some(MatchSettings::default()),
            ..TableSpec::default()
        },
        pool: None,
        missing: vec![],
        seats: vec![seat("Ada"), seat("Bo")],
        spectators: vec![],
        host_ready: false,
        game: None,
        last_game: Some("g3".into()),
        match_played,
    }
}

#[test]
fn a_match_says_where_it_stands_and_who_won() {
    let names = ["Ada".to_string(), "Bo".to_string()];
    let said = |m: MatchSummary| standing(&m, &names);
    assert_eq!(said(played()), "Game 4 of 6");
    let over = |winner, conceded| MatchSummary {
        stage: MatchStage::Finished,
        winner,
        conceded,
        ..played()
    };
    assert_eq!(said(over(Some(1), None)), "Bo won the match");
    assert_eq!(said(over(Some(1), Some(0))), "Ada conceded, Bo won");
    assert_eq!(said(over(None, None)), "The match is a draw");
}

#[test]
fn between_its_games_a_matchs_table_is_running_and_waits_for_nobody_to_be_ready() {
    let lobby = |t: TableInfo| Lobby {
        card_pools: Default::default(),
        version: 1,
        you: None,
        online: 0,
        searching: Default::default(),
        tables: vec![t],
        table: None,
        queue: None,
        games: vec![],
        house: Default::default(),
        bots: vec![],
        official: vec![],
    };
    let line = |t: TableInfo| listing(&lobby(t), &[], &|_| false).remove(0);
    let running = table(Some(played()));
    assert_eq!(waiting_for(&running, "Ada"), None);
    let shown = line(running);
    assert_eq!(shown.status, TableStatus::Running);
    assert!(
        shown.note.starts_with("Match 1½–1½, game 4 of 6 · "),
        "{}",
        shown.note
    );
    let open = table(None);
    assert_eq!(
        waiting_for(&open, "Ada").unwrap(),
        "The match starts when everyone is ready."
    );
    assert!(line(open).note.starts_with("Match of 6 games · "));
}

#[test]
fn a_kingdom_played_twice_is_one_group_even_before_its_second_game() {
    let game = |number| MatchGameInfo {
        number,
        game: format!("g{number}"),
        first: 0,
        kingdom: vec![],
        landscapes: vec![],
        started: 0,
        result: None,
    };
    let view = MatchView {
        summary: played(),
        games: (1..=3).map(game).collect(),
    };
    let sizes = |mirrored| {
        (by_kingdom(&view.games, mirrored).iter())
            .map(Vec::len)
            .collect::<Vec<_>>()
    };
    assert_eq!(sizes(true), [2, 1]);
    assert_eq!(sizes(false), [1, 1, 1]);
}
