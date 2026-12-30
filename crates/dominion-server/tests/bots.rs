//! Players' own bots: connected with their API keys, seated by others, and told the seats
//! they hold.

mod common;

use dominion_protocol::lobby::{
    BotClosed, BotGames, BotKey, BotOffer, Credentials, MatchRequest, NewTable, Opponents,
    QueueState, SeatEdit, SeatKind, TableSpec,
};
use dominion_server::arena::{Arena, Error, Ident, Settings};
use dominion_server::hub::Hub;
use dominion_server::{Options, arena::BotConnection};
use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

fn arena() -> Arc<Arena> {
    // Nobody may seat the server's agents: bots need no such leave.
    let settings = Settings {
        agent_players: Some(vec![]),
        ..Settings::default()
    };
    Arena::open(Arc::new(Hub::default()), settings).unwrap()
}

fn register(arena: &Arena, name: &str) -> Ident {
    let credentials = Credentials {
        name: name.into(),
        password: "correct horse".into(),
        invite: None,
    };
    let (_, token) = arena.register(IP, &credentials, None).unwrap();
    arena.identify(&token.unwrap()).unwrap()
}

fn connect(arena: &Arc<Arena>, key: &BotKey, offer: BotOffer) -> BotConnection {
    arena.connect_bot(&key.key, &offer).unwrap().0
}

fn seats(names: &[&str]) -> NewTable {
    let seats = names.iter().map(|n| SeatEdit::Agent((*n).into()));
    NewTable {
        seats: Some(seats.collect()),
        ..NewTable::default()
    }
}

fn against(name: Option<&str>) -> MatchRequest {
    MatchRequest {
        opponents: Opponents::Agents,
        agent: name.map(str::to_string),
        ..MatchRequest::default()
    }
}

fn conflict<T: std::fmt::Debug>(result: Result<T, Error>) -> String {
    match result {
        Err(Error::Conflict(why)) => why,
        other => panic!("{other:?}"),
    }
}

/// Ends `game`: its first seat resigns.
fn end(arena: &Arena, game: &str) {
    let seat = dominion_server::hub::Seat {
        game: game.into(),
        seat: dominion_engine::PlayerId(0),
        model: false,
    };
    arena.hub.resign(&seat, "resigned").unwrap();
}

#[test]
fn a_connected_bot_is_seated_by_others_as_often_as_it_offers() {
    let arena = arena();
    let (ada, bo, cy) = (
        register(&arena, "Ada"),
        register(&arena, "Bo"),
        register(&arena, "Cy"),
    );
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    assert!(conflict(arena.new_table(&bo, &seats(&["Adabot"]))).contains("isn't connected"));

    let bot = connect(&arena, &key, BotOffer::default());
    let lobby = arena.lobby(Some(&bo));
    assert_eq!((lobby.bots.len(), lobby.bots[0].playing), (1, 0));
    assert_eq!(lobby.agents_to_seat()[0].choices[0].agent, "Adabot");
    let table = arena.new_table(&bo, &seats(&["adabot"])).unwrap();
    assert_eq!(table.seats[1].kind, SeatKind::Agent);
    assert!(table.seats[1].here && table.seats[1].ready);
    let waiting = arena.new_table(&cy, &seats(&["Adabot"])).unwrap();
    let game = arena.ready(&bo, &table.id, true).unwrap().game.unwrap();

    let [seat] = &bot.games()[..] else {
        panic!("{:?}", bot.games());
    };
    assert_eq!(
        (&seat.game_id, &seat.opponents[..]),
        (&game, &["Bo".into()][..])
    );
    let claimed = arena.hub.claim(&game, &seat.token).unwrap();
    assert_eq!(arena.hub.seat_name(&claimed).unwrap(), "Adabot");
    let meta = arena.hub.meta(&game).unwrap();
    assert!(meta.rated && !meta.agents.contains(&true));
    assert_eq!(meta.remote_agents.iter().filter(|r| **r).count(), 1);

    let full = conflict(arena.ready(&cy, &waiting.id, true));
    assert!(full.contains("as many games"), "{full}");
    end(&arena, &game);
    assert!(bot.games().is_empty());
    let second = arena.ready(&cy, &waiting.id, true).unwrap().game.unwrap();
    assert_eq!(bot.games()[0].game_id, second);

    drop(bot);
    assert!(arena.lobby(Some(&bo)).bots.is_empty());
    let bot = connect(&arena, &key, BotOffer::default());
    assert_eq!(
        bot.games()[0].game_id,
        second,
        "a game goes on after a reconnect"
    );
}

#[test]
fn the_leaderboard_says_how_much_of_each_expansion_a_bot_plays() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let mut bots = vec![];
    for (owner, name) in [(&ada, "Adabot"), (&bo, "Bobot")] {
        let key = arena.new_bot(owner, name).unwrap();
        bots.push(connect(&arena, &key, BotOffer::default()));
        let ident = arena.identify(&key.key).unwrap();
        if name == "Adabot" {
            let cards = ["Base", "Star Chart", "Research", "Priest"].map(String::from);
            arena.set_allowed_cards(&ident, &cards).unwrap();
        }
    }
    assert!(arena.card_coverage().unwrap().players.is_empty());
    for name in ["Adabot", "Bobot"] {
        // Each meets the other's owner, in a game that rates them.
        let host = if name == "Adabot" { &bo } else { &ada };
        let new = NewTable {
            spec: TableSpec {
                sets: vec!["Base".into()],
                ..TableSpec::default()
            },
            ..seats(&[name])
        };
        let table = arena.new_table(host, &new).unwrap();
        let game = arena.ready(host, &table.id, true).unwrap().game.unwrap();
        end(&arena, &game);
    }

    let coverage = arena.card_coverage().unwrap();
    let names: Vec<_> = (coverage.expansions.iter())
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(names.len(), 18);
    // Shown last: the card pools don't count them.
    let uncounted: Vec<_> = (coverage.expansions.iter())
        .filter(|e| !e.counted)
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(uncounted, ["Arcana", "Promos"]);
    assert_eq!(names[16..], uncounted);
    assert!(coverage.expansions.iter().all(|e| e.cards.piles > 0));
    // The people they met aren't there, and a bot without a list plays everything.
    let [bobot, adabot] = &coverage.players[..] else {
        panic!("{:?}", coverage.players);
    };
    assert_eq!((&*bobot.user.name, &*adabot.user.name), ("Bobot", "Adabot"));
    let all: Vec<_> = coverage.expansions.iter().map(|e| e.cards).collect();
    assert_eq!(bobot.plays, all);
    for ((name, all), plays) in names.iter().zip(&all).zip(&adabot.plays) {
        let expected = match *name {
            "Base" => (all.piles, all.landscapes),
            "Renaissance" => (2, 1),
            _ => (0, 0),
        };
        assert_eq!((plays.piles, plays.landscapes), expected, "{name}");
    }
}

#[test]
fn a_table_holds_to_what_its_bot_can_play() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    let _bot = connect(&arena, &key, BotOffer::default());
    let ident = arena.identify(&key.key).unwrap();
    arena.set_allowed_cards(&ident, &["Base".into()]).unwrap();

    let refused = |new: &NewTable| {
        let table = arena.new_table(&bo, new).unwrap();
        conflict(arena.ready(&bo, &table.id, true))
    };
    let mut three = seats(&["Adabot"]);
    three
        .seats
        .as_mut()
        .unwrap()
        .push(SeatEdit::Token("Pat".into()));
    assert!(refused(&three).contains("at most 2 players"));
    let with = |spec: TableSpec| NewTable {
        spec,
        ..seats(&["Adabot"])
    };
    assert!(
        refused(&with(TableSpec {
            timed: false,
            ..TableSpec::default()
        }))
        .contains("timed")
    );
    let pirates = with(TableSpec {
        rated: false,
        kingdom: vec!["Pirate Ship".into()],
        ..TableSpec::default()
    });
    assert_eq!(refused(&pirates), "Adabot doesn't play Pirate Ship");

    // What it can't play is never dealt, whatever the table says of Banned lists.
    let table = arena
        .new_table(
            &bo,
            &with(TableSpec {
                respect_banned: false,
                ..TableSpec::default()
            }),
        )
        .unwrap();
    let game = arena.ready(&bo, &table.id, true).unwrap().game.unwrap();
    let config = arena.hub.configuration(&game).unwrap();
    assert!(config.landscapes.is_empty());
    assert!(config.kingdom.iter().all(|c| c.set().to_string() == "Base"));
}

#[test]
fn a_search_of_agents_finds_a_connected_bot_but_not_ones_own_unasked() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    let bot = connect(&arena, &key, BotOffer::default());

    let own = arena.search(&ada, &against(None)).unwrap();
    assert_eq!(own.state, QueueState::Searching);
    let own = arena.search(&ada, &against(Some("adabot"))).unwrap();
    let game = own.game_id.unwrap();
    assert!(!arena.hub.meta(&game).unwrap().rated);
    // The bot is busy: the search waits for it.
    let waiting = arena.search(&bo, &against(None)).unwrap();
    assert_eq!(waiting.state, QueueState::Searching);
    end(&arena, &game);
    arena.sweep();
    let found = arena.queue_status(&bo).unwrap().game_id.unwrap();
    assert_eq!(bot.games()[0].game_id, found);
    let meta = arena.hub.meta(&found).unwrap();
    assert!(meta.rated && meta.remote_agents.contains(&true));
}

#[test]
fn a_private_bot_plays_only_its_owner() {
    let arena = arena();
    let (ada, bo) = (register(&arena, "Ada"), register(&arena, "Bo"));
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    let private = BotOffer {
        private: true,
        ..BotOffer::default()
    };
    let _bot = connect(&arena, &key, private);
    assert!(arena.lobby(Some(&bo)).bots.is_empty() && arena.lobby(None).bots.is_empty());
    conflict(arena.new_table(&bo, &seats(&["Adabot"])));
    let waiting = arena.search(&bo, &against(None)).unwrap();
    assert_eq!(waiting.state, QueueState::Searching);
    assert_eq!(arena.lobby(Some(&ada)).bots.len(), 1);
    arena.new_table(&ada, &seats(&["Adabot"])).unwrap();
}

#[test]
fn a_new_connection_or_key_ends_the_last_one() {
    let arena = arena();
    let ada = register(&arena, "Ada");
    let key = arena.new_bot(&ada, "Adabot").unwrap();
    let offer = BotOffer::default();
    let (first, mut first_closed) = arena.connect_bot(&key.key, &offer).unwrap();
    let (_second, mut second_closed) = arena.connect_bot(&key.key, &offer).unwrap();
    assert_eq!(first_closed.try_recv(), Ok(BotClosed::Replaced));
    drop(first);
    assert_eq!(arena.lobby(None).bots.len(), 1, "the second is still there");
    arena.new_bot_key(&ada, "Adabot").unwrap();
    assert_eq!(second_closed.try_recv(), Ok(BotClosed::Revoked));
    assert!(arena.lobby(None).bots.is_empty());
    assert!(matches!(
        arena.connect_bot(&key.key, &offer),
        Err(Error::Unauthorized(_))
    ));
}

/// The next event of an open feed: its name and data.
async fn next_event<S, B, E>(feed: &mut S) -> (String, Value)
where
    S: futures_util::Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: std::fmt::Debug,
{
    let mut text = String::new();
    loop {
        let chunk = timeout(Duration::from_secs(10), feed.next()).await;
        let chunk = chunk.expect("an event").expect("an open feed").unwrap();
        text.push_str(std::str::from_utf8(chunk.as_ref()).unwrap());
        let field = |name: &str| text.lines().find_map(|l| l.strip_prefix(name));
        if let (true, Some(event), Some(data)) =
            (text.ends_with("\n\n"), field("event: "), field("data: "))
        {
            return (event.into(), serde_json::from_str(data).unwrap());
        }
    }
}

#[tokio::test]
async fn the_feed_tells_a_bot_its_seats_which_it_plays_by_token() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let stop = CancellationToken::new();
    let _stop = stop.clone().drop_guard();
    tokio::spawn(dominion_server::serve(
        listener,
        Arc::new(Hub::default()),
        Options::default(),
        stop,
    ));
    let http = common::http_client();
    let post = async |path: &str, token: Option<&str>, body: Value| {
        let mut req = http.post(format!("{base}{path}")).body(body.to_string());
        if let Some(token) = token {
            req = req.bearer_auth(token);
        }
        let res = req.send().await.unwrap();
        assert!(res.status().is_success(), "{}", res.text().await.unwrap());
        res
    };
    let register = async |name: &str| {
        let body = json!({ "name": name, "password": "correct horse" });
        let res = post("/api/auth/register", None, body).await;
        let cookie = res.headers()["set-cookie"].to_str().unwrap();
        let (_, session) = cookie.split(';').next().unwrap().split_once('=').unwrap();
        session.to_string()
    };
    let (ada, bo) = (register("Ada").await, register("Bo").await);
    let made = post("/api/me/bots", Some(&ada), json!({ "name": "Adabot" })).await;
    let key: BotKey = made.json().await.unwrap();

    let connect = async |token: &str, query: &str| {
        let req = http.get(format!("{base}/api/bot/events{query}"));
        req.bearer_auth(token).send().await.unwrap()
    };
    for (token, query, status) in [
        ("dk_nobody", "", StatusCode::UNAUTHORIZED),
        (&*ada, "", StatusCode::FORBIDDEN),
        (&*key.key, "?games=0", StatusCode::BAD_REQUEST),
        (&*key.key, "?game=1", StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(connect(token, query).await.status(), status, "{query}");
    }
    let feed = connect(&key.key, "?about=Plays%20Copper&games=2").await;
    assert_eq!(feed.status(), StatusCode::OK);
    let mut feed = feed.bytes_stream();
    let games = async |feed: &mut _| {
        let (name, data) = next_event(feed).await;
        assert_eq!(name, "games");
        serde_json::from_value::<BotGames>(data).unwrap().games
    };
    assert!(games(&mut feed).await.is_empty());

    let search = json!({ "opponents": "agents", "agent": "Adabot" });
    post("/api/automatch", Some(&bo), search).await;
    let seat = games(&mut feed).await.remove(0);
    assert_eq!(seat.opponents, ["Bo"]);
    let path = format!("/api/games/{}", seat.game_id);
    post(&format!("{path}/resign"), Some(&seat.token), Value::Null).await;
    assert!(games(&mut feed).await.is_empty());

    post("/api/me/bots/Adabot/key", Some(&ada), Value::Null).await;
    let (name, data) = next_event(&mut feed).await;
    assert_eq!(
        (name.as_str(), data),
        ("closed", json!({ "reason": "revoked" }))
    );
    assert!(feed.next().await.is_none());
}
