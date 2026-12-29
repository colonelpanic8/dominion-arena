//! The account and lobby routes of the HTTP API.

mod common;

use dominion_protocol::api::{SeatView, WebSettings};
use dominion_protocol::lobby::{ChatLog, Lobby, Me, QueueState, QueueStatus, UserKind};
use dominion_server::Options;
use dominion_server::hub::Hub;
use futures_util::StreamExt;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

struct Server {
    base: String,
    http: reqwest::Client,
    stop: CancellationToken,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

struct Reply {
    status: StatusCode,
    headers: reqwest::header::HeaderMap,
    text: String,
}

impl Reply {
    fn json<T: serde::de::DeserializeOwned>(&self) -> T {
        serde_json::from_str(&self.text)
            .unwrap_or_else(|e| panic!("{e}: {} {}", self.status, self.text))
    }

    fn error(&self, status: StatusCode) -> String {
        assert_eq!(self.status, status, "{}", self.text);
        self.json::<Value>()["error"].as_str().unwrap().to_string()
    }

    fn ok(self) -> Reply {
        assert!(self.status.is_success(), "{} {}", self.status, self.text);
        self
    }

    /// The session token of the cookie the reply sets.
    fn session(&self) -> String {
        let cookie = self.headers["set-cookie"].to_str().unwrap();
        assert!(
            cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"),
            "{cookie}"
        );
        let (name, value) = cookie.split(';').next().unwrap().split_once('=').unwrap();
        assert_eq!(name, "dominion_session");
        value.to_string()
    }
}

async fn start() -> Server {
    start_with(Options::default()).await
}

async fn start_with(options: Options) -> Server {
    start_with_hub(options, Arc::new(Hub::default())).await
}

async fn start_with_hub(options: Options, hub: Arc<Hub>) -> Server {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let stop = CancellationToken::new();
    tokio::spawn(dominion_server::serve(listener, hub, options, stop.clone()));
    Server {
        base,
        http: common::http_client(),
        stop,
    }
}

impl Server {
    async fn call(&self, method: Method, path: &str, token: Option<&str>, body: Value) -> Reply {
        let mut req = self.http.request(method, format!("{}{path}", self.base));
        if let Some(token) = token {
            req = req.bearer_auth(token);
        }
        if !body.is_null() {
            req = req.body(body.to_string());
        }
        let res = req.send().await.unwrap();
        Reply {
            status: res.status(),
            headers: res.headers().clone(),
            text: res.text().await.unwrap(),
        }
    }

    async fn get(&self, path: &str, token: Option<&str>) -> Reply {
        self.call(Method::GET, path, token, Value::Null).await
    }

    async fn post(&self, path: &str, token: Option<&str>, body: Value) -> Reply {
        self.call(Method::POST, path, token, body).await
    }

    /// A registered account's session token.
    async fn register(&self, name: &str) -> String {
        let body = json!({ "name": name, "password": "correct horse" });
        let reply = self.post("/api/auth/register", None, body).await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text);
        reply.session()
    }
}

#[tokio::test]
async fn a_session_is_a_cookie_or_a_bearer_token() {
    let server = start().await;
    server
        .get("/api/me", None)
        .await
        .error(StatusCode::UNAUTHORIZED);
    let ada = server.register("Ada").await;
    let me: Me = server.get("/api/me", Some(&ada)).await.json();
    assert_eq!(
        (me.user.name.as_str(), me.user.kind),
        ("Ada", UserKind::Registered)
    );
    let by_cookie = server
        .http
        .get(format!("{}/api/me", server.base))
        .header("cookie", format!("theme=dark; dominion_session={ada}"))
        .send()
        .await
        .unwrap();
    assert_eq!(by_cookie.status(), StatusCode::OK);
    let wrong = json!({ "name": "Ada", "password": "not this one" });
    let refused = server.post("/api/auth/login", None, wrong).await;
    assert_eq!(
        refused.error(StatusCode::UNAUTHORIZED),
        "wrong name or password"
    );
    let right = json!({ "name": "ada", "password": "correct horse" });
    let second = server
        .post("/api/auth/login", None, right)
        .await
        .ok()
        .session();
    assert_ne!(second, ada);
    let out = server
        .post("/api/auth/logout", Some(&second), Value::Null)
        .await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    assert!(
        out.headers["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    server
        .get("/api/me", Some(&second))
        .await
        .error(StatusCode::UNAUTHORIZED);
    let taken = json!({ "name": "ADA", "password": "another password" });
    let conflict = server.post("/api/auth/register", None, taken).await;
    assert!(conflict.error(StatusCode::CONFLICT).contains("taken"));
    let guest = server.post("/api/auth/guest", None, Value::Null).await;
    assert_eq!(guest.status, StatusCode::CREATED, "{}", guest.text);
    let me: Me = guest.json();
    assert_eq!(me.user.kind, UserKind::Guest);
    assert!(me.user.name.starts_with("Guest "), "{}", me.user.name);
}

#[tokio::test]
async fn another_sites_page_cannot_act_for_a_session() {
    let server = start().await;
    let ada = server.register("Ada").await;
    let from = |origin: &str| {
        server
            .http
            .post(format!("{}/api/tables", server.base))
            .header("cookie", format!("dominion_session={ada}"))
            .header("origin", origin.to_string())
            .send()
    };
    let foreign = from("https://evil.example").await.unwrap();
    assert_eq!(foreign.status(), StatusCode::FORBIDDEN);
    let own = from(&server.base).await.unwrap();
    assert_eq!(own.status(), StatusCode::CREATED);
    // A development server on this machine, proxying here.
    let dev = from("http://localhost:8080").await.unwrap();
    assert_eq!(dev.status(), StatusCode::CREATED);
    let big = server
        .post(
            "/api/chat/lobby",
            Some(&ada),
            json!({ "text": "x".repeat(70_000) }),
        )
        .await;
    assert_eq!(big.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn the_banned_list_is_set_by_whoever_is_signed_in() {
    let server = start().await;
    async fn put(server: &Server, token: Option<&str>, body: Value) -> Reply {
        let path = "/api/settings/banned-cards";
        server.call(Method::PUT, path, token, body).await
    }
    let refused = put(&server, None, json!(["Witch"])).await;
    refused.error(StatusCode::UNAUTHORIZED);
    let ada = server.register("Ada").await;
    let set = put(&server, Some(&ada), json!(["witch", "Delve"])).await;
    let mine: WebSettings = set.ok().json();
    assert_eq!(mine.banned_cards, ["Witch", "Delve"]);
    let served: WebSettings = server.get("/api/settings", Some(&ada)).await.json();
    assert_eq!(served.banned_cards, ["Witch", "Delve"]);
    let anyone: WebSettings = server.get("/api/settings", None).await.json();
    assert!(anyone.banned_cards.is_empty());
    assert!(anyone.registration && anyone.guests);
    let bad = put(&server, Some(&ada), json!(["Copper"])).await;
    assert!(bad.error(StatusCode::BAD_REQUEST).contains("Copper"));
}

/// The data of the next `change` event of an open feed.
async fn next_change(
    feed: &mut (impl futures_util::Stream<Item = reqwest::Result<impl AsRef<[u8]>>> + Unpin),
) -> Value {
    let mut text = String::new();
    loop {
        let chunk = timeout(Duration::from_secs(5), feed.next()).await.unwrap();
        text.push_str(std::str::from_utf8(chunk.unwrap().unwrap().as_ref()).unwrap());
        if let Some(event) = text.split("\n\n").find(|e| e.contains("event: change")) {
            let data = event
                .lines()
                .find_map(|l| l.strip_prefix("data: "))
                .unwrap();
            return serde_json::from_str(data).unwrap();
        }
    }
}

#[tokio::test]
async fn two_people_are_matched_and_play_through_their_sessions() {
    let server = start().await;
    let (ada, bo) = (server.register("Ada").await, server.register("Bo").await);
    let mut feed = server
        .http
        .get(format!("{}/api/lobby/events", server.base))
        .bearer_auth(&ada)
        .send()
        .await
        .unwrap()
        .bytes_stream();
    let first = next_change(&mut feed).await;
    let searching: QueueStatus = server
        .post("/api/automatch", Some(&ada), Value::Null)
        .await
        .json();
    assert_eq!(searching.state, QueueState::Searching);
    let lobby: Lobby = server.get("/api/lobby", Some(&bo)).await.json();
    assert_eq!((lobby.online, lobby.searching.humans), (2, 1));
    assert_eq!(lobby.you.unwrap().user.name, "Bo");
    let found: QueueStatus = server
        .post("/api/automatch", Some(&bo), json!({ "players": [2, 3] }))
        .await
        .json();
    let game = found.game_id.unwrap();
    let changed = next_change(&mut feed).await;
    assert!(
        changed["version"].as_u64() > first["version"].as_u64(),
        "{changed}"
    );
    let lobby: Lobby = server.get("/api/lobby", Some(&ada)).await.json();
    assert_eq!(lobby.queue.unwrap().game_id.as_deref(), Some(game.as_str()));
    assert_eq!(lobby.games[0].opponents, ["Bo"]);

    // The session stands in for the seat's token.
    let path = format!("/api/games/{game}");
    let mine: SeatView = server.get(&format!("{path}/view"), Some(&ada)).await.json();
    assert_eq!(mine.view.you.as_ref().unwrap().name, "Ada");
    let users: Vec<String> = (mine.meta.users.iter())
        .map(|u| u.as_ref().unwrap().name.clone())
        .collect();
    assert!(users.contains(&"Ada".to_string()) && users.contains(&"Bo".to_string()));
    assert!(mine.meta.rated && mine.meta.timed);
    let stranger = server.register("Cy").await;
    let refused = server.get(&format!("{path}/view"), Some(&stranger)).await;
    assert!(refused.error(StatusCode::FORBIDDEN).contains("no seat"));
    server
        .get(&format!("{path}/view"), None)
        .await
        .error(StatusCode::UNAUTHORIZED);

    let chat = format!("/api/chat/game-{game}");
    let said = server
        .post(&chat, Some(&bo), json!({ "text": "glhf" }))
        .await;
    assert_eq!(said.status, StatusCode::NO_CONTENT, "{}", said.text);
    let log: ChatLog = server.get(&chat, Some(&ada)).await.json();
    assert_eq!(
        (log.messages[0].from.as_str(), log.messages[0].text.as_str()),
        ("Bo", "glhf")
    );
    let public_chat: ChatLog = server.get(&chat, None).await.ok().json();
    assert_eq!(public_chat.messages, log.messages);

    let over: SeatView = server
        .post(&format!("{path}/resign"), Some(&bo), Value::Null)
        .await
        .ok()
        .json();
    assert!(!over.view.game.running);
    assert_eq!(over.meta.ended.as_deref(), Some("resigned"));
    let board: Value = server.get("/api/leaderboard", None).await.json();
    assert_eq!(board["players"][0]["user"]["name"], json!("Ada"));
    let base: Value = server
        .get("/api/leaderboard?pool=base", None)
        .await
        .ok()
        .json();
    assert_eq!(base["players"], json!([]));
    // Each rated player's rating in full comes with the game's views.
    assert!(mine.meta.ratings.iter().all(Option::is_none));
    let after: SeatView = server.get(&format!("{path}/view"), Some(&ada)).await.json();
    let ratings: Vec<_> = (after.meta.users.iter().zip(&after.meta.ratings))
        .map(|(u, r)| (u.as_ref().unwrap().name.clone(), r.unwrap()))
        .collect();
    assert_eq!(ratings.len(), 2);
    for (name, r) in &ratings {
        assert_eq!((r.games, r.wins), (1, u32::from(name == "Ada")), "{name}");
        assert!(r.volatility.is_some() && r.deviation < 350.0, "{name}");
    }
    let profile: Value = server.get("/api/users/bo", None).await.json();
    assert_eq!(profile["recent"][0]["id"], json!(game));
    assert_eq!(profile["stats"], json!({ "games": 1, "wins": 0 }));
    let history: Value = server
        .get("/api/history?user=Ada&limit=1", None)
        .await
        .json();
    assert_eq!(history["games"].as_array().unwrap().len(), 1);
    let ended = history["games"][0]["ended"].as_u64().unwrap();
    assert_eq!(history["next"], ended);
    assert_eq!(history["nextId"], json!(game));
    for (suffix, count) in [
        (String::new(), 0),
        ("&afterId=a".into(), 1),
        (format!("&afterId={game}"), 0),
    ] {
        let page: Value = server
            .get(
                &format!("/api/history?user=Ada&before={ended}{suffix}"),
                None,
            )
            .await
            .json();
        assert_eq!(page["games"].as_array().unwrap().len(), count);
    }
    for (query, games) in [("venue=arena&rated=true&q=bo", 1), ("venue=official", 0)] {
        let history: Value = server
            .get(&format!("/api/history?{query}"), None)
            .await
            .json();
        assert_eq!(history["games"].as_array().unwrap().len(), games, "{query}");
    }
}

/// Answers the questions a random kingdom may ask before the first turn (Inherited deals
/// the opening hand again after asking), so that every player holds their opening hand.
async fn to_first_turn(server: &Server, path: &str, sessions: &[&str]) {
    for _ in 0..20 {
        let mut asked = None;
        for &session in sessions {
            let seat: SeatView = server
                .get(&format!("{path}/view"), Some(session))
                .await
                .json();
            if let Some(d) = seat.view.decision {
                asked = Some((session, d));
            }
        }
        let (session, d) = asked.expect("someone decides");
        if d.kind == "turn" {
            return;
        }
        let picks: Vec<u32> = (d.options.iter())
            .take(d.min.unwrap_or(1) as usize)
            .map(|o| o.index)
            .collect();
        let answer = json!({ "decision": d.id, "indices": picks });
        server
            .post(&format!("{path}/answer"), Some(session), answer)
            .await
            .ok();
    }
    panic!("no first turn after 20 setup questions");
}

#[tokio::test]
async fn onlookers_can_watch_without_an_account() {
    let server = start().await;
    let (ada, bo, cy) = (
        server.register("Ada").await,
        server.register("Bo").await,
        server.register("Cy").await,
    );
    // Base alone: no landscapes, and nothing reveals or redraws a hand before turn 1.
    for player in [&ada, &bo] {
        let allowed = "/api/settings/allowed-cards";
        (server
            .call(Method::PUT, allowed, Some(player), json!(["Base"]))
            .await)
            .ok();
    }
    server
        .post("/api/automatch", Some(&ada), Value::Null)
        .await
        .ok();
    let found: QueueStatus = server
        .post("/api/automatch", Some(&bo), Value::Null)
        .await
        .json();
    let path = format!("/api/games/{}", found.game_id.unwrap());
    to_first_turn(&server, &path, &[&ada, &bo]).await;
    let anonymous: SeatView = server.get(&format!("{path}/watch"), None).await.ok().json();
    let before: SeatView = server.get(&format!("{path}/view"), Some(&ada)).await.json();
    let watched: SeatView = server.get(&format!("{path}/watch"), Some(&cy)).await.json();
    assert_eq!(anonymous.view, watched.view);
    // A rated game's agent transcript is as open as the game.
    server.get(&format!("{path}/transcript"), None).await.ok();
    assert!(watched.view.spectating && watched.view.seat.is_none());
    assert!(watched.view.you.is_none() && watched.view.decision.is_none());
    assert_eq!(watched.view.opponents.len(), 2);
    for player in &watched.view.opponents {
        assert_eq!((player.hand.count, player.hand.unknown), (5, 0));
        assert_eq!(player.deck.unknown, 0);
        assert_eq!(player.deck.known.values().sum::<u32>(), player.deck.count);
        assert_eq!(player.owned.unknown, 0);
    }
    // Watching as a seat shows what that seat knows, with nothing to answer.
    let ada_seat = before.view.seat.unwrap();
    let as_ada: SeatView = server
        .get(&format!("{path}/watch?as={ada_seat}"), None)
        .await
        .ok()
        .json();
    assert_eq!(as_ada.view.seat, Some(ada_seat));
    assert!(as_ada.view.spectating && as_ada.view.decision.is_none());
    assert_eq!(as_ada.view.you, before.view.you);
    assert_eq!(as_ada.view.opponents[0].hand, before.view.opponents[0].hand);
    assert!(as_ada.view.opponents[0].hand.unknown > 0);
    server
        .get(&format!("{path}/watch?as=2"), None)
        .await
        .error(StatusCode::BAD_REQUEST);
    server
        .get(&format!("{path}/watch"), Some(&ada))
        .await
        .error(StatusCode::FORBIDDEN);
    let seated: SeatView = server.get(&format!("{path}/view"), Some(&ada)).await.json();
    assert!(!seated.view.spectating);
    assert_eq!(seated.view.opponents[0].hand, before.view.opponents[0].hand);
    assert!(seated.view.opponents[0].hand.unknown > 0);
    assert!(watched.deciding.is_some());
    // While the onlooker's feed is open, the players see that someone watches.
    let mut feed = server
        .http
        .get(format!("{}{path}/events", server.base))
        .send()
        .await
        .unwrap()
        .bytes_stream();
    next_change(&mut feed).await;
    let mine: SeatView = server.get(&format!("{path}/view"), Some(&ada)).await.json();
    assert_eq!(mine.meta.watchers, 1);
    let chat = path.replace("/api/games/", "/api/chat/game-");
    server
        .post(&chat, Some(&cy), json!({ "text": "nice hand" }))
        .await
        .ok();
    let changed = next_change(&mut feed).await;
    assert!(changed["chat"].as_u64().unwrap() > 0);
    let log: ChatLog = server.get(&chat, None).await.ok().json();
    assert_eq!(
        log.messages[0].kind,
        dominion_protocol::lobby::ChatKind::Watcher
    );
    // A game made private is its seats' only.
    let made: Value = server
        .post(
            "/api/games",
            None,
            json!({ "players": 2, "watchable": false }),
        )
        .await
        .ok()
        .json();
    let private = format!("/api/games/{}/watch", made["game_id"].as_str().unwrap());
    server
        .get(&private, None)
        .await
        .error(StatusCode::FORBIDDEN);
    server
        .get(&private, Some(&cy))
        .await
        .error(StatusCode::FORBIDDEN);
    // Anyone may watch one that doesn't say.
    let open: Value = server
        .post("/api/games", None, json!({ "players": 2 }))
        .await
        .ok()
        .json();
    let public = format!("/api/games/{}/watch", open["game_id"].as_str().unwrap());
    server.get(&public, Some(&cy)).await.ok();
}

#[tokio::test]
async fn stats_come_whole_or_in_two_parts_and_compressed() {
    let server = start().await;
    let whole: Value = server.get("/api/stats", None).await.ok().json();
    let mut parts: Value = server.get("/api/stats/summary", None).await.ok().json();
    parts["cards"] = server.get("/api/stats/cards", None).await.ok().json();
    assert_eq!(parts, whole);
    let reply = (server
        .http
        .get(format!("{}/api/stats/summary", server.base)))
    .header("accept-encoding", "br")
    .send()
    .await
    .unwrap();
    assert_eq!(reply.headers()["content-encoding"], "br");
    assert_eq!(reply.headers()["content-type"], "application/json");
}

#[tokio::test]
async fn anonymous_watching_works_with_guest_accounts_disabled_and_cannot_act() {
    let server = start_with(Options {
        arena: dominion_server::arena::Settings {
            guests: false,
            registration: false,
            ..Default::default()
        },
        ..Default::default()
    })
    .await;
    server
        .post("/api/auth/guest", None, Value::Null)
        .await
        .error(StatusCode::FORBIDDEN);
    let made: Value = server
        .post("/api/games", None, json!({"players":2,"watchable":true}))
        .await
        .ok()
        .json();
    let game = made["game_id"].as_str().unwrap();
    let path = format!("/api/games/{game}");
    let viewed = server.get(&format!("{path}/watch"), None).await.ok();
    assert!(!viewed.headers.contains_key("set-cookie"));
    let watched: SeatView = viewed.json();
    assert!(watched.view.spectating && watched.view.decision.is_none());
    server.get(&format!("{path}/transcript"), None).await.ok();
    server
        .get(&format!("/api/chat/game-{game}"), None)
        .await
        .ok();
    for endpoint in ["answer", "resign", "transcript"] {
        server
            .post(&format!("{path}/{endpoint}"), None, json!({}))
            .await
            .error(StatusCode::UNAUTHORIZED);
    }
    server
        .post(
            &format!("/api/chat/game-{game}"),
            None,
            json!({"text":"hello"}),
        )
        .await
        .error(StatusCode::UNAUTHORIZED);
    server
        .get("/api/me", None)
        .await
        .error(StatusCode::UNAUTHORIZED);
    let private: Value = server
        .post("/api/games", None, json!({"players":2,"watchable":false}))
        .await
        .ok()
        .json();
    let private = private["game_id"].as_str().unwrap();
    server
        .get(&format!("/api/games/{private}/transcript"), None)
        .await
        .error(StatusCode::FORBIDDEN);
    server
        .get(&format!("/api/games/{private}/events"), None)
        .await
        .error(StatusCode::UNAUTHORIZED);
    server
        .get(&format!("/api/chat/game-{private}"), None)
        .await
        .error(StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn model_control_is_seat_scoped_and_fences_the_models_existing_session() {
    use dominion_server::hub::{self, Meta, NewGame};
    let hub = Arc::new(Hub::default());
    let options = Options {
        arena: dominion_server::arena::Settings {
            admins: vec!["Director".into()],
            ..Default::default()
        },
        ..Default::default()
    };
    let server = start_with_hub(options, hub.clone()).await;
    let host = server.register("Host").await;
    let admin = server.register("Director").await;
    let outsider = server.register("Visitor").await;
    let created = hub
        .host(
            hub::config(&NewGame {
                players: 2,
                seed: Some(1),
                kingdom: vec!["Village".into()],
                ..Default::default()
            })
            .unwrap(),
            vec!["First".into(), "Second".into()],
            Meta {
                host: Some("u1".into()),
                agents: vec![true, false],
                ..Default::default()
            },
        )
        .unwrap();
    let id = &created.game_id;
    let url = format!("/api/games/{id}/model");
    let req = |action| json!({"game": id, "seat": 0, "action":action});
    let client = dominion_server::client::Client::connect(&format!("{}/mcp", server.base))
        .await
        .unwrap();
    let bind = json!({"game":id,"token":created.seats[0].token});
    assert!(client.call("join_game", bind).await.unwrap().ok);
    let prompt = req(json!({"type":"prompt","text":"Save a buy for Village."}));
    server
        .post(&url, None, prompt.clone())
        .await
        .error(StatusCode::UNAUTHORIZED);
    server
        .post(&url, Some(&outsider), prompt.clone())
        .await
        .error(StatusCode::FORBIDDEN);
    server.post(&url, Some(&host), prompt).await.ok();
    let seen: Vec<dominion_protocol::api::ModelSeat> =
        server.get(&url, Some(&outsider)).await.ok().json();
    assert!(seen.is_empty());
    // No runner offers an agent here: the request is read and reaches the arena.
    let attach = json!({"game": id, "seat": 1, "action": {"type":"attach","agent":"Astra"}});
    let refused = server.post(&url, Some(&outsider), attach).await;
    assert!(refused.error(StatusCode::BAD_REQUEST).contains("Astra"));
    let observe = || client.call("state", json!({}));
    let shown = observe().await.unwrap();
    assert!(shown.text.contains("Save a buy for Village."));
    assert!(
        !observe()
            .await
            .unwrap()
            .text
            .contains("Save a buy for Village.")
    );
    let take = req(json!({"type":"take"}));
    server
        .post(&url, Some(&host), take.clone())
        .await
        .error(StatusCode::FORBIDDEN);
    let seats: Vec<dominion_protocol::api::ModelSeat> =
        server.post(&url, Some(&admin), take).await.ok().json();
    assert_eq!(seats.len(), 1);
    let decision = seats[0]
        .playing
        .as_ref()
        .unwrap()
        .decision
        .as_ref()
        .unwrap();
    let answer = json!({"decision":decision.id,"indices":[decision.options[0].index]});
    let stale = client
        .call(
            "step",
            json!({"decision":decision.id,"indices":[decision.options[0].index],"timeout_s":0}),
        )
        .await
        .unwrap();
    assert!(
        !stale.ok && stale.text.contains("A person is playing this seat"),
        "{}",
        stale.text
    );
    let play = req(json!({"type":"answer","answer":answer}));
    server
        .post(&url, Some(&host), play.clone())
        .await
        .error(StatusCode::FORBIDDEN);
    server.post(&url, Some(&admin), play.clone()).await.ok();
    server
        .post(&url, Some(&admin), play.clone())
        .await
        .error(StatusCode::CONFLICT);
    server
        .post(&url, Some(&admin), req(json!({"type":"release"})))
        .await
        .ok();
    server
        .post(&url, Some(&admin), play)
        .await
        .error(StatusCode::CONFLICT);
    let other = json!({"game":id,"seat":1,"action":{"type":"take"}});
    server
        .post(&url, Some(&admin), other)
        .await
        .error(StatusCode::CONFLICT);
    client.close().await;
}

#[tokio::test]
async fn the_cards_an_agent_plays_are_set_by_an_admin_over_http_or_mcp() {
    use dominion_server::client::Client;
    use dominion_server::house::{FromRunner, Offer};
    use tokio::io::AsyncWriteExt;

    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agents.sock");
    let mut options = Options::default();
    options.arena.admins = vec!["Ada".into()];
    options.agent_socket = Some(socket.clone());
    let server = start_with(options).await;
    let ada = server.register("Ada").await;
    let bo = server.register("Bo").await;
    let hello = FromRunner::Hello {
        agents: vec![Offer {
            name: "TGG Search".into(),
            ..Offer::default()
        }],
    };
    let mut runner = tokio::net::UnixStream::connect(&socket).await.unwrap();
    let hello = serde_json::to_string(&hello).unwrap() + "\n";
    runner.write_all(hello.as_bytes()).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let lobby: Value = server.get("/api/lobby", None).await.ok().json();
            if lobby["house"]["agents"][0].is_object() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the runner's agent is offered");
    let path = "/api/agents/cards";
    let arcana = json!({"agent": "tgg search", "excluded": ["arcana"]});
    server
        .call(Method::PUT, path, None, arcana.clone())
        .await
        .error(StatusCode::UNAUTHORIZED);
    server
        .call(Method::PUT, path, Some(&bo), arcana.clone())
        .await
        .error(StatusCode::FORBIDDEN);
    let kept = server.call(Method::PUT, path, Some(&ada), arcana).await;
    let kept: Value = kept.ok().json();
    assert_eq!(kept, json!({"agent": "TGG Search", "excluded": ["Arcana"]}));

    let url = format!("{}/mcp", server.base);
    let tool = "set_agent_cards";
    let change = json!({"agent": "TGG Search", "excluded": ["Arcana", "Witch"]});
    let client = Client::connect_authenticated(&url, Some(bo)).await.unwrap();
    assert!(!client.call(tool, change.clone()).await.unwrap().ok);
    let lobby = client.call("lobby_state", json!({})).await.unwrap();
    assert!(
        lobby.text.contains("doesn't play Arcana)"),
        "{}",
        lobby.text
    );
    let admin = Client::connect_authenticated(&url, Some(ada))
        .await
        .unwrap();
    let set = admin.call(tool, change).await.unwrap();
    assert_eq!(set.text, "TGG Search doesn't play Arcana, Witch.");
    let lobby: Value = server.get("/api/lobby", None).await.ok().json();
    let agent = &lobby["house"]["agents"][0];
    assert_eq!(agent["excluded"], json!(["Arcana", "Witch"]));
}

#[tokio::test]
async fn leaderboard_visibility_is_shared_by_http_and_mcp_and_requires_an_admin() {
    use dominion_server::client::Client;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config/leaderboard.toml");
    let mut options = Options::default();
    options.arena.admins = vec!["Ada".into()];
    options.arena.leaderboard_file = Some(file.clone());
    let server = start_with(options).await;
    let ada = server.register("Ada").await;
    let bo = server.register("Bo").await;
    server
        .post("/api/automatch", Some(&ada), Value::Null)
        .await
        .ok();
    let found: QueueStatus = server
        .post("/api/automatch", Some(&bo), Value::Null)
        .await
        .ok()
        .json();
    let game = found.game_id.unwrap();
    server
        .post(&format!("/api/games/{game}/resign"), Some(&bo), Value::Null)
        .await
        .ok();

    let path = "/api/leaderboard/visibility";
    let hide = json!({"name":"ada", "visible":false});
    server
        .call(Method::PUT, path, None, hide.clone())
        .await
        .error(StatusCode::UNAUTHORIZED);
    server
        .call(Method::PUT, path, Some(&bo), hide.clone())
        .await
        .error(StatusCode::FORBIDDEN);
    server.call(Method::PUT, path, Some(&ada), hide).await.ok();
    let saved: toml::Value = toml::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved["hidden"][0].as_str(), Some("Ada"));
    let board: Value = server
        .get("/api/leaderboard?only=people&limit=1", None)
        .await
        .ok()
        .json();
    assert_eq!(board["players"][0]["user"]["name"], "Bo");
    assert_eq!(board["players"][0]["rank"], 1);
    let profile: Value = server.get("/api/users/Ada", None).await.ok().json();
    assert_eq!(profile["rating"]["wins"], 1);
    assert_eq!(profile["recent"][0]["id"], game);

    let url = format!("{}/mcp", server.base);
    let client = Client::connect_authenticated(&url, Some(bo)).await.unwrap();
    let all = client
        .call("leaderboard", json!({"include_hidden": true}))
        .await
        .unwrap();
    assert!(all.text.contains("[hidden]"));
    let players = &all.json.unwrap()["players"];
    assert_eq!(players[0]["user"]["name"], "Ada");
    assert_eq!(players[0]["hidden"], true);
    assert_eq!(players[1]["rank"], 2);
    let tool = "set_leaderboard_visibility";
    let restore = json!({"name":"Ada","visible":true});
    assert!(!client.call(tool, restore.clone()).await.unwrap().ok);
    let admin = Client::connect_authenticated(&url, Some(ada.clone()))
        .await
        .unwrap();
    let result = admin.call(tool, restore.clone()).await.unwrap();
    assert!(result.ok, "{}", result.text);
    let board: Value = server.get("/api/leaderboard", None).await.ok().json();
    assert_eq!(board["players"][0]["user"]["name"], "Ada");
    // Deviation grows with wall time, even between two requests.
    for field in ["rating", "volatility", "games", "wins", "ties"] {
        assert_eq!(
            board["players"][0]["rating"][field],
            players[0]["rating"][field]
        );
    }
    server
        .post("/api/auth/logout", Some(&ada), Value::Null)
        .await
        .ok();
    assert!(!admin.call(tool, restore).await.unwrap().ok);
}

#[tokio::test]
async fn rated_card_selection_requires_an_admin_even_with_an_explicit_pool() {
    let mut options = Options::default();
    options.arena.admins = vec!["Ada".into()];
    let server = start_with(options).await;
    let ada = server.register("Ada").await;
    let bo = server.register("Bo").await;
    let custom = json!({"pool":"base","rated":true,"kingdom":["Village"]});
    server
        .post("/api/tables", Some(&bo), json!({"spec":custom}))
        .await
        .error(StatusCode::FORBIDDEN);
    let table: Value = server
        .post("/api/tables", Some(&bo), json!({"spec":{"pool":"base"}}))
        .await
        .ok()
        .json();
    assert_eq!(table["spec"]["sets"], json!(["Base"]));
    let path = format!("/api/tables/{}/spec", table["id"].as_str().unwrap());
    for mut spec in [
        custom.clone(),
        json!({"slots":[]}),
        json!({"fromSets":["Base"]}),
        json!({"landscapes":["Star Chart"]}),
        json!({"removedFrom":["Base"]}),
        json!({"colonies":true}),
    ] {
        spec["rated"] = json!(true);
        server
            .call(Method::PUT, &path, Some(&bo), spec)
            .await
            .error(StatusCode::FORBIDDEN);
    }
    server.post("/api/games", Some(&bo), json!({"players":2, "agents":["A","B"], "pool":"base","rated":true,"kingdom":["Village"]})).await.error(StatusCode::FORBIDDEN);
    let t: Value = server
        .post("/api/tables", Some(&ada), json!({"spec":custom}))
        .await
        .ok()
        .json();
    assert_eq!(t["pool"], "base");
    server
        .post(
            "/api/tables",
            Some(&ada),
            json!({"spec":{"pool":"base","kingdom":["Wharf"]}}),
        )
        .await
        .error(StatusCode::BAD_REQUEST);
    server
        .post(
            "/api/tables",
            Some(&bo),
            json!({"spec":{"pool":"base","sets":["Seaside"]}}),
        )
        .await
        .error(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_admin_manages_persistent_pools_without_moving_past_games() {
    let dir = tempfile::tempdir().unwrap();
    let options = || {
        let mut options = Options::default();
        options.arena.admins = vec!["Ada".into()];
        options.arena.pools_file = Some(dir.path().join("config/pools.toml"));
        options
    };
    let server = start_with(options()).await;
    let ada = server.register("Ada").await;
    let bo = server.register("Bo").await;
    let path = "/api/leaderboard/pools";
    let original: Value = server.get(path, None).await.ok().json();
    let mut pool = json!({"id":"pool-1","name":"On the coast","sets":["Seaside","Base"]});
    let create = json!({"previous": original, "pool": pool});
    server
        .call(Method::PUT, path, Some(&bo), create.clone())
        .await
        .error(StatusCode::FORBIDDEN);
    let saved: Value = server
        .call(Method::PUT, path, Some(&ada), create.clone())
        .await
        .ok()
        .json();
    server
        .call(Method::PUT, path, Some(&ada), create)
        .await
        .error(StatusCode::CONFLICT);
    let lobby: Value = server.get("/api/lobby", None).await.ok().json();
    assert_eq!(lobby["cardPools"], saved);
    let search = json!({"pool":"pool-1"});
    server
        .post("/api/automatch", Some(&ada), search.clone())
        .await
        .ok();
    let found: QueueStatus = server
        .post("/api/automatch", Some(&bo), search.clone())
        .await
        .ok()
        .json();
    let game = found.game_id.unwrap();
    server
        .post(&format!("/api/games/{game}/resign"), Some(&bo), Value::Null)
        .await
        .ok();
    let board = "/api/leaderboard?pool=pool-1";
    let before: Value = server.get(board, None).await.ok().json();
    assert_eq!(before["players"][0]["user"]["name"], "Ada");
    let profile: Value = server.get("/api/users/Ada", None).await.ok().json();
    assert_eq!(profile["pools"][0]["pool"], "pool-1");
    let record = &profile["recent"][0];
    assert_eq!(record["pool"], "pool-1");
    for name in record["kingdom"].as_array().unwrap() {
        let card = dominion_engine::Card::from_name(name.as_str().unwrap()).unwrap();
        assert!(matches!(
            card.set(),
            dominion_engine::Set::Seaside | dominion_engine::Set::Base
        ));
    }
    let cy = server.register("Cy").await;
    server
        .post("/api/automatch", Some(&ada), search.clone())
        .await
        .ok();
    server
        .post("/api/automatch", Some(&cy), json!({"pool":"base"}))
        .await
        .ok();
    pool["name"] = json!("Coastal");
    pool["retired"] = json!(true);
    let retired: Value = server
        .call(
            Method::PUT,
            path,
            Some(&ada),
            json!({"previous":saved, "pool":pool}),
        )
        .await
        .ok()
        .json();
    server
        .post("/api/automatch", Some(&ada), search.clone())
        .await
        .error(StatusCode::BAD_REQUEST);
    let lobby: Lobby = server.get("/api/lobby", Some(&ada)).await.ok().json();
    assert!(lobby.queue.is_none());
    let lobby: Lobby = server.get("/api/lobby", Some(&cy)).await.ok().json();
    assert_eq!(
        lobby.queue.unwrap().request.pool,
        Some(dominion_protocol::lobby::Pool::Base)
    );
    let after: Value = server.get(board, None).await.ok().json();
    assert_eq!(
        after["players"][0]["rating"]["games"],
        before["players"][0]["rating"]["games"]
    );
    assert_eq!(after["players"][0]["user"]["name"], "Ada");
    let restarted = start_with(options()).await;
    assert_eq!(
        restarted.get(path, None).await.ok().json::<Value>(),
        retired
    );
    pool["retired"] = json!(false);
    pool["sets"] = json!(["Base"]);
    server
        .call(
            Method::PUT,
            path,
            Some(&ada),
            json!({"previous":retired, "pool":pool}),
        )
        .await
        .error(StatusCode::BAD_REQUEST);
    pool["sets"] = json!(["Seaside"]);
    server
        .call(
            Method::PUT,
            path,
            Some(&ada),
            json!({"previous":retired, "pool":pool}),
        )
        .await
        .ok();
    server.post("/api/automatch", Some(&ada), search).await.ok();
}
