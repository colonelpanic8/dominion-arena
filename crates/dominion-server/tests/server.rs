mod common;

use dominion_server::Options;
use dominion_server::client::{CallError, Client, Reply};
use dominion_server::hub::Hub;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

struct Server {
    url: String,
    stop: CancellationToken,
    done: JoinHandle<std::io::Result<()>>,
}

async fn start_on(addr: &str, options: Options) -> Server {
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let stop = CancellationToken::new();
    let done = tokio::spawn(dominion_server::serve(
        listener,
        Arc::new(Hub::default()),
        options,
        stop.clone(),
    ));
    Server { url, stop, done }
}

async fn start() -> (String, CancellationToken) {
    let server = start_on("127.0.0.1:0", Options::default()).await;
    (server.url, server.stop)
}

/// A server whose sessions close after `idle` without a call.
async fn start_with_idle(idle: Duration) -> Server {
    let options = Options {
        session_idle: Some(idle),
        ..Options::default()
    };
    start_on("127.0.0.1:0", options).await
}

/// A two-player game: its id and seat tokens.
async fn create(client: &Client) -> (String, Vec<String>) {
    let created = call(
        client,
        "create_game",
        json!({ "players": 2, "kingdom": ["Village"], "seed": 1 }),
    )
    .await;
    assert!(created.ok, "{}", created.text);
    let created = created.json.unwrap();
    let tokens = created["seats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["token"].as_str().unwrap().to_string())
        .collect();
    (created["game_id"].as_str().unwrap().to_string(), tokens)
}

async fn call(client: &Client, tool: &'static str, args: Value) -> Reply {
    client.call(tool, args).await.unwrap()
}

/// Plays `token`'s seat to the end, answering each decision with its first options.
async fn play_seat(client: Client, token: String, seat: u64) -> Value {
    loop {
        let reply = call(
            &client,
            "wait_for_decision",
            json!({ "token": token, "timeout_ms": 10_000 }),
        )
        .await;
        assert!(reply.ok, "{}", reply.text);
        let view = reply.json.unwrap();
        assert_eq!(view["seat"], json!(seat));
        assert_eq!(view["you"]["index"], json!(seat));
        if view["game"]["running"] == json!(false) {
            client.close().await;
            return view;
        }
        let Some(d) = view["decision"].as_object().cloned() else {
            continue;
        };
        let min = d["min"].as_u64().unwrap().max(1);
        let indices: Vec<u64> = (0..min).collect();
        let reply = call(
            &client,
            "answer",
            json!({ "token": token, "decision_id": d["id"], "indices": indices }),
        )
        .await;
        assert!(reply.ok, "{}", reply.text);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_clients_play_their_seats_to_the_end() {
    let (url, stop) = start().await;
    let a = Client::connect(&url).await.unwrap();
    let b = Client::connect(&url).await.unwrap();
    let created = call(
        &a,
        "create_game",
        json!({
            "players": 2,
            "names": ["Ada", "Bo"],
            "kingdom": ["Village", "Smithy", "Market", "Festival", "Laboratory",
                        "Woodcutter", "Gardens", "Moneylender", "Council Room", "Mine"],
            "seed": 4,
            "turn_limit": 16,
            "colonies": false,
            "shelters": false,
        }),
    )
    .await;
    assert!(created.ok, "{}", created.text);
    let created = created.json.unwrap();
    let game = created["game_id"].as_str().unwrap().to_string();
    let token = |i: usize| created["seats"][i]["token"].as_str().unwrap().to_string();

    let rejected = call(
        &b,
        "join_game",
        json!({ "game_id": game, "token": "guess" }),
    )
    .await;
    assert!(!rejected.ok);
    assert!(!call(&b, "view", json!({ "token": "guess" })).await.ok);
    assert!(!call(&b, "view", json!({})).await.ok);
    let joined = call(
        &b,
        "join_game",
        json!({ "game_id": game, "token": token(1) }),
    )
    .await;
    assert!(joined.ok, "{}", joined.text);
    let theirs = &joined.json.unwrap()["opponents"][0]["hand"];
    assert_eq!(theirs["count"], 5);
    assert_eq!(theirs["known"]["Copper"], 2);
    assert_eq!(theirs["unknown"], 3);
    let bound = call(&b, "view", json!({})).await;
    assert!(bound.text.contains("YOU P2: Bo"), "{}", bound.text);

    let view = call(&a, "view", json!({ "token": token(0) })).await;
    assert!(view.text.contains("YOU P1: Ada"), "{}", view.text);
    let view = view.json.unwrap();
    let id = view["decision"]["id"].as_str().unwrap().to_string();
    let options = view["decision"]["options"].as_array().unwrap().len();

    let out_of_turn = call(
        &b,
        "answer",
        json!({ "token": token(1), "decision_id": id, "indices": [0] }),
    )
    .await;
    assert!(!out_of_turn.ok);
    assert!(
        out_of_turn.text.contains("not deciding"),
        "{}",
        out_of_turn.text
    );
    for (decision, indices) in [
        ("d999", json!([0])),
        (id.as_str(), json!([options])),
        (id.as_str(), json!([-1])),
    ] {
        let bad = call(
            &a,
            "answer",
            json!({ "token": token(0), "decision_id": decision, "indices": indices }),
        )
        .await;
        assert!(!bad.ok);
        assert!(bad.text.starts_with("rejected:"), "{}", bad.text);
        assert!(bad.text.contains("there is no option") || decision == "d999");
    }

    let seat_a = tokio::spawn(play_seat(a, token(0), 0));
    let seat_b = tokio::spawn(play_seat(b, token(1), 1));
    let (end_a, end_b) = tokio::try_join!(seat_a, seat_b).expect("a seat failed");
    assert_eq!(end_a["game"]["result"], end_b["game"]["result"]);
    assert_eq!(
        end_a["game"]["result"]["players"].as_array().unwrap().len(),
        2
    );

    let card = Client::connect(&url).await.unwrap();
    let moat = call(&card, "card", json!({ "name": "moat" })).await;
    assert!(
        moat.text.starts_with("Moat | Action - Reaction"),
        "{}",
        moat.text
    );
    let games = call(&card, "list_games", json!({})).await;
    assert!(games.text.contains(&game) && !games.text.contains(&token(0)));
    card.close().await;
    stop.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn arguments_a_tool_does_not_take_are_refused() {
    let (url, stop) = start().await;
    let client = Client::connect(&url).await.unwrap();
    let (game, tokens) = create(&client).await;
    for (tool, unknown, args) in [
        (
            "create_game",
            "kingdoms",
            json!({ "players": 2, "kingdoms": ["Village"] }),
        ),
        (
            "create_game",
            "turnLimit",
            json!({ "players": 2, "turnLimit": 3 }),
        ),
        (
            "join_game",
            "seat",
            json!({ "game_id": game, "token": tokens[0], "seat": 0 }),
        ),
        ("view", "fmt", json!({ "token": tokens[0], "fmt": "json" })),
        (
            "wait_for_decision",
            "timeout",
            json!({ "token": tokens[1], "timeout": 5 }),
        ),
        (
            "answer",
            "index",
            json!({ "token": tokens[0], "decision_id": "d1", "index": 0 }),
        ),
        (
            "answer",
            "ways",
            json!({ "token": tokens[0], "decision_id": "d1", "way": "none", "ways": "none" }),
        ),
        ("card", "set", json!({ "name": "Moat", "set": "Base" })),
        ("list_games", "running", json!({ "running": true })),
    ] {
        let refused = call(&client, tool, args).await;
        assert!(!refused.ok, "{tool} took `{unknown}`");
        assert!(
            refused.text.contains(&format!("unknown field `{unknown}`")),
            "{tool}: {}",
            refused.text
        );
    }
    let games = call(&client, "list_games", json!({})).await;
    assert_eq!(games.json.unwrap()["games"].as_array().unwrap().len(), 1);
    client.close().await;
    stop.cancel();
}

/// The index of the first option of `d` that `wanted` accepts.
fn option(d: &Value, wanted: impl Fn(&Value) -> bool) -> Option<u64> {
    d["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| wanted(o))?["index"]
        .as_u64()
}

/// Seat 0 plays only Treasures and buys Laboratories; seat 1 does nothing. Returns seat
/// 0's next Action phase decision that offers to play a Laboratory.
async fn until_laboratory(client: &Client, tokens: &[String]) -> Value {
    for _ in 0..1000 {
        for (seat, token) in tokens.iter().enumerate() {
            let view = call(client, "view", json!({ "token": token }))
                .await
                .json
                .unwrap();
            let d = &view["decision"];
            if d.is_null() {
                continue;
            }
            let play_lab = |o: &Value| o["action"] == "play" && o["card"] == "Laboratory";
            let index = if d["kind"] != "turn" {
                0
            } else if seat == 0 && d["phase"] == "action" {
                if option(d, play_lab).is_some() {
                    return d.clone();
                }
                option(d, |o| o["action"] == "end-phase").unwrap()
            } else if seat == 0 {
                option(d, |o| o["action"] == "play")
                    .or_else(|| option(d, |o| o["card"] == "Laboratory" && o["action"] == "buy"))
                    .or_else(|| option(d, |o| o["action"] == "end-phase"))
                    .unwrap()
            } else {
                option(d, |o| o["action"] == "end-phase").unwrap()
            };
            let answer = json!({ "token": token, "decision_id": d["id"], "indices": [index] });
            assert!(call(client, "answer", answer).await.ok);
        }
    }
    panic!("seat 0 never gets to play a Laboratory");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answer_takes_the_way_question_in_advance() {
    let (url, stop) = start().await;
    let client = Client::connect(&url).await.unwrap();
    let created = call(
        &client,
        "create_game",
        json!({
            "players": 2,
            "kingdom": ["Laboratory"],
            "landscapes": ["Way of the Mouse", "Way of the Ox"],
            "seed": 2,
            "colonies": false,
            "shelters": false,
        }),
    )
    .await;
    let created = created.json.unwrap();
    let tokens: Vec<String> = (0..2)
        .map(|i| created["seats"][i]["token"].as_str().unwrap().to_string())
        .collect();
    let d = until_laboratory(&client, &tokens).await;
    assert!(
        d["prompt"]
            .as_str()
            .unwrap()
            .ends_with(dominion_agent::WAY_HINT),
        "{}",
        d["prompt"]
    );
    let lab = option(&d, |o| o["card"] == "Laboratory").unwrap();
    let answer = |way: &str| json!({ "token": tokens[0], "decision_id": d["id"], "indices": [lab], "way": way });
    let typo = call(&client, "answer", answer("Way of the Moose")).await;
    assert!(!typo.ok);
    assert!(
        typo.text.starts_with("rejected: way \"Way of the Moose\""),
        "{}",
        typo.text
    );
    let absent = call(&client, "answer", answer("Way of the Mole")).await;
    assert!(!absent.ok);
    assert!(absent.text.contains("not in this game"), "{}", absent.text);

    let played = call(&client, "answer", answer("none")).await;
    assert!(played.ok, "{}", played.text);
    let view = played.json.unwrap();
    assert_eq!(view["decision"]["kind"], "turn");
    assert!(!played.text.contains("not offered"));

    // The different card played by Way of the Mouse gets its own Way question.
    let d = until_laboratory(&client, &tokens).await;
    let lab = option(&d, |o| o["card"] == "Laboratory").unwrap();
    let mouse = json!({
        "token": tokens[0], "decision_id": d["id"], "indices": [lab], "way": "Way of the Mouse"
    });
    let reply = call(&client, "answer", mouse).await;
    assert!(reply.ok, "{}", reply.text);
    assert!(!reply.text.contains("not offered"), "{}", reply.text);
    let open = &reply.json.unwrap()["decision"];
    assert!(
        open["prompt"]
            .as_str()
            .unwrap()
            .contains("use a Way instead")
    );
    assert_ne!(open["source"], "Laboratory");
    client.close().await;
    stop.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_join_lasts_until_its_session_ends() {
    let server = start_with_idle(Duration::from_secs(3)).await;
    let client = Client::connect(&server.url).await.unwrap();
    let (game, tokens) = create(&client).await;
    let join = json!({ "game_id": game, "token": tokens[0] });
    assert!(call(&client, "join_game", join.clone()).await.ok);
    assert!(call(&client, "view", json!({})).await.ok);

    // The idle session is closed; the client starts another without saying so.
    sleep(Duration::from_secs(5)).await;
    let unbound = call(&client, "view", json!({})).await;
    assert!(!unbound.ok);
    assert!(unbound.text.contains("join_game again"), "{}", unbound.text);
    assert!(
        call(&client, "view", json!({ "token": tokens[0] }))
            .await
            .ok
    );
    assert!(call(&client, "join_game", join).await.ok);
    assert!(call(&client, "view", json!({})).await.ok);
    client.close().await;
    server.stop.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_ends_before_its_session_would() {
    let server = start_with_idle(Duration::from_secs(2)).await;
    let client = Client::connect(&server.url).await.unwrap();
    let (_, tokens) = create(&client).await;
    let waiting = client.call(
        "wait_for_decision",
        json!({ "token": tokens[1], "timeout_ms": 30_000 }),
    );
    let waited = timeout(Duration::from_secs(10), waiting)
        .await
        .expect("the wait outlived its session and was never answered")
        .unwrap();
    assert!(waited.ok, "{}", waited.text);
    assert_eq!(waited.json.unwrap()["decision"], Value::Null);
    client.close().await;
    server.stop.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_fails_when_the_server_goes_away() {
    let server = start_on("127.0.0.1:0", Options::default()).await;
    let client = Client::connect(&server.url).await.unwrap();
    let (_, tokens) = create(&client).await;
    let waiting = tokio::spawn(async move {
        let wait = json!({ "token": tokens[1], "timeout_ms": 60_000 });
        client.call("wait_for_decision", wait).await
    });
    sleep(Duration::from_millis(500)).await;
    server.stop.cancel();
    timeout(Duration::from_secs(5), server.done)
        .await
        .expect("the server shuts down")
        .unwrap()
        .unwrap();
    let outcome = timeout(Duration::from_secs(20), waiting)
        .await
        .expect("the call neither returned nor failed after the server was gone")
        .unwrap();
    assert!(matches!(outcome, Err(CallError::Lost(_))), "{outcome:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_on_ipv6_loopback_is_reached_at_its_bracketed_address() {
    if tokio::net::TcpListener::bind("[::1]:0").await.is_err() {
        return;
    }
    let server = start_on("[::1]:0", Options::default()).await;
    assert!(server.url.starts_with("http://[::1]:"), "{}", server.url);
    let client = Client::connect(&server.url).await.unwrap();
    assert!(call(&client, "list_games", json!({})).await.ok);
    client.close().await;
    server.stop.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steps_play_a_turn_and_stop_where_the_seat_must_wait() {
    let (url, stop) = start().await;
    let client = Client::connect(&url).await.unwrap();
    let (_, tokens) = create(&client).await;
    let steps = |token: &str, steps: &str| json!({ "token": token, "steps": steps });
    // The first seat's whole turn in one call: it ends on the other seat's turn.
    let reply = call(
        &client,
        "steps",
        steps(&tokens[0], "treasures; buy Silver; next"),
    )
    .await;
    assert!(reply.ok, "{}", reply.text);
    assert!(
        reply.text.contains("DONE") && reply.text.contains("P1 buys Silver"),
        "{}",
        reply.text
    );
    assert!(!reply.text.contains("STOPPED"), "{}", reply.text);
    // Out of turn, a step stops and says whose decision it is.
    let reply = call(&client, "steps", steps(&tokens[0], "treasures")).await;
    assert!(
        reply.text.contains("STOPPED") && reply.text.contains("P2's decision"),
        "{}",
        reply.text
    );
    let reply = call(
        &client,
        "steps",
        steps(&tokens[1], "treasures; buy Village; next"),
    )
    .await;
    assert!(reply.text.contains("P2 buys Village"), "{}", reply.text);
    // A step that can't be done keeps what came before it.
    let reply = call(
        &client,
        "steps",
        steps(&tokens[0], "treasures; buy Province; next"),
    )
    .await;
    assert!(
        reply.text.contains("STOPPED at \"buy Province\""),
        "{}",
        reply.text
    );
    let view = call(
        &client,
        "view",
        json!({ "token": tokens[0], "format": "json" }),
    )
    .await;
    let view = view.json.unwrap();
    assert_eq!(view["turn"]["phase"], json!("buy"));
    assert!(view["turn"]["coins"].as_u64().unwrap() > 0);
    let reply = call(&client, "steps", steps(&tokens[0], "dance")).await;
    assert!(
        !reply.ok && reply.text.contains("not a step"),
        "{}",
        reply.text
    );
    client.close().await;
    stop.cancel();
}

#[test]
fn card_text_shows_costs_as_views_do() {
    let head = |name: &str| {
        let entry = dominion_agent::glossary(name).unwrap();
        let text = dominion_server::card_text(&entry);
        text.lines().next().unwrap().to_string()
    };
    assert_eq!(head("Smithy"), "Smithy | Action | $4 | Base");
    assert_eq!(head("Copper"), "Copper | Treasure | $0 | Base");
    assert_eq!(head("Transmute"), "Transmute | Action | P | Alchemy");
    assert_eq!(head("Golem"), "Golem | Action | $4P | Alchemy");
    assert_eq!(head("Engineer"), "Engineer | Action | 4D | Empires");
    assert_eq!(head("Fortune"), "Fortune | Treasure | $8 + 8D | Empires");
}

#[tokio::test]
async fn joining_includes_card_reference_and_views_can_request_it_again() {
    let (url, stop) = start().await;
    let client = Client::connect(&url).await.unwrap();
    let created = call(
        &client,
        "create_game",
        json!({"players": 2, "kingdom": ["Page", "Castles", "Encampment"], "seed": 11}),
    )
    .await;
    assert!(created.ok, "{}", created.text);
    let created = created.json.unwrap();
    let joined = call(
        &client,
        "join_game",
        json!({"game_id": created["game_id"], "token": created["seats"][0]["token"]}),
    )
    .await;
    assert!(joined.ok, "{}", joined.text);
    for name in ["Page", "Champion", "King's Castle", "Plunder"] {
        assert!(
            joined
                .text
                .lines()
                .any(|line| line.trim_start().starts_with(&format!("{name} |"))),
            "{name}: {}",
            joined.text
        );
    }
    let view = call(&client, "view", json!({})).await;
    assert!(!view.text.contains("=== CARD & PILE REFERENCE ==="));
    let reference = call(&client, "view", json!({"include_cards": true})).await;
    assert!(reference.text.contains("=== CARD & PILE REFERENCE ==="));
    assert_eq!(view.json, reference.json);
    let reference = call(
        &client,
        "view",
        json!({"include_cards": true, "format": "json"}),
    )
    .await;
    assert!(reference.ok, "{}", reference.text);
    let mut values = serde_json::Deserializer::from_str(&reference.text).into_iter::<Value>();
    let cards = values.next().unwrap().unwrap();
    assert!(
        cards["cards"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "Champion")
    );
    assert_eq!(values.next().unwrap().unwrap(), reference.json.unwrap());
    assert!(values.next().is_none());
    let joined_again = call(
        &client,
        "join_game",
        json!({"game_id": created["game_id"], "token": created["seats"][0]["token"]}),
    )
    .await;
    assert!(joined_again.text.contains("=== CARD & PILE REFERENCE ==="));
    client.close().await;
    stop.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_agents_sign_in_and_are_matched() {
    let (url, stop) = start().await;
    let a = Client::connect(&url).await.unwrap();
    let b = Client::connect(&url).await.unwrap();
    let unsigned = call(&a, "find_match", json!({})).await;
    assert!(
        !unsigned.ok && unsigned.text.contains("sign_in"),
        "{}",
        unsigned.text
    );
    let ada = call(&a, "sign_in", json!({ "name": "Ada" })).await;
    assert!(ada.ok, "{}", ada.text);
    assert_eq!(ada.json.unwrap()["user"]["kind"], json!("guest"));
    assert!(call(&b, "sign_in", json!({ "name": "Bo" })).await.ok);
    let taken = call(&b, "sign_in", json!({ "name": "ada" })).await;
    assert!(!taken.ok && taken.text.contains("taken"), "{}", taken.text);
    let bad_key = call(&b, "sign_in", json!({ "api_key": "dk_nope" })).await;
    assert!(!bad_key.ok, "{}", bad_key.text);

    let alone = call(&a, "find_match", json!({ "timeout_ms": 50 })).await;
    assert!(
        alone.ok && alone.text.contains("Still searching"),
        "{}",
        alone.text
    );
    // Only people will do: Bo, an agent, is not one.
    let picky = call(
        &b,
        "find_match",
        json!({ "opponents": "humans", "timeout_ms": 50 }),
    )
    .await;
    assert!(picky.text.contains("Still searching"), "{}", picky.text);
    let found = call(
        &b,
        "find_match",
        json!({ "opponents": "any", "timeout_ms": 5000 }),
    )
    .await;
    assert!(
        found.ok && found.text.contains("you are Bo"),
        "{}",
        found.text
    );
    assert!(found.text.contains("=== CARD & PILE REFERENCE ==="));
    let seat = found.json.unwrap()["seat"].as_u64().unwrap();
    let mine = call(&a, "find_match", json!({ "timeout_ms": 5000 })).await;
    assert!(
        mine.ok && mine.text.contains("you are Ada"),
        "{}",
        mine.text
    );
    assert!(mine.text.contains("=== CARD & PILE REFERENCE ==="));
    assert_eq!(mine.json.unwrap()["seat"], json!(1 - seat));

    // The sessions are joined to their seats: no token needed.
    let gone = call(&a, "resign", json!({})).await;
    assert!(gone.ok, "{}", gone.text);
    let view = call(&b, "view", json!({})).await.json.unwrap();
    assert_eq!(view["game"]["running"], json!(false));
    assert_eq!(view["game"]["result"]["reason"], json!("resigned"));
    let again = call(&a, "resign", json!({})).await;
    assert!(!again.ok && again.text.contains("over"), "{}", again.text);
    // The finished game is no answer to a new search.
    let next = call(&a, "find_match", json!({ "timeout_ms": 50 })).await;
    assert!(
        next.ok && next.text.contains("Still searching"),
        "{}",
        next.text
    );
    a.close().await;
    b.close().await;
    stop.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_sits_down_at_a_table_and_plays_when_it_starts() {
    let (url, stop) = start().await;
    let host = Client::connect(&url).await.unwrap();
    let agent = Client::connect(&url).await.unwrap();
    assert!(call(&host, "sign_in", json!({ "name": "Host" })).await.ok);
    assert!(call(&agent, "sign_in", json!({ "name": "Agent" })).await.ok);
    assert_eq!(
        call(&host, "list_tables", json!({})).await.text,
        "No tables."
    );
    // Two agents at one table: the first to sit waits for the second.
    let base = url.trim_end_matches("/mcp");
    let http = common::http_client();
    let made = http
        .post(format!("{base}/api/auth/guest"))
        .body(r#"{"name": "Web"}"#)
        .send()
        .await
        .unwrap();
    let cookie = made.headers()["set-cookie"].to_str().unwrap().to_string();
    let session = cookie
        .split(';')
        .next()
        .unwrap()
        .split_once('=')
        .unwrap()
        .1
        .to_string();
    let table: Value = http
        .post(format!("{base}/api/tables"))
        .bearer_auth(&session)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = table["id"].as_str().unwrap().to_string();
    let listed = call(&agent, "list_tables", json!({})).await;
    assert!(
        listed.text.contains("host Web") && listed.text.contains("open"),
        "{}",
        listed.text
    );
    let seated = call(
        &agent,
        "join_table",
        json!({ "table_id": id, "timeout_ms": 50 }),
    )
    .await;
    assert!(
        seated.ok && seated.text.contains("Seated and ready"),
        "{}",
        seated.text
    );
    let ready = http
        .post(format!("{base}/api/tables/{id}/ready"))
        .bearer_auth(&session)
        .body(r#"{"ready": true}"#)
        .send()
        .await
        .unwrap();
    assert!(ready.status().is_success());
    let started = call(&agent, "wait_for_game", json!({ "timeout_ms": 5000 })).await;
    assert!(
        started.ok && started.text.contains("you are Agent"),
        "{}",
        started.text
    );
    assert!(call(&agent, "view", json!({})).await.ok);
    host.close().await;
    agent.close().await;
    stop.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_address_makes_only_so_many_guests_over_mcp() {
    let server = start_on("127.0.0.1:0", Options::default()).await;
    let client = Client::connect(&server.url).await.unwrap();
    let mut made = 0;
    for _ in 0..25 {
        made += usize::from(call(&client, "sign_in", json!({})).await.ok);
    }
    assert_eq!(made, 20);
    let refused = call(&client, "sign_in", json!({})).await;
    assert!(refused.text.contains("too many"), "{}", refused.text);
    client.close().await;
    server.stop.cancel();
    let _ = server.done.await;
}

#[tokio::test]
async fn a_clocked_games_views_say_each_seats_time() {
    let (url, stop) = start().await;
    let client = Client::connect(&url).await.unwrap();
    let created = call(
        &client,
        "create_game",
        json!({"players": 2, "kingdom": ["Village"], "seed": 1, "clock": {"initial": 600, "increment": 10}}),
    )
    .await;
    assert!(created.ok, "{}", created.text);
    let token = created.json.unwrap()["seats"][1]["token"].clone();
    let state = call(&client, "state", json!({ "token": token })).await;
    assert!(state.ok, "{}", state.text);
    let clock = &state.json.unwrap()["clock"];
    assert_eq!(clock["running"], 0);
    assert_eq!(clock["left"][1], 600_000);
    assert_eq!(clock["increment"], 10_000);
    assert!(
        state.text.contains("CLOCK P1 10:") && state.text.contains("· you 10:00"),
        "{}",
        state.text
    );
    stop.cancel();
}
