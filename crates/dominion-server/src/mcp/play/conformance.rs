//! What a seat keeps whichever backend has its game, checked on each through the tools.

use super::{LogParams, Play, PlaySeat, Presentation, StepParams, TurnsParams};
use crate::hub::{Hub, PlayObservation, Seat};
use crate::mcp::ArenaSeat;
use dominion_agent::{Answer, Answered, GlossaryEntry, LogEntry, WayChoice};
use dominion_protocol::api::NewGame;
use rmcp::model::{CallToolResult, ContentBlock};
use std::sync::Mutex;
use std::time::Duration;

fn text(result: &CallToolResult) -> String {
    let lines = result.content.iter().filter_map(|c| match c {
        ContentBlock::Text(t) => Some(t.text.clone()),
        _ => None,
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn failed(result: &CallToolResult) -> bool {
    result.is_error == Some(true)
}

fn open(seat: &impl PlaySeat) -> Option<String> {
    let (_, observation) = seat.observe().unwrap().unwrap();
    observation.view.decision.map(|d| d.id)
}

/// A seat with a decision open, on a log of at least two turns.
async fn keeps_the_contract(seat: &impl PlaySeat) {
    let shown = Mutex::new(Presentation::default());
    let play = Play {
        seat,
        shown: &shown,
        clock_cues: true,
        note_cues: false,
        prompts_seen: None,
    };
    let state = play.observation(true);
    assert!(!failed(&state), "{}", text(&state));
    assert!(text(&state).starts_with("STATUS game "), "{}", text(&state));
    let view = &state.structured_content.as_ref().unwrap()["view"];
    let id = view["decision"]["id"].as_str().unwrap().to_string();
    assert_eq!(open(seat), Some(id.clone()));

    let step = |decision: &str, indices: Vec<i64>, expect: Option<Vec<&str>>| StepParams {
        token: None,
        decision: decision.into(),
        indices: Some(indices),
        name: None,
        expect: expect.map(|e| e.into_iter().map(String::from).collect()),
        way: None,
        then_play: None,
        then: None,
        timeout_s: Some(0),
        why: None,
        plan: None,
        standing: None,
        read: None,
    };
    for (params, why) in [
        (step("stale", vec![0], None), "decision stale is not open"),
        (step(&id, vec![0], Some(vec!["no such"])), "not \"no such\""),
        (step(&id, vec![0], Some(vec![])), "one entry per index"),
        (step(&id, vec![-1], None), "nonnegative"),
        (step(&id, vec![99], None), "option 99 does not exist"),
    ] {
        let refused = play.step(params).await;
        let said = text(&refused);
        assert!(failed(&refused) && said.starts_with("REJECTED: "), "{said}");
        assert!(said.contains(why), "{said}");
        assert!(said.contains(&format!("\nDECISION {id}")), "{said}");
        assert_eq!(
            open(seat),
            Some(id.clone()),
            "a refused answer changed the game"
        );
    }

    let log = play.log(&LogParams {
        after: Some(0),
        limit: Some(2),
    });
    let entries = log.structured_content.as_ref().unwrap()["log"].clone();
    let entries: Vec<LogEntry> = serde_json::from_value(entries).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries[0].seq > 0 && entries[0].seq < entries[1].seq);
    let lines: Vec<String> = (entries.iter())
        .map(|e| format!("  {}: {}", e.seq, e.text))
        .collect();
    assert_eq!(text(&log), format!("LOG\n{}", lines.join("\n")));

    let turns = play.turns(&TurnsParams {
        player: None,
        from: None,
        to: None,
        last: None,
        detail: false,
    });
    let said = text(&turns);
    assert!(said.starts_with("TURNS\n  ["), "{said}");
    let summaries = &turns.structured_content.as_ref().unwrap()["turns"];
    assert_eq!(
        summaries.as_array().unwrap().len(),
        said.lines().count() - 1
    );
}

fn arena_game(hub: &Hub) -> Seat {
    let created = hub
        .create(&NewGame {
            players: 2,
            kingdom: ["Village", "Smithy", "Market", "Militia", "Moat"]
                .map(String::from)
                .to_vec(),
            seed: Some(7),
            ..Default::default()
        })
        .unwrap();
    hub.claim(&created.game_id, &created.seats[0].token)
        .unwrap()
}

fn arena_seat<'a>(hub: &'a Hub, seat: &Seat) -> ArenaSeat<'a> {
    ArenaSeat {
        hub,
        seat: seat.clone(),
        max_wait: Duration::from_secs(1),
    }
}

#[tokio::test]
async fn an_arena_seat_keeps_the_contract() {
    let hub = Hub::default();
    let seat = arena_game(&hub);
    // Two turns pass, so the log has turns to tell.
    for _ in 0..2 {
        let (view, ..) = hub.view(&seat).unwrap();
        let d = view.decision.unwrap();
        let end = d.options.iter().find(|o| o.action == "end-phase").unwrap();
        hub.answer(&seat, &Answer::indices(d.id.clone(), vec![end.index]))
            .unwrap();
        let other = Seat {
            seat: dominion_engine::PlayerId(1),
            ..seat.clone()
        };
        let (view, ..) = hub.view(&other).unwrap();
        let d = view.decision.unwrap();
        let end = d.options.iter().find(|o| o.action == "end-phase").unwrap();
        hub.answer(&other, &Answer::indices(d.id.clone(), vec![end.index]))
            .unwrap();
    }
    keeps_the_contract(&arena_seat(&hub, &seat)).await;
}

/// Plays seat 0's game on until it may play a Laboratory, and returns that decision.
fn until_laboratory(hub: &Hub, seat: &Seat) -> dominion_agent::AgentDecision {
    let play_lab = |o: &&dominion_agent::AgentOption| {
        o.action == "play" && o.card.as_deref() == Some("Laboratory")
    };
    for _ in 0..1000 {
        for p in 0..2 {
            let at = Seat {
                seat: dominion_engine::PlayerId(p),
                ..seat.clone()
            };
            let Some(d) = hub.view(&at).unwrap().0.decision else {
                continue;
            };
            let find = |f: &dyn Fn(&dominion_agent::AgentOption) -> bool| {
                d.options.iter().find(|o| f(o)).map(|o| o.index)
            };
            let end = |o: &dominion_agent::AgentOption| o.action == "end-phase";
            let index = if d.kind != "turn" {
                d.options[0].index
            } else if p == 0 && d.phase.as_deref() == Some("action") {
                if d.options.iter().any(|o| play_lab(&o)) {
                    return d;
                }
                find(&end).unwrap()
            } else if p == 0 {
                find(&|o| o.action == "play")
                    .or_else(|| {
                        find(&|o| o.action == "buy" && o.card.as_deref() == Some("Laboratory"))
                    })
                    .or_else(|| find(&end))
                    .unwrap()
            } else {
                find(&end).unwrap()
            };
            hub.answer(&at, &Answer::indices(d.id.clone(), vec![index]))
                .unwrap();
        }
    }
    panic!("seat 0 never gets to play a Laboratory");
}

#[tokio::test]
async fn step_answers_the_way_question_with_the_play() {
    let hub = Hub::default();
    let created = hub
        .create(&NewGame {
            players: 2,
            kingdom: vec!["Laboratory".into()],
            landscapes: vec!["Way of the Ox".into()],
            seed: Some(2),
            colonies: Some(false),
            shelters: Some(false),
            ..Default::default()
        })
        .unwrap();
    let seat = hub
        .claim(&created.game_id, &created.seats[0].token)
        .unwrap();
    let d = until_laboratory(&hub, &seat);
    let lab = d
        .options
        .iter()
        .find(|o| o.action == "play" && o.card.as_deref() == Some("Laboratory"))
        .unwrap()
        .index;
    let arena = arena_seat(&hub, &seat);
    let shown = Mutex::new(Presentation::default());
    let play = Play {
        seat: &arena,
        shown: &shown,
        clock_cues: true,
        note_cues: false,
        prompts_seen: None,
    };
    let step = |way: &str| StepParams {
        token: None,
        decision: d.id.clone(),
        indices: Some(vec![i64::from(lab)]),
        name: None,
        expect: None,
        way: Some(way.into()),
        then_play: None,
        then: None,
        timeout_s: Some(0),
        why: None,
        plan: None,
        standing: None,
        read: None,
    };
    for (way, said) in [
        ("Way of the Moose", "neither \"none\" nor the name of a Way"),
        ("Way of the Mole", "not in this game"),
    ] {
        let refused = play.step(step(way)).await;
        assert!(failed(&refused), "{}", text(&refused));
        assert!(text(&refused).contains(said), "{}", text(&refused));
        assert_eq!(open(&arena), Some(d.id.clone()));
    }
    let played = play.step(step("Way of the Ox")).await;
    assert!(!failed(&played), "{}", text(&played));
    let (view, ..) = hub.view(&seat).unwrap();
    let next = view.decision.unwrap();
    assert_eq!(next.kind, "turn", "{}", next.prompt);
    assert_eq!(view.turn.actions, Some(2), "Way of the Ox gave +2 Actions");
}

#[tokio::test]
async fn an_official_seat_keeps_the_contract() {
    let entry = |seq, kind: &str, text: &str| LogEntry {
        seq,
        kind: kind.into(),
        player: Some((seq / 2 % 2) as u8),
        card: None,
        text: text.into(),
    };
    let logs = vec![
        entry(0, "turn-start", "fixture-42 starts turn 1"),
        entry(1, "played", "fixture-42 plays a Copper"),
        entry(2, "turn-start", "fixture--2 starts turn 1"),
        entry(3, "played", "fixture--2 plays a Copper"),
    ];
    let (_directory, client) = crate::online::fixture_client(logs);
    let seat = crate::online::Session::new(client);
    keeps_the_contract(&seat).await;

    // Its Ways are options of the decision itself, so a pre-answer is refused unsent.
    let shown = Mutex::new(Presentation::default());
    let id = open(&seat).unwrap();
    let way = Play {
        seat: &seat,
        shown: &shown,
        clock_cues: true,
        note_cues: false,
        prompts_seen: None,
    }
    .step(StepParams {
        token: None,
        decision: id.clone(),
        indices: Some(vec![1]),
        name: None,
        expect: None,
        way: Some("none".into()),
        then_play: None,
        then: None,
        timeout_s: Some(0),
        why: None,
        plan: None,
        standing: None,
        read: None,
    })
    .await;
    assert!(failed(&way), "{}", text(&way));
    assert!(text(&way).contains("REJECTED: a dominion.games decision offers its Ways"));
    assert_eq!(open(&seat), Some(id));

    // An answer the checks let through is the backend's to refuse: here it can't be sent.
    let shown = Mutex::new(Presentation::default());
    let id = open(&seat).unwrap();
    let sent = Play {
        seat: &seat,
        shown: &shown,
        clock_cues: true,
        note_cues: false,
        prompts_seen: None,
    }
    .step(StepParams {
        token: None,
        decision: id,
        indices: Some(vec![1]),
        name: None,
        expect: None,
        way: None,
        then_play: None,
        then: None,
        timeout_s: Some(0),
        why: None,
        plan: None,
        standing: None,
        read: None,
    })
    .await;
    assert!(
        failed(&sent) && text(&sent).contains("connection closed"),
        "{}",
        text(&sent)
    );
    assert_eq!(open(&seat), None);
}

/// Relay one answer at a time, with a hook in the gap before observing the next one.
struct Relayed<'a>(ArenaSeat<'a>, fn(&ArenaSeat<'_>));

impl PlaySeat for Relayed<'_> {
    fn observe(&self) -> Result<Option<(Seat, PlayObservation)>, String> {
        self.0.observe()
    }
    async fn answer(
        &self,
        answer: &Answer,
        expect: Option<&[String]>,
        way: Option<WayChoice>,
    ) -> Result<Option<String>, String> {
        self.0.answer(answer, expect, way).await
    }
    async fn answer_and_next(
        &self,
        answer: &Answer,
        expect: Option<&[String]>,
        way: Option<WayChoice>,
        timeout: Duration,
    ) -> Result<(Answered, Option<String>), String> {
        let next = self.0.answer_and_next(answer, expect, way, timeout).await?;
        (self.1)(&self.0);
        Ok(next)
    }
    async fn wait(&self, timeout: Duration) -> Result<(), String> {
        self.0.wait(timeout).await
    }
    fn cards(&self, names: &[String]) -> Result<Vec<GlossaryEntry>, String> {
        self.0.cards(names)
    }
    fn no_game(&self) -> String {
        self.0.no_game()
    }
}

#[tokio::test]
async fn treasures_played_one_by_one_end_where_the_tables_own_run_does() {
    let (whole, relayed) = (Hub::default(), Hub::default());
    let (a, b) = (arena_game(&whole), arena_game(&relayed));
    let whole = arena_seat(&whole, &a);
    let relayed = Relayed(arena_seat(&relayed, &b), |_| {});
    let id = open(&whole).unwrap();
    assert_eq!(open(&relayed), Some(id.clone()));
    let played = whole.play_treasures(&id).await.unwrap();
    assert!(played > 0);
    assert_eq!(relayed.play_treasures(&id).await, Ok(played));
    let view = |seat: &dyn Fn() -> PlayObservation| {
        let mut view = seat().view;
        // The decision's id counts the answers taken, which differ.
        if let Some(d) = &mut view.decision {
            d.id.clear();
        }
        view.since_last_decision.clear();
        view
    };
    assert_eq!(
        view(&|| whole.observe().unwrap().unwrap().1),
        view(&|| relayed.observe().unwrap().unwrap().1)
    );
    for seat in [open(&whole), open(&relayed)] {
        let refused = relayed.play_treasures(&seat.unwrap()).await.unwrap_err();
        assert!(refused.starts_with("REJECTED: no Treasures"), "{refused}");
    }
}

#[tokio::test]
async fn an_arena_buy_says_it_ends_treasure_plays() {
    let hub = Hub::default();
    let seat = arena_game(&hub);
    let arena = arena_seat(&hub, &seat);
    let shown = Mutex::new(Presentation::default());
    let play = Play {
        seat: &arena,
        shown: &shown,
        clock_cues: false,
        note_cues: false,
        prompts_seen: None,
    };
    let state = play.observation(true);
    let said = text(&state);
    assert!(
        said.contains("Buying anything ends your Treasure plays")
            && said.contains("Unplayed Treasures: ")
            && said.contains(" Copper ($"),
        "{said}"
    );
    let expected = serde_json::json!(arena.observe().unwrap().unwrap().1.view);
    let body = state.structured_content.as_ref().unwrap();
    assert_eq!(body["view"], expected);
    let note = &body["decisionConsequence"];
    assert_eq!(note["decisionId"], expected["decision"]["id"]);
    assert!(said.contains(note["text"].as_str().unwrap()));
    let id = note["decisionId"].as_str().unwrap();
    let step = |decision: &str, index: i64| StepParams {
        token: None,
        decision: decision.into(),
        indices: Some(vec![index]),
        name: None,
        expect: None,
        way: None,
        then_play: None,
        then: None,
        timeout_s: Some(0),
        why: None,
        plan: None,
        standing: None,
        read: None,
    };
    let waited = play.wait(Some(0)).await;
    assert_eq!(
        &waited.structured_content.unwrap()["decisionConsequence"],
        note
    );
    let refused = play.step(step("stale", 0)).await;
    assert!(failed(&refused));
    assert!(text(&refused).contains(note["text"].as_str().unwrap()));
    assert_eq!(
        &refused.structured_content.unwrap()["decisionConsequence"],
        note
    );
    let played = play
        .step(step(id, note["forgoneOptions"][0].as_i64().unwrap()))
        .await;
    assert!(!failed(&played), "{}", text(&played));
    let next = played.structured_content.unwrap();
    assert_eq!(
        next["decisionConsequence"]["decisionId"],
        next["view"]["decision"]["id"]
    );
    assert_ne!(
        next["decisionConsequence"]["decisionId"],
        note["decisionId"]
    );
}

/// Buy a few cards, then pass turns until the named cards are together in hand.
fn action_hand(hub: &Hub, seed: u64, buys: &[&str], skips: usize, way: bool) -> Seat {
    action_hand_with_meta(hub, seed, buys, skips, way, Default::default())
}

fn action_hand_with_meta(
    hub: &Hub,
    seed: u64,
    buys: &[&str],
    skips: usize,
    way: bool,
    meta: crate::hub::Meta,
) -> Seat {
    use dominion_engine::{Card::*, GameConfig, PlayerId};
    let mut config = GameConfig::new(
        2,
        vec![Village, Smithy, Chapel, Militia, Moat, Market],
        seed,
    );
    for card in buys {
        let card = dominion_engine::Card::from_name(card).unwrap();
        if !config.kingdom.contains(&card) {
            config.kingdom.push(card);
        }
    }
    if way {
        config.landscapes.push(WayOfTheOx);
    }
    let created = hub
        .host(config, vec!["One".into(), "Two".into()], meta)
        .unwrap();
    let seat = hub
        .claim(&created.game_id, &created.seats[0].token)
        .unwrap();
    let other = Seat {
        seat: PlayerId(1),
        ..seat.clone()
    };
    for turn in 0..buys.len() + skips {
        if let Some(card) = buys.get(turn) {
            let bought = hub.steps(&seat, &format!("treasures; buy {card}")).unwrap();
            assert_eq!(bought.stopped, None, "buying {card}");
        }
        if hub.view(&seat).unwrap().0.decision.is_some() {
            assert_eq!(hub.steps(&seat, "next").unwrap().stopped, None);
        }
        assert_eq!(hub.steps(&other, "next").unwrap().stopped, None);
    }
    seat
}

fn sequence(seat: &impl PlaySeat, first: &str, rest: &[&str]) -> StepParams {
    let d = seat.observe().unwrap().unwrap().1.view.decision.unwrap();
    let o = d
        .options
        .iter()
        .find(|o| o.action == "play" && o.card.as_deref() == Some(first))
        .unwrap();
    serde_json::from_value(serde_json::json!({
        "decision": d.id, "indices":[o.index], "expect":[first],
        "then_play":rest, "timeout_s":0,
    }))
    .unwrap()
}

async fn play_sequence(seat: &impl PlaySeat, params: StepParams) -> CallToolResult {
    let shown = Mutex::new(Presentation::default());
    let play = Play {
        seat,
        shown: &shown,
        clock_cues: true,
        note_cues: false,
        prompts_seen: None,
    };
    play.observation(true);
    play.step(params).await
}

#[tokio::test]
async fn a_batch_resolves_fresh_indices_and_records_each_accepted_answer() {
    let (hub, reference) = (Hub::default(), Hub::default());
    let setup = |h| action_hand(h, 5, &["Village", "Smithy", "Village"], 5, false);
    let here = arena_seat(&hub, &setup(&hub));
    let there = arena_seat(&reference, &setup(&reference));
    let result = play_sequence(&here, sequence(&here, "Village", &["Village", "Smithy"])).await;
    let said = text(&result);
    assert!(!failed(&result), "{said}");
    let value = result.structured_content.unwrap();
    let batch = &value["batch"];
    assert_eq!(
        batch["played"],
        serde_json::json!(["Village", "Village", "Smithy"]),
        "{said}"
    );
    assert_eq!(batch["remaining"], serde_json::json!([]));
    assert!(batch["stopped"].is_null());
    assert!(said.contains("BATCH played Village, Village, Smithy."));
    for (i, name) in ["Village", "Village", "Smithy"].into_iter().enumerate() {
        let p = sequence(&there, name, &[]);
        assert_eq!(batch["decisions"][i], p.decision);
        let single = play_sequence(&there, p).await;
        assert!(!failed(&single));
        assert!(single.structured_content.unwrap().get("batch").is_none());
    }
    let expected = there.observe().unwrap().unwrap().1;
    assert_eq!(value["view"], serde_json::json!(expected.view));
    assert!(batch["log"].as_array().unwrap().len() > expected.view.since_last_decision.len());
    // Each answer after the first follows the log lines of the one before it.
    let after: Vec<u64> = (batch["after"].as_array().unwrap().iter())
        .map(|seq| seq.as_u64().unwrap())
        .collect();
    assert_eq!(after.len(), 3);
    for (pair, card) in after.windows(2).zip(["Village", "Village"]) {
        assert!(
            batch["log"].as_array().unwrap().iter().any(|e| {
                let seq = e["seq"].as_u64().unwrap();
                seq > pair[0] && seq <= pair[1] && e["text"].as_str().unwrap().contains(card)
            }),
            "{batch}"
        );
    }
}

#[tokio::test]
async fn a_way_pre_answer_covers_only_the_first_card_of_a_batch() {
    let (hub, reference) = (Hub::default(), Hub::default());
    let setup = |h| action_hand(h, 1, &["Village", "Smithy"], 4, true);
    let here = arena_seat(&hub, &setup(&hub));
    let there = arena_seat(&reference, &setup(&reference));
    let mut invalid = sequence(&here, "Village", &["Smithy"]);
    let initial = invalid.decision.clone();
    invalid.way = Some("Way of the Mole".into());
    let rejected = play_sequence(&here, invalid).await;
    assert!(failed(&rejected) && text(&rejected).contains("not in this game"));
    assert_eq!(open(&here), Some(initial));

    let mut batch = sequence(&here, "Village", &["Smithy"]);
    let mut first = sequence(&there, "Village", &[]);
    for p in [&mut batch, &mut first] {
        p.way = Some("Way of the Ox".into());
    }
    let result = play_sequence(&here, batch).await;
    assert!(!failed(&result), "{}", text(&result));
    let value = result.structured_content.unwrap();
    assert_eq!(
        value["batch"]["played"],
        serde_json::json!(["Village", "Smithy"])
    );
    assert!(!failed(&play_sequence(&there, first).await));
    let single = play_sequence(&there, sequence(&there, "Smithy", &[])).await;
    assert_eq!(value["view"], single.structured_content.unwrap()["view"]);
    assert_eq!(value["view"]["decision"]["purpose"], "mode");
    assert!(
        value["view"]["decision"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["card"] == "Way of the Ox")
    );
}

#[tokio::test]
async fn malformed_batches_never_commit_the_first_action() {
    let hub = Hub::default();
    let seat = arena_seat(
        &hub,
        &action_hand(&hub, 1, &["Village", "Smithy"], 4, false),
    );
    let initial = seat.observe().unwrap().unwrap().1.view;
    for names in [
        &["Village"][..],
        &["Smithy", "Smithy"],
        &["Smihty"],
        &["Copper"],
        &["Smithy"; 7],
    ] {
        let result = play_sequence(&seat, sequence(&seat, "Village", names)).await;
        assert!(failed(&result), "{}", text(&result));
        assert_eq!(seat.observe().unwrap().unwrap().1.view, initial);
    }
    let mut params = sequence(&seat, "Village", &["Smithy"]);
    params.expect = Some(vec!["Smithy".into()]);
    assert!(failed(&play_sequence(&seat, params).await));
    let mut params = sequence(&seat, "Village", &["Smithy"]);
    params.indices = Some(vec![i64::from(
        initial
            .decision
            .as_ref()
            .unwrap()
            .options
            .iter()
            .find(|o| o.action == "end-phase")
            .unwrap()
            .index,
    )]);
    params.expect = None;
    assert!(failed(&play_sequence(&seat, params).await));
    let mut params = sequence(&seat, "Village", &["Smithy"]);
    params.decision = "stale".into();
    assert!(failed(&play_sequence(&seat, params).await));
    assert_eq!(seat.observe().unwrap().unwrap().1.view, initial);
}

#[tokio::test]
async fn a_batch_never_finds_an_extra_action_or_advances_the_buy_phase() {
    let hub = Hub::default();
    let seat = arena_seat(
        &hub,
        &action_hand(&hub, 1, &["Village", "Smithy"], 4, false),
    );
    let result = play_sequence(&seat, sequence(&seat, "Smithy", &["Village"])).await;
    let json = result.structured_content.unwrap();
    assert_eq!(json["batch"]["played"], serde_json::json!(["Smithy"]));
    assert_eq!(json["batch"]["remaining"], serde_json::json!(["Village"]));
    assert_eq!(json["view"]["decision"]["phase"], "buy");
    assert_eq!(json["view"]["you"]["hand"]["known"]["Village"], 1);
}

fn direct_model(arena: &ArenaSeat<'_>, action: dominion_protocol::api::ModelAction) {
    use crate::model_control::Standing;
    use dominion_protocol::api::ModelRequest;
    arena
        .hub
        .model_action(
            &arena.seat.game,
            "admin",
            Some(Standing::Hold),
            &ModelRequest {
                game: arena.seat.game.clone(),
                seat: 0,
                action,
            },
        )
        .unwrap();
}

#[tokio::test]
async fn low_time_only_bypasses_a_new_instruction_for_the_explicit_first_play() {
    use crate::hub::{ClockState, Meta};
    use dominion_protocol::{api::ModelAction, lobby::Clock};
    let hub = Hub::default();
    let meta = Meta {
        agents: vec![true, false],
        clock: Some(ClockState::new(Clock::new(14, 0))),
        ..Default::default()
    };
    let player = action_hand_with_meta(&hub, 1, &["Village", "Smithy"], 4, false, meta);
    let seat = arena_seat(&hub, &player);
    let shown = Mutex::new(Presentation::default());
    let play = Play {
        seat: &seat,
        shown: &shown,
        clock_cues: true,
        note_cues: false,
        prompts_seen: None,
    };
    assert!(text(&play.observation(true)).contains("LOW TIME"));
    let params = sequence(&seat, "Village", &["Smithy"]);
    direct_model(
        &seat,
        ModelAction::Prompt {
            text: "Reconsider Smithy.".into(),
        },
    );
    let result = play.step(params).await;
    assert!(
        !failed(&result) && text(&result).contains("Reconsider Smithy."),
        "{}",
        text(&result)
    );
    let value = result.structured_content.unwrap();
    assert_eq!(value["batch"]["played"], serde_json::json!(["Village"]));
    assert_eq!(
        value["view"]["decision"]["id"],
        sequence(&seat, "Smithy", &[]).decision
    );
}

#[tokio::test]
async fn a_batch_stops_on_interruption_even_when_smithy_is_still_legal() {
    use dominion_protocol::api::ModelAction;
    fn steer(arena: &ArenaSeat<'_>) {
        direct_model(
            arena,
            ModelAction::Prompt {
                text: "Leave Smithy in hand.".into(),
            },
        );
    }
    fn take(arena: &ArenaSeat<'_>) {
        direct_model(arena, ModelAction::Take);
    }
    fn undo(arena: &ArenaSeat<'_>) {
        assert!(arena.hub.undo(&arena.seat, None).unwrap());
    }
    fn race(arena: &ArenaSeat<'_>) {
        assert_eq!(
            arena
                .hub
                .steps(&arena.seat, "play Village")
                .unwrap()
                .stopped,
            None
        );
    }
    for (hook, reason) in [
        (steer as fn(&ArenaSeat<'_>), "Leave Smithy in hand."),
        (take, "ADVISING"),
        (undo, "undo changed"),
        (race, "decision changed"),
    ] {
        let hub = Hub::default();
        let seat = action_hand(&hub, 5, &["Village", "Smithy", "Village"], 5, false);
        hub.mark_remote_agent(&seat);
        let relay = Relayed(arena_seat(&hub, &seat), hook);
        let result = play_sequence(&relay, sequence(&relay, "Village", &["Smithy"])).await;
        assert!(
            !failed(&result) && text(&result).contains(reason),
            "{}",
            text(&result)
        );
        let json = result.structured_content.unwrap();
        assert_eq!(json["batch"]["played"], serde_json::json!(["Village"]));
        assert_eq!(json["batch"]["remaining"], serde_json::json!(["Smithy"]));
        assert_eq!(
            json["view"]["decision"]["id"],
            sequence(&relay, "Smithy", &[]).decision
        );
    }
}

#[tokio::test]
async fn cancelling_a_batch_leaves_the_next_action_open() {
    let hub = Hub::default();
    let seat = arena_seat(
        &hub,
        &action_hand(&hub, 1, &["Village", "Smithy"], 4, false),
    );
    let params = sequence(&seat, "Village", &["Smithy"]);
    let initial = params.decision.clone();
    tokio::select! {
        biased;
        _ = play_sequence(&seat, params) => panic!("ran past the cancellation point"),
        _ = std::future::ready(()) => {}
    }
    let smithy = sequence(&seat, "Smithy", &[]).decision;
    assert_ne!(initial, smithy);
    tokio::task::yield_now().await;
    assert_eq!(open(&seat), Some(smithy));
}

#[tokio::test]
async fn batches_stop_before_a_shuffle_new_action_or_unplanned_choice() {
    for (seed, buys, skip, way, queue, played, reason) in [
        (
            0,
            &["Village", "Smithy"][..],
            3,
            false,
            &["Smithy"][..],
            1,
            "printed draw",
        ),
        (
            5,
            &["Village", "Smithy", "Moat"],
            1,
            false,
            &["Smithy"],
            1,
            "new Action",
        ),
        (
            1,
            &["Village", "Smithy"],
            4,
            true,
            &["Smithy"],
            1,
            "Action phase",
        ),
        (
            40,
            &["Village", "Chapel", "Smithy"],
            5,
            false,
            &["Chapel", "Smithy"],
            2,
            "Action phase",
        ),
        (
            64,
            &["Village", "Militia", "Smithy"],
            9,
            false,
            &["Militia", "Smithy"],
            2,
            "consecutive decision",
        ),
    ] {
        let hub = Hub::default();
        let seat = arena_seat(&hub, &action_hand(&hub, seed, buys, skip, way));
        let result = play_sequence(&seat, sequence(&seat, "Village", queue)).await;
        let said = text(&result);
        assert!(!failed(&result) && said.contains(reason), "{said}");
        let value = result.structured_content.unwrap();
        assert_eq!(value["batch"]["played"].as_array().unwrap().len(), played);
        assert_eq!(value["batch"]["remaining"], serde_json::json!(["Smithy"]));
        let current = seat.observe().unwrap().unwrap().1.view;
        assert_eq!(value["view"], serde_json::json!(current));
        if queue[0] == "Militia" {
            assert!(current.decision.is_none());
            let other = Seat {
                seat: dominion_engine::PlayerId(1),
                ..seat.seat.clone()
            };
            assert!(hub.view(&other).unwrap().0.decision.is_some());
        } else {
            let d = current.decision.unwrap();
            assert!(said.contains(&format!("DECISION {}", d.id)));
            assert_eq!(d.phase.is_none(), way || queue[0] == "Chapel");
        }
    }
}

fn mixed(seat: &impl PlaySeat, first: &str, then: serde_json::Value) -> StepParams {
    let mut params = sequence(seat, first, &[]);
    params.then_play = None;
    params.then = Some(serde_json::from_value(then).unwrap());
    params
}

#[tokio::test]
async fn mixed_batches_match_individual_answers() {
    use serde_json::json;
    for (card, queue, choices) in [
        (
            "Remodel",
            json!([{"action":"trash","cards":["Estate"]},{"action":"gain","card":"Smithy"}]),
            vec![vec!["Estate"], vec!["Smithy"]],
        ),
        (
            "Cellar",
            json!([{"action":"discard","cards":["Copper","Copper"]}]),
            vec![vec!["Copper", "Copper"]],
        ),
        (
            "Cellar",
            json!([{"action":"discard","cards":[]}]),
            vec![vec![]],
        ),
        (
            "Cellar",
            json!([{"action":"choose","prompt":"Cellar: choose up to 4 cards to discard","labels":["Estate"]}]),
            vec![vec!["Estate"]],
        ),
        (
            "Courtyard",
            json!([{"action":"topdeck","cards":["Estate"]}]),
            vec![vec!["Estate"]],
        ),
        (
            "Pawn",
            json!([{"action":"mode","labels":["+1 Buy","+$1"]}]),
            vec![vec!["+1 Buy", "+$1"]],
        ),
    ] {
        let (hub, reference) = (Hub::default(), Hub::default());
        let setup = |h| action_hand(h, 6, &[card], 3, false);
        let here = arena_seat(&hub, &setup(&hub));
        let there = arena_seat(&reference, &setup(&reference));
        let result = play_sequence(&here, mixed(&here, card, queue)).await;
        let said = text(&result);
        assert!(!failed(&result), "{said}");
        let value = result.structured_content.unwrap();
        let batch = &value["batch"];
        assert!(batch["stopped"].is_null(), "{said}");
        assert_eq!(batch["remaining"], json!([]));
        assert_eq!(
            batch["completed"].as_array().unwrap().len(),
            1 + choices.len()
        );
        assert_eq!(batch["completed"][0], format!("Play {card}"));
        assert!(!failed(
            &play_sequence(&there, sequence(&there, card, &[])).await
        ));
        for (i, names) in choices.iter().enumerate() {
            let d = there.observe().unwrap().unwrap().1.view.decision.unwrap();
            assert_eq!(batch["decisions"][i + 1], d.id);
            let mut indices = vec![];
            for name in names {
                let o = d
                    .options
                    .iter()
                    .find(|o| {
                        !indices.contains(&o.index)
                            && (o.label == *name || o.card.as_deref() == Some(name))
                    })
                    .unwrap();
                indices.push(o.index);
            }
            there
                .answer(&Answer::indices(d.id, indices), None, None)
                .await
                .unwrap();
        }
        assert_eq!(
            value["view"],
            json!(there.observe().unwrap().unwrap().1.view),
            "{said}"
        );
    }
}

#[tokio::test]
async fn mixed_batch_stops_at_the_first_mismatch_and_preserves_the_open_choice() {
    use serde_json::json;
    for (card, queue, purpose, count) in [
        (
            "Remodel",
            json!([{"action":"discard","cards":["Estate"]},{"action":"trash","cards":["Estate"]}]),
            "trash",
            1,
        ),
        (
            "Remodel",
            json!([{"action":"trash","cards":[]}]),
            "trash",
            1,
        ),
        (
            "Remodel",
            json!([{"action":"trash","cards":["Estate"]},{"action":"gain","card":"Province"}]),
            "gain",
            2,
        ),
        (
            "Cellar",
            json!([{"action":"discard","cards":["Estate","Estate","Estate","Estate"]}]),
            "discard",
            1,
        ),
        (
            "Cellar",
            json!([{"action":"choose","prompt":"discard","labels":["Estate"]}]),
            "discard",
            1,
        ),
        (
            "Pawn",
            json!([{"action":"mode","labels":["+1 Buy","+$"]}]),
            "mode",
            1,
        ),
        // No other Action in hand. The engine has already reached Buy, so don't end that phase.
        (
            "Pawn",
            json!([{"action":"mode","labels":["+1 Action","+$1"]},{"action":"end-phase","phase":"action"}]),
            "turn",
            2,
        ),
    ] {
        let hub = Hub::default();
        let seat = arena_seat(&hub, &action_hand(&hub, 6, &[card], 3, false));
        let result = play_sequence(&seat, mixed(&seat, card, queue.clone())).await;
        let said = text(&result);
        assert!(
            !failed(&result) && said.contains("Stopped before"),
            "{said}"
        );
        let value = result.structured_content.unwrap();
        assert_eq!(value["view"]["decision"]["purpose"], purpose, "{said}");
        assert_eq!(value["batch"]["completed"].as_array().unwrap().len(), count);
        assert_eq!(
            value["batch"]["remaining"],
            json!(&queue.as_array().unwrap()[count - 1..])
        );
        assert_eq!(
            value["view"],
            json!(seat.observe().unwrap().unwrap().1.view)
        );
    }
}

#[tokio::test]
async fn mixed_batch_can_change_phase_play_treasures_and_buy() {
    use serde_json::json;
    let hub = Hub::default();
    let seat = arena_seat(&hub, &action_hand(&hub, 1, &["Pawn", "Smithy"], 4, false));
    let params = mixed(
        &seat,
        "Pawn",
        json!([
            {"action":"mode","labels":["+1 Action","+$1"]},
            {"action":"end-phase","phase":"action"},
            {"action":"treasure","card":"Copper"},
            {"action":"buy","card":"Moat"}
        ]),
    );
    let result = play_sequence(&seat, params).await;
    let said = text(&result);
    let value = result.structured_content.unwrap();
    assert!(value["batch"]["stopped"].is_null(), "{said}");
    assert_eq!(
        value["batch"]["completed"].as_array().unwrap().len(),
        5,
        "{said}"
    );
    assert!(said.contains("Play Copper → Buy Moat"), "{said}");
    assert_eq!(
        value["view"],
        json!(seat.observe().unwrap().unwrap().1.view)
    );
}

#[tokio::test]
async fn mixed_queues_never_guess_a_way_or_answer_an_opponent() {
    use serde_json::json;
    for (card, way) in [("Pawn", true), ("Militia", false)] {
        let hub = Hub::default();
        let seat = arena_seat(&hub, &action_hand(&hub, 6, &[card], 3, way));
        let queue = if way {
            json!([{"action":"mode","labels":["Way of the Ox"]}])
        } else {
            json!([{"action":"discard","cards":["Estate","Estate"]}])
        };
        let result = play_sequence(&seat, mixed(&seat, card, queue)).await;
        let said = text(&result);
        let value = result.structured_content.unwrap();
        assert!(value["batch"]["stopped"].is_string(), "{said}");
        assert_eq!(value["batch"]["completed"], json!([format!("Play {card}")]));
        if way {
            assert_eq!(value["view"]["decision"]["purpose"], "mode");
        } else {
            let other = Seat {
                seat: dominion_engine::PlayerId(1),
                ..seat.seat.clone()
            };
            assert!(value["view"]["decision"].is_null());
            assert_eq!(
                hub.view(&other).unwrap().0.decision.unwrap().purpose,
                "discard"
            );
        }
    }
}

#[tokio::test]
async fn invalid_mixed_queues_do_not_commit_the_first_answer() {
    use serde_json::json;
    let hub = Hub::default();
    let seat = arena_seat(&hub, &action_hand(&hub, 6, &["Remodel"], 3, false));
    let before = seat.observe().unwrap().unwrap().1.view;
    let mut both = mixed(
        &seat,
        "Remodel",
        json!([{"action":"trash","cards":["Estate"]}]),
    );
    both.then_play = Some(vec!["Smithy".into()]);
    for params in [
        both,
        mixed(
            &seat,
            "Remodel",
            json!([{"action":"play","card":"Remodel"}]),
        ),
        mixed(
            &seat,
            "Remodel",
            json!([{"action":"end-phase","phase":"either"}]),
        ),
        mixed(&seat, "Remodel", json!([{"action":"trash","cards":[""]}])),
        mixed(
            &seat,
            "Remodel",
            json!(vec![json!({"action":"spend-villager"}); 7]),
        ),
    ] {
        assert!(failed(&play_sequence(&seat, params).await));
        assert_eq!(seat.observe().unwrap().unwrap().1.view, before);
    }
    for item in [
        json!({"action":"trash","indices":[0]}),
        json!({"action":"play","card":"Village","indices":[0]}),
        json!({"action":"buy","card":"Silver","cards":["Estate"]}),
        json!({"action":"wait"}),
    ] {
        assert!(
            serde_json::from_value::<StepParams>(
                json!({"decision":"d1","indices":[0],"then":[item]})
            )
            .is_err()
        );
    }
    // Unused optional keys sent as null under the flat object schema are ignored cleanly.
    let parsed: StepParams = serde_json::from_value(json!({
        "decision": "d1",
        "indices": [0],
        "then": [
            {"action": "buy", "card": "Silver", "cards": null, "value": null, "phase": null, "labels": null, "prompt": null},
            {"action": "spend-villager", "card": null}
        ]
    }))
    .unwrap();
    assert_eq!(parsed.then.unwrap().len(), 2);
}

#[tokio::test]
async fn mixed_queue_can_start_on_an_effect_and_resume_play_from_hand() {
    use serde_json::json;
    let hub = Hub::default();
    let seat = arena_seat(&hub, &action_hand(&hub, 1, &["Cellar", "Smithy"], 4, false));
    let initial = play_sequence(&seat, sequence(&seat, "Cellar", &[])).await;
    let d = initial.structured_content.unwrap()["view"]["decision"].clone();
    assert_eq!(d["purpose"], "discard");
    let params = serde_json::from_value(json!({
        "decision":d["id"],"indices":[],"expect":[],
        "then":[{"action":"play","card":"Smithy"}],"timeout_s":0
    }))
    .unwrap();
    let result = play_sequence(&seat, params).await;
    let said = text(&result);
    let value = result.structured_content.unwrap();
    assert_eq!(
        value["batch"]["completed"],
        json!(["Cellar discard []", "Play Smithy"]),
        "{said}"
    );
    assert_eq!(
        value["view"],
        json!(seat.observe().unwrap().unwrap().1.view)
    );
}
