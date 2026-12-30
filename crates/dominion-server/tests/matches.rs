//! Table matches, driven through the `Arena`: who goes first on which kingdom, the score,
//! pauses, giving up, and what a restart leaves of one.

use dominion_engine::{GameConfig, PlayerId};
use dominion_protocol::lobby::{
    AgentSelection, Credentials, HistoryQuery, NewTable, SeatEdit, TableInfo, TableSpec,
};
use dominion_protocol::matches::{MatchQuery, MatchSettings, MatchStage, MatchSummary};
use dominion_server::arena::{Arena, Attendance, Error, Ident, Settings, VoidHow};
use dominion_server::house::Offer;
use dominion_server::hub::{Hub, Seat, now_ms};
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
const LATER: u64 = 11_000;

struct World {
    arena: Arc<Arena>,
    ada: Ident,
    bo: Ident,
    table: String,
    _here: Vec<Attendance>,
}

fn sign_in(arena: &Arena, name: &str) -> Ident {
    let credentials = Credentials {
        name: name.into(),
        password: "correct horse".into(),
        invite: None,
    };
    let token = match arena.register(IP, &credentials, None) {
        Ok((_, token)) => token.unwrap(),
        Err(_) => arena.login(IP, &credentials).unwrap().1,
    };
    arena.identify(&token).unwrap()
}

fn spec(games: u32, mirrored: bool, stop_when_decided: bool) -> TableSpec {
    TableSpec {
        match_settings: Some(MatchSettings {
            games,
            mirrored,
            stop_when_decided,
        }),
        ..TableSpec::default()
    }
}

fn open(dir: Option<&Path>) -> Arc<Arena> {
    let hub = match dir {
        Some(dir) => Hub::open(dir, Duration::from_secs(3600)).unwrap().0,
        None => Hub::default(),
    };
    let settings = Settings {
        admins: vec!["Ivy".into()],
        ..Settings::default()
    };
    Arena::open(Arc::new(hub), settings).unwrap()
}

impl World {
    /// Ada's table with Bo at it, both connected and a match under way.
    fn start(spec: TableSpec) -> World {
        World::start_in(open(None), spec)
    }

    fn start_in(arena: Arc<Arena>, spec: TableSpec) -> World {
        let (ada, bo) = (sign_in(&arena, "Ada"), sign_in(&arena, "Bo"));
        let new = NewTable {
            spec,
            ..NewTable::default()
        };
        let table = arena.new_table(&ada, &new).unwrap().id;
        arena.join_table(&bo, &table, None).unwrap();
        arena.ready(&bo, &table, true).unwrap();
        let info = arena.ready(&ada, &table, true).unwrap();
        assert!(info.game.is_some());
        let here = vec![arena.attend(&ada), arena.attend(&bo)];
        World {
            arena,
            ada,
            bo,
            table,
            _here: here,
        }
    }

    fn info(&self) -> TableInfo {
        self.arena.table(&self.table).unwrap()
    }

    fn played(&self) -> MatchSummary {
        self.info().match_played.unwrap()
    }

    fn game(&self) -> String {
        self.played().game.expect("a game is running")
    }

    fn config(&self, game: &str) -> GameConfig {
        self.arena.hub.report(game).unwrap().config
    }

    /// `loser` resigns the game under way, and the match takes it in.
    fn lose(&self, loser: &Ident) {
        let game = self.game();
        let seat = self.arena.hub.owned_in(&game, &loser.user).remove(0);
        self.arena.hub.resign(&seat, "resigned").unwrap();
        self.arena.drive_matches(now_ms());
    }

    /// Lets the countdown to the next game run out.
    fn wait(&self) {
        self.arena.drive_matches(now_ms() + LATER);
    }
}

fn refused<T: std::fmt::Debug>(result: Result<T, Error>, why: &str) {
    let e = result.unwrap_err().to_string();
    assert!(e.contains(why), "{e}");
}

#[test]
fn the_players_take_turns_going_first_and_play_each_kingdom_twice() {
    let w = World::start(spec(6, true, false));
    let mut games = vec![];
    for number in 1..=6 {
        let m = w.played();
        assert_eq!((m.number, m.stage), (number, MatchStage::Playing));
        games.push(w.game());
        w.lose(&w.bo);
        assert_eq!(w.played().score, [f64::from(number), 0.0]);
        w.wait();
    }
    let first: Vec<u8> = (games.iter())
        .map(|g| w.arena.hub.owned_in(g, &w.ada.user)[0].seat.0)
        .collect();
    assert!(first.windows(2).all(|w| w[0] != w[1]), "{first:?}");
    let configs: Vec<GameConfig> = games.iter().map(|g| w.config(g)).collect();
    for pair in configs.chunks(2) {
        assert_ne!(pair[0].seed, pair[1].seed);
        let same = GameConfig {
            seed: pair[0].seed,
            ..pair[1].clone()
        };
        assert_eq!(same, pair[0]);
        assert!(same.colonies.is_some() && same.shelters.is_some());
    }
    assert_ne!(configs[0].kingdom, configs[2].kingdom);

    let m = w.played();
    assert_eq!(
        (m.stage, m.winner, m.counted, m.game, m.next_at),
        (MatchStage::Finished, Some(0), 6, None, None)
    );
    let view = w.arena.match_view(&m.id).unwrap();
    for (i, g) in view.games.iter().enumerate() {
        assert_eq!((g.number as usize, &g.game), (i + 1, &games[i]));
        assert_eq!(g.first, first[i]);
        assert_eq!(g.result.as_ref().unwrap().points, [1.0, 0.0]);
    }
    let history = w.arena.history(&HistoryQuery::default()).unwrap().games;
    let tags: Vec<u32> = (history.iter())
        .map(|g| g.match_game.as_ref().unwrap().number)
        .collect();
    assert_eq!(tags, [6, 5, 4, 3, 2, 1]);
    assert!(history.iter().all(|g| g.rated));
    // The table is theirs again, and Ready starts another match.
    w.arena.ready(&w.bo, &w.table, true).unwrap();
    w.arena.ready(&w.ada, &w.table, true).unwrap();
    assert_ne!(w.played().id, m.id);
}

#[test]
fn a_match_that_stops_when_decided_finishes_a_pair_first() {
    let best_of = World::start(spec(5, false, true));
    for _ in 0..3 {
        assert_eq!(best_of.played().stage, MatchStage::Playing);
        best_of.lose(&best_of.ada);
        best_of.wait();
    }
    let m = best_of.played();
    assert_eq!((m.stage, m.winner), (MatchStage::Finished, Some(1)));

    let pairs = World::start(spec(4, true, true));
    for number in 1..=3 {
        assert_eq!(pairs.played().stage, MatchStage::Playing, "{number}");
        pairs.lose(&pairs.ada);
        pairs.wait();
    }
    // 3-0 with one to play, which completes the second pair.
    assert_eq!(pairs.played().stage, MatchStage::Playing);
    pairs.lose(&pairs.bo);
    let m = pairs.played();
    assert_eq!((m.stage, m.score), (MatchStage::Finished, [1.0, 3.0]));
}

#[test]
fn the_next_game_waits_for_a_pause_and_for_players_who_are_away() {
    let mut w = World::start(spec(6, true, false));
    let id = w.played().id;
    refused(w.arena.pause_match(&w.bo, &id), "between its games");
    w.lose(&w.ada);
    let m = w.played();
    assert!(m.game.is_none() && m.next_at.unwrap() > m.now);
    w.arena.drive_matches(now_ms());
    assert_eq!(w.played().game, None);

    let ivy = sign_in(&w.arena, "Ivy");
    refused(w.arena.pause_match(&ivy, &id), "only its players");
    w.arena.pause_match(&w.bo, &id).unwrap();
    w.wait();
    let m = w.played();
    assert_eq!(
        (m.stage, m.game, m.next_at),
        (MatchStage::Paused, None, None)
    );
    assert_eq!(m.waiting.as_deref(), Some("Bo paused it"));
    w.arena.ready(&w.ada, &w.table, true).unwrap();
    assert_eq!(w.played().stage, MatchStage::Paused);
    let info = w.arena.ready(&w.bo, &w.table, true).unwrap();
    assert!(info.game.is_some());
    assert_eq!(w.played().number, 2);

    // Bo's browser is closed when the third game is due.
    w.lose(&w.ada);
    w._here.pop();
    w.wait();
    let m = w.played();
    assert_eq!(
        (m.stage, m.waiting.as_deref()),
        (MatchStage::Paused, Some("Bo is away"))
    );
    w._here.push(w.arena.attend(&w.bo));
    w.arena.ready(&w.ada, &w.table, true).unwrap();
    w.arena.ready(&w.bo, &w.table, true).unwrap();
    w.lose(&w.ada);

    // Ready for both skips the countdown.
    w.arena.ready(&w.ada, &w.table, true).unwrap();
    let info = w.arena.ready(&w.bo, &w.table, true).unwrap();
    assert!(info.game.is_some());
    w.lose(&w.ada);
    w.arena.pause_match(&w.ada, &id).unwrap();
    w.arena.drive_matches(now_ms() + 25 * 3600 * 1000);
    let m = w.played();
    assert_eq!((m.stage, m.winner), (MatchStage::Cancelled, None));
}

#[test]
fn a_running_match_keeps_its_rules_and_players_and_leaving_loses_it() {
    let w = World::start(spec(6, true, false));
    w.lose(&w.ada);
    let a = &w.arena;
    let playing = "playing a match";
    refused(a.set_spec(&w.ada, &w.table, &TableSpec::default()), playing);
    refused(a.set_seats(&w.ada, &w.table, &[SeatEdit::Open]), playing);
    refused(a.spectate_table(&w.bo, &w.table), playing);
    refused(a.new_table(&w.bo, &NewTable::default()), playing);
    refused(a.search(&w.bo, &Default::default()), "");
    let ivy = sign_in(a, "Ivy");
    let other = a.new_table(&ivy, &NewTable::default()).unwrap().id;
    refused(a.join_table(&w.bo, &other, None), playing);
    let id = w.played().id;
    refused(a.concede_match(&ivy, &id), "only its players");

    w.wait();
    let game = w.game();
    a.leave_table(&w.bo).unwrap();
    assert!(!a.hub.report(&game).unwrap().running);
    a.drive_matches(now_ms());
    let view = a.match_view(&id).unwrap();
    let m = &view.summary;
    assert_eq!(
        (m.stage, m.winner, m.conceded, m.game.as_ref()),
        (MatchStage::Finished, Some(0), Some(1), None)
    );
    assert_eq!(view.games[1].result.as_ref().unwrap().points, [1.0, 0.0]);
    let info = w.info();
    assert_eq!((info.game, info.seats[1].user.as_ref()), (None, None));
    a.set_spec(&w.ada, &w.table, &TableSpec::default()).unwrap();
}

#[test]
fn a_cancelled_match_leaves_its_game_running_with_nothing_after_it() {
    let w = World::start(spec(6, true, false));
    let (id, game) = (w.played().id, w.game());
    refused(w.arena.cancel_match(&w.bo, &id), "host");
    w.arena.cancel_match(&w.ada, &id).unwrap();
    assert!(w.arena.hub.report(&game).unwrap().running);
    assert!(!w.played().stage.running());
    let seat = w.arena.hub.owned_in(&game, &w.ada.user).remove(0);
    w.arena.hub.resign(&seat, "resigned").unwrap();
    w.arena.drive_matches(now_ms());
    w.wait();
    let view = w.arena.match_view(&id).unwrap();
    assert_eq!(view.summary.stage, MatchStage::Cancelled);
    assert_eq!(view.games.len(), 1);
    assert!(view.games[0].result.is_some());
    assert_eq!(w.info().game, None);
}

#[test]
fn a_voided_game_stops_counting() {
    let w = World::start(spec(2, false, false));
    let first = w.game();
    w.lose(&w.bo);
    w.wait();
    w.lose(&w.ada);
    let m = w.played();
    assert_eq!((m.stage, m.winner), (MatchStage::Finished, None));
    let how = VoidHow {
        dry_run: false,
        record_only: false,
    };
    w.arena.void_ratings(&[first], how).unwrap();
    let m = w.arena.match_view(&m.id).unwrap().summary;
    assert_eq!((m.score, m.counted, m.winner), ([0.0, 1.0], 1, Some(1)));
}

#[test]
fn a_match_is_between_two_accounts() {
    let arena = open(None);
    let ada = sign_in(&arena, "Ada");
    let with = |spec: TableSpec, seats: Vec<SeatEdit>| {
        arena.new_table(
            &ada,
            &NewTable {
                spec,
                seats: Some(seats),
                watch: false,
            },
        )
    };
    refused(with(spec(5, true, false), vec![SeatEdit::Open]), "even");
    refused(
        with(spec(1, false, false), vec![SeatEdit::Open]),
        "2 to 100",
    );
    refused(
        with(spec(6, true, false), vec![SeatEdit::Open; 2]),
        "two players",
    );
    let token = vec![SeatEdit::Token("Cy".into())];
    refused(with(spec(6, true, false), token), "accounts");
}

#[test]
fn agents_play_a_match_with_nobody_at_the_table() {
    let arena = Arena::open(
        Arc::new(Hub::default()),
        Settings {
            agent_seats_per_day: 0,
            ..Settings::default()
        },
    )
    .unwrap();
    let (send, _told) = tokio::sync::mpsc::unbounded_channel();
    let offer = |name: &str| Offer {
        name: name.into(),
        ..Offer::default()
    };
    arena.runner_connected(vec![offer("Opus"), offer("Sol")], send);
    let ada = sign_in(&arena, "Ada");
    let new = NewTable {
        spec: spec(2, true, false),
        seats: Some(vec![
            SeatEdit::Agent(AgentSelection::from("Opus")),
            SeatEdit::Agent(AgentSelection::from("Sol")),
        ]),
        watch: true,
    };
    let table = arena.new_table(&ada, &new).unwrap().id;
    let info = arena.ready(&ada, &table, true).unwrap();
    let id = info.match_played.unwrap().id;
    arena.leave_table(&ada).unwrap();
    for _ in 0..2 {
        let view = arena.match_view(&id).unwrap();
        let seat = Seat {
            game: view.summary.game.unwrap(),
            // Opus is player 0.
            seat: PlayerId(view.games.last().unwrap().first),
            model: false,
        };
        arena.hub.resign(&seat, "resigned").unwrap();
        arena.drive_matches(now_ms());
        arena.drive_matches(now_ms() + LATER);
    }
    let m = arena.match_view(&id).unwrap().summary;
    assert_eq!((m.stage, m.winner), (MatchStage::Finished, Some(1)));
    refused(arena.table(&table), "no table");
}

/// The saved match `id`, changed by `edit`.
fn edit(dir: &Path, id: &str, edit: impl FnOnce(&mut serde_json::Value)) {
    let db = rusqlite::Connection::open(dir.join("dominion.sqlite")).unwrap();
    let number: i64 = id[1..].parse().unwrap();
    let document: String = db
        .query_row(
            "SELECT document FROM matches WHERE number = ?1",
            [number],
            |r| r.get(0),
        )
        .unwrap();
    let mut document = serde_json::from_str(&document).unwrap();
    edit(&mut document);
    db.execute(
        "UPDATE matches SET document = ?2 WHERE number = ?1",
        rusqlite::params![number, document.to_string()],
    )
    .unwrap();
}

#[test]
fn a_restart_goes_on_with_the_match_at_its_table() {
    let dir = tempfile::tempdir().unwrap();
    let w = World::start_in(open(Some(dir.path())), spec(6, true, false));
    let (id, table) = (w.played().id, w.table.clone());
    w.lose(&w.ada);
    let kingdom = w.arena.match_view(&id).unwrap().games[0].kingdom.clone();
    drop(w);

    // Between games: both have time to come back, and it pauses without them.
    let arena = open(Some(dir.path()));
    let info = arena.table(&table).unwrap();
    let m = info.match_played.unwrap();
    assert_eq!((m.score, m.number, m.game), ([0.0, 1.0], 2, None));
    arena.drive_matches(now_ms() + LATER);
    assert!(arena.table(&table).unwrap().game.is_none());
    let (ada, bo) = (sign_in(&arena, "Ada"), sign_in(&arena, "Bo"));
    arena.ready(&ada, &table, true).unwrap();
    let info = arena.ready(&bo, &table, true).unwrap();
    let second = info.game.unwrap();
    assert_eq!(arena.match_view(&id).unwrap().games[1].kingdom, kingdom);
    drop(arena);

    // Stopped after hosting the game and before saving its id: it is found, not made again.
    edit(dir.path(), &id, |m| {
        m["games"][1]["id"] = serde_json::Value::Null
    });
    let arena = open(Some(dir.path()));
    arena.drive_matches(now_ms());
    let info = arena.table(&table).unwrap();
    assert_eq!(info.game.as_deref(), Some(second.as_str()));
    assert_eq!(info.match_played.unwrap().game, Some(second.clone()));
    let seat = arena.hub.owned_in(&second, &ada.user).remove(0);
    arena.hub.resign(&seat, "resigned").unwrap();
    arena.drive_matches(now_ms());
    assert_eq!(
        arena.table(&table).unwrap().match_played.unwrap().score,
        [0.0, 2.0]
    );
    drop(arena);

    // Stopped after saving the game and before hosting it: it is hosted as it was saved.
    let mut seed = 0;
    edit(dir.path(), &id, |m| {
        let mut next = m["games"][0].clone();
        next["id"] = serde_json::Value::Null;
        next["result"] = serde_json::Value::Null;
        seed = m["config"]["seed"].as_u64().unwrap();
        next["seed"] = seed.into();
        m["games"].as_array_mut().unwrap().push(next);
    });
    let arena = open(Some(dir.path()));
    arena.ready(&ada, &table, true).unwrap();
    let info = arena.ready(&bo, &table, true).unwrap();
    let m = info.match_played.unwrap();
    assert_eq!(m.number, 3);
    assert_eq!(
        arena.hub.report(&m.game.unwrap()).unwrap().config.seed,
        seed
    );
    let running = MatchQuery {
        user: Some("Bo".into()),
        vs: Some("Ada".into()),
        running: true,
    };
    assert_eq!(arena.matches(&running).unwrap().matches.len(), 1);
}
