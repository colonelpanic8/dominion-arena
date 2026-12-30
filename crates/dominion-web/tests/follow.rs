//! Following two players: which game is theirs, and the score of those played in a row.

use dominion_protocol::api::GameSummary;
use dominion_protocol::lobby::{PastGame, Source};
use dominion_web::follow::{Pair, Run, next_game};
use serde_json::json;

fn pair() -> Pair {
    ["Ann", "Bo"].map(String::from)
}

fn running(id: &str, users: &[&str], started: u64) -> GameSummary {
    let users: Vec<_> = (users.iter())
        .map(|n| json!({"name": n, "kind": "registered"}))
        .collect();
    serde_json::from_value(json!({
        "game_id": id, "names": ["x", "y"], "running": true, "deciding": 0,
        "kingdom": [], "watchable": true, "users": users, "started": started,
    }))
    .unwrap()
}

fn past(id: &str, seats: [(&str, i32, u32); 2], started: u64, ended: u64) -> PastGame {
    let players: Vec<_> = (seats.iter().enumerate())
        .map(|(i, (name, vp, rank))| {
            json!({"seat": i, "name": name, "account": name, "playedBy": {"kind": "person"},
                   "vp": vp, "rank": rank, "turns": 12})
        })
        .collect();
    serde_json::from_value(json!({
        "id": id, "venue": "arena", "started": started, "ended": ended, "rated": true,
        "reason": "provinces-gone", "kingdom": [], "landscapes": [], "players": players,
    }))
    .unwrap()
}

#[test]
fn the_pairs_newest_watchable_game_is_next() {
    let mut hidden = running("hidden", &["Ann", "Bo"], 90);
    hidden.watchable = false;
    let games = [
        running("old", &["Bo", "Ann"], 10),
        running("new", &["ann", "Bo"], 20),
        running("other", &["Ann", "Cy"], 30),
        running("three", &["Ann", "Bo", "Cy"], 40),
        hidden,
    ];
    let next = |shown| next_game(&games, &pair(), shown).map(|g| g.game_id.as_str());
    assert_eq!(next(None), Some("new"));
    assert_eq!(next(Some("new")), Some("old"));
    assert_eq!(next_game(&games[2..], &pair(), None), None);
}

#[test]
fn a_run_counts_back_to_the_first_long_break() {
    const MIN: u64 = 60_000;
    let page = [
        past("d", [("Bo", 30, 2), ("Ann", 40, 1)], 200 * MIN, 210 * MIN),
        past("c", [("Ann", 20, 1), ("Bo", 20, 1)], 180 * MIN, 199 * MIN),
        past("b", [("Ann", 10, 2), ("Bo", 50, 1)], 160 * MIN, 175 * MIN),
        // Over half an hour earlier: another sitting.
        past("a", [("Ann", 60, 1), ("Bo", 1, 2)], 100 * MIN, 120 * MIN),
    ];
    let mut run = Run::default();
    assert!(!run.extend(&page, &pair(), 211 * MIN));
    let ids: Vec<_> = run.games.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["d", "c", "b"]);
    assert_eq!((run.wins(0), run.wins(1), run.ties()), (1, 1, 1));
    // Scores are in the pair's order, whoever went first.
    assert_eq!(run.games[0].vp, [40, 30]);

    // A page at a time gives the same run, and nothing recent gives none.
    let mut paged = Run::default();
    assert!(paged.extend(&page[..2], &pair(), 211 * MIN));
    assert!(!paged.extend(&page[2..], &pair(), 211 * MIN));
    assert_eq!(paged, run);
    let mut none = Run::default();
    assert!(!none.extend(&page, &pair(), 300 * MIN));
    assert_eq!(none, Run::default());
}

#[test]
fn old_games_with_a_third_player_end_the_search_for_a_run() {
    const MIN: u64 = 60_000;
    let three = |id, started, ended| {
        let mut g = past(id, [("Ann", 9, 1), ("Bo", 5, 2)], started, ended);
        let mut cy = g.players[1].clone();
        (cy.seat, cy.name, cy.account) = (2, "Cy".into(), Some("Cy".into()));
        g.players.push(cy);
        g
    };
    let last = past("b", [("Ann", 10, 2), ("Bo", 50, 1)], 160 * MIN, 175 * MIN);
    // One between the pair's games is passed over; one from before the break is the end.
    let mut run = Run::default();
    assert!(run.extend(
        &[three("c", 176 * MIN, 199 * MIN), last.clone()],
        &pair(),
        200 * MIN
    ));
    assert!(!run.extend(&[three("a", 100 * MIN, 120 * MIN)], &pair(), 200 * MIN));
    assert_eq!(
        run.games.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
        ["b"]
    );
}

#[test]
fn a_page_without_their_games_ends_the_search_once_it_is_old() {
    const MIN: u64 = 60_000;
    let mut run = Run::default();
    assert!(run.extend(&[], &pair(), 200 * MIN));
    assert!(!run.is_cut_by(170 * MIN, 200 * MIN));
    assert!(run.is_cut_by(169 * MIN, 200 * MIN));
    // With games in the run, it is counted from the earliest of them.
    let page = [past(
        "a",
        [("Ann", 9, 1), ("Bo", 5, 2)],
        150 * MIN,
        190 * MIN,
    )];
    assert!(run.extend(&page, &pair(), 200 * MIN));
    assert!(!run.is_cut_by(120 * MIN, 200 * MIN));
    assert!(run.is_cut_by(119 * MIN, 200 * MIN));
}

#[test]
fn a_coached_series_games_are_left_to_the_series() {
    const MIN: u64 = 60_000;
    let mut coached = running("coached", &["Ann", "Bo"], 90);
    coached.source = Source::Series;
    let games = [coached, running("own", &["Ann", "Bo"], 10)];
    assert_eq!(
        next_game(&games, &pair(), None).map(|g| g.game_id.as_str()),
        Some("own")
    );
    assert_eq!(next_game(&games[..1], &pair(), Some("own")), None);

    let seats = [("Ann", 9, 1), ("Bo", 5, 2)];
    let mut coached = past("coached", seats, 180 * MIN, 199 * MIN);
    coached.series =
        Some(serde_json::from_value(json!({"id": "s1", "round": 1, "picker": 0})).unwrap());
    let mut run = Run::default();
    assert!(run.extend(
        &[coached, past("own", seats, 160 * MIN, 175 * MIN)],
        &pair(),
        200 * MIN
    ));
    let ids: Vec<_> = run.games.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["own"]);
}
