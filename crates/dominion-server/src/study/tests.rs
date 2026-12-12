use super::*;
use crate::client::CallError;
use remote::Remote;
use serde_json::Value;
use std::{cell::RefCell, rc::Rc, time::Duration};
use tempfile::TempDir;

const VOTING: &str = include_str!("../../../../examples/studies/voting.toml");
const DICTATOR: &str = include_str!("../../../../examples/studies/dictator.toml");

fn plan(toml: &str) -> Plan {
    let mut spec: Spec = toml::from_str(toml).unwrap();
    spec.seed = Some(42);
    spec.prepare().unwrap()
}

#[derive(Default)]
struct Server {
    turns: Vec<Value>,
    games: Vec<Value>,
    lost_wait: bool,
    lost_creation: bool,
    lost_launch: bool,
    rejected: bool,
    abandoned: Option<usize>,
    bad_ballots: usize,
}

#[derive(Default, Clone)]
struct Mock(Rc<RefCell<Server>>);

impl Remote for Mock {
    fn deadline(&self) -> Duration {
        Duration::from_secs(2)
    }
    async fn call(&self, tool: &'static str, args: Value) -> Result<Value, CallError> {
        let mut server = self.0.borrow_mut();
        let s = &mut *server;
        match tool {
            "t3_thread_launch" | "t3_thread_send" => {
                assert!(args["clientRequestId"].is_string());
                if tool == "t3_thread_launch" {
                    assert_eq!(args["scratch"], true);
                    assert!(args.get("projectId").is_none());
                }
                let index = s
                    .turns
                    .iter()
                    .position(|t| t["clientRequestId"] == args["clientRequestId"])
                    .unwrap_or_else(|| {
                        s.turns.push(args.clone());
                        s.turns.len() - 1
                    });
                assert_eq!(s.turns[index], args);
                if std::mem::take(&mut s.lost_launch) {
                    return Err(CallError::Lost("lost launch".into()));
                }
                let thread = args["threadId"]
                    .as_str()
                    .or_else(|| args["title"].as_str())
                    .unwrap();
                Ok(json!({"threadId":thread,"runId":index.to_string(),"link":"mock"}))
            }
            "t3_thread_wait" => {
                assert_eq!(args["untilOutput"], true);
                assert!(args["timeoutMs"].as_u64().unwrap() <= 45000);
                if std::mem::take(&mut s.lost_wait) {
                    return Err(CallError::Lost("lost wait".into()));
                }
                let index = args["runId"].as_str().unwrap().parse::<usize>().unwrap();
                let turn = &s.turns[index];
                let fields = &turn["outputSchema"]["properties"];
                let value = if fields.get("brief").is_some() {
                    let mut answer = json!({"brief":format!("Plan {index}"),"assumption":"Uncontested pile","prediction":"Early lead","response":"If contested, pivot by turn five","parent":null});
                    if fields.get("demo").is_some() {
                        answer["demo"] = json!({"by_turn":5,"min_vp":17,"blocks":[{"repeat":1,"steps":"buy Province"}]});
                    }
                    answer
                } else if fields.get("objection").is_some() {
                    json!({"objection":"Contested pile"})
                } else if fields.get("ranking").is_some() {
                    let schema = &fields["ranking"];
                    let mut ids = schema["items"]["enum"].as_array().unwrap().clone();
                    ids.truncate(schema["maxItems"].as_u64().unwrap() as usize);
                    if s.bad_ballots > 0 {
                        s.bad_ballots -= 1;
                        ids.clear();
                    }
                    json!({"ranking":ids,"reason":"Strong counter"})
                } else {
                    json!({"finding":"Turn 4 mattered","next":"Test another opening"})
                };
                Ok(json!({"status":"completed","output":value}))
            }
            "create_game" => {
                if std::mem::take(&mut s.rejected) {
                    return Err(CallError::Refused("quota".into()));
                }
                assert_eq!(args["watchable"], false);
                assert_eq!(args["rated"], false);
                assert_eq!(args["agents"][0], args["agents"][1]);
                assert!(args["clock"].is_null());
                assert!(args["debrief"].is_string());
                s.games.push(args);
                if std::mem::take(&mut s.lost_creation) {
                    return Err(CallError::Lost("connection lost".into()));
                }
                Ok(json!({"game_id":s.games.len().to_string()}))
            }
            "list_games" => Ok(
                json!({"games":s.games.iter().enumerate().map(|(i,g)|json!({"game_id":(i+1).to_string(),"names":g["names"]})).collect::<Vec<_>>()}),
            ),
            "game_report" => {
                let id = args["game"].as_str().unwrap().parse::<usize>().unwrap();
                let g = &s.games[id - 1];
                let bad = s.abandoned == Some(id);
                let seats: Vec<_> = (0..2)
                    .map(|i| {
                        let result = dominion_protocol::view::ResultPlayer {
                            index: i as u8,
                            name: g["names"][i].as_str().unwrap().into(),
                            rank: i as u32 + 1,
                            vp: 5,
                            turns: 12,
                            resigned: bad && i == 1,
                        };
                        json!({"name":g["names"][i],"brief":g["briefs"][i],"result":result})
                    })
                    .collect();
                Ok(
                    json!({"game":args["game"],"settled":true,"running":false,"setup":g,"seats":seats,
                    "turns":[{"turn":1,"player":0,"summary":"Opening","entries":if args["detail"] == true {json!(["Detailed opening"])} else {Value::Null}}],
                    "reason":if bad {"abandoned"}else{"piles-empty"}}),
                )
            }
            _ => panic!("{tool}"),
        }
    }
}

fn study<'a>(dir: &TempDir, plan: &'a Plan, remote: &Mock) -> Study<'a, Mock> {
    Study {
        name: "test",
        plan,
        remote: remote.clone(),
        server: "arena/mcp".into(),
        confirm_missing: None,
        log: Journal::open(dir.path(), true).unwrap(),
    }
}

#[tokio::test]
async fn reuses_launch_run_and_game_after_lost_replies() {
    let p = plan(DICTATOR);
    let dir = TempDir::new().unwrap();
    let server = Mock::default();
    server.0.borrow_mut().lost_launch = true;
    server.0.borrow_mut().lost_wait = true;
    server.0.borrow_mut().lost_creation = true;
    for expected in ["lost launch", "lost wait", "uncertain creation"] {
        let error = study(&dir, &p, &server).execute().await.unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
    let mut run = study(&dir, &p, &server);
    run.execute().await.unwrap();
    run.execute().await.unwrap();
    let remote = server.0.borrow();
    assert_eq!(remote.games.len(), 8);
    assert_eq!(
        remote.turns.iter().filter(|t| t["scratch"] == true).count(),
        3
    );
    assert_eq!(run.log.count("outcome-"), 3);
    let html = run.html(None).unwrap();
    assert!(html.contains("Detailed opening"));
    assert!(html.contains("Game reviews"));
    assert!(
        remote
            .turns
            .iter()
            .all(|t| !t["message"].as_str().unwrap().contains("Detailed opening"))
    );
    for pair in remote.games.as_chunks::<2>().0 {
        assert_eq!(pair[0]["seed"], pair[1]["seed"]);
        assert_eq!(pair[0]["briefs"][0], pair[1]["briefs"][1]);
        assert_eq!(pair[0]["briefs"][1], pair[1]["briefs"][0]);
        assert_ne!(pair[0]["names"], pair[1]["names"]);
    }
    assert_eq!(remote.games[4]["seed"], p.validation[0]);
    assert_eq!(remote.games[4]["agents"][0], "Opus High");
    let tested: std::collections::BTreeSet<_> = (1..=2)
        .flat_map(|i| {
            run.log
                .get::<Outcome>(&format!("outcome-{i}"))
                .unwrap()
                .plans
        })
        .collect();
    let validation: Selection = run.log.get("selection-3").unwrap();
    assert!(validation.chosen.iter().all(|id| tested.contains(id)));
    assert_eq!(run.log.has("answer-vote-3-opus"), tested.len() > 2);
    assert!(run.log.records["outcome-3"]["tied"].as_bool().unwrap());
}

#[tokio::test]
async fn unconfirmed_creation_with_mismatched_evidence_cannot_be_adopted() {
    let p = plan(DICTATOR);
    let dir = TempDir::new().unwrap();
    let server = Mock::default();
    server.0.borrow_mut().lost_creation = true;
    let mut run = study(&dir, &p, &server);
    assert!(run.execute().await.is_err());
    server.0.borrow_mut().games[0]["briefs"][0] = json!("another game");
    assert!(run.execute().await.unwrap_err().contains("does not match"));
    assert_eq!(run.log.count("created-"), 0);
    assert_eq!(server.0.borrow().games.len(), 1);
}

#[tokio::test]
async fn invalid_ballots_pause_below_quorum_and_resume_preserves_valid_answers() {
    let p = plan(VOTING);
    let dir = TempDir::new().unwrap();
    let server = Mock::default();
    server.0.borrow_mut().bad_ballots = 4;
    let mut run = study(&dir, &p, &server);
    assert!(run.execute().await.unwrap_err().contains("valid responses"));
    assert_eq!(run.log.count("answer-vote-"), 1);
    assert_eq!(server.0.borrow().games.len(), 0);
    run.execute().await.unwrap();
    assert_eq!(run.log.count("answer-proposal-1-"), 3);
    assert_eq!(run.log.count("answer-vote-1-"), 3);
    assert_eq!(server.0.borrow().games.len(), 20);
}

#[tokio::test]
async fn discarded_pair_replaced_on_new_seed_and_refusal_costs_nothing() {
    let p = plan(DICTATOR);
    let dir = TempDir::new().unwrap();
    let server = Mock::default();
    server.0.borrow_mut().rejected = true;
    server.0.borrow_mut().abandoned = Some(2);
    let mut run = study(&dir, &p, &server);
    assert!(run.execute().await.unwrap_err().contains("quota"));
    assert_eq!(run.log.count("created-"), 0);
    run.execute().await.unwrap();
    let outcome: Outcome = run.log.get("outcome-1").unwrap();
    assert_eq!(outcome.pairs[0].seed, p.replacements[0]);
    assert_eq!(outcome.pairs[0].games, ["3", "4"]);
    assert_eq!(run.log.count("created-"), 10);
    assert_eq!(run.log.count("report-"), 10);
}

#[tokio::test]
async fn failed_pair_cannot_spend_reserved_games() {
    let mut p = plan(DICTATOR);
    p.spec.budget.max_games = 9;
    p.replacements.truncate(1);
    let dir = TempDir::new().unwrap();
    let server = Mock::default();
    server.0.borrow_mut().abandoned = Some(2);
    let mut run = study(&dir, &p, &server);
    assert!(run.execute().await.unwrap_err().contains("reserved"));
    assert_eq!(run.log.count("created-"), 2);
    assert_eq!(run.log.count("pair-"), 0);
}

#[test]
fn freezes_setup_and_disjoint_seeds_before_play() {
    let p = plan(
        &DICTATOR
            .replace("Cursed Village", "Young Witch")
            .replace("colonies = false", "")
            .replace("shelters = false", ""),
    );
    let bane = &p.game.setup["Young Witch"][0];
    assert!(p.brief.contains(&format!("Young Witch selects {bane}")));
    assert!(p.brief.contains(&format!("## {bane}")));
    assert!(p.game.colonies.is_some() && p.game.shelters.is_some());
    let seeds: std::collections::BTreeSet<_> = p
        .validation
        .iter()
        .chain(&p.exploration)
        .chain(&p.replacements)
        .collect();
    assert_eq!(seeds.len(), 6);
    assert!(
        toml::from_str::<Spec>(&DICTATOR.replace("max_games = 10", "max_games = 7"))
            .unwrap()
            .prepare()
            .is_err()
    );
}

#[tokio::test]
async fn pause_keeps_the_same_selection_and_holds_back_validation() {
    let mut p = plan(DICTATOR);
    p.spec.pause_before_play = true;
    let dir = TempDir::new().unwrap();
    let server = Mock::default();
    let mut run = study(&dir, &p, &server);
    run.execute().await.unwrap();
    let selected: Selection = run.log.get("selection-1").unwrap();
    assert!(server.0.borrow().games.is_empty());
    run.execute().await.unwrap();
    assert_eq!(run.log.get::<Selection>("selection-1").unwrap(), selected);
    assert_eq!(server.0.borrow().games.len(), 2);
    run.execute().await.unwrap();
    assert_eq!(server.0.borrow().games.len(), 4);
    assert!(run.log.has("pause-3"));
    assert!(!run.log.has("play-3"));
}

#[test]
fn draw_or_forfeit_uses_arena_ranks_and_optional_resignation_flag() {
    let mut report = json!({"running":false,"settled":true,"reason":"provinces-gone",
        "seats":[{"result":{"index":0,"name":"North","vp":42,"turns":17,"rank":1}},
                 {"result":{"index":1,"name":"South","vp":42,"turns":17,"rank":1}}]});
    assert_eq!(games::points(&report, 0), Some(1));
    report["seats"][1]["result"]["rank"] = json!(2);
    report["seats"][1]["result"]["turns"] = json!(18);
    assert_eq!(games::points(&report, 1), Some(0));
    report["seats"][1]["result"]["resigned"] = json!(true);
    assert_eq!(games::points(&report, 0), None);
    report["seats"][1]["result"]["resigned"] = json!(false);
    report["reason"] = json!("timeout");
    assert_eq!(games::points(&report, 0), None);
}

#[tokio::test]
async fn research_cap_survives_restart_and_charges_repairs_but_not_reconciliation() {
    let mut p = plan(DICTATOR);
    p.spec.budget.max_research_calls = Some(5);
    let dir = TempDir::new().unwrap();
    let server = Mock::default();
    server.0.borrow_mut().lost_launch = true;
    server.0.borrow_mut().bad_ballots = 1;
    assert!(
        study(&dir, &p, &server)
            .execute()
            .await
            .unwrap_err()
            .contains("lost launch")
    );
    for _ in 0..2 {
        let mut run = study(&dir, &p, &server);
        assert!(
            run.execute()
                .await
                .unwrap_err()
                .contains("research call cap")
        );
        assert_eq!(run.log.count("request-"), 5);
        assert_eq!(server.0.borrow().turns.len(), 5);
        assert_eq!(run.log.count("invalid-"), 1);
        assert_eq!(run.log.count("created-"), 2);
    }
}

#[tokio::test]
async fn proposals_are_blind_and_players_receive_the_pivot_only() {
    let p = plan(DICTATOR);
    let dir = TempDir::new().unwrap();
    let server = Mock::default();
    study(&dir, &p, &server).execute().await.unwrap();
    let state = server.0.borrow();
    let message = |n: usize| state.turns[n]["message"].as_str().unwrap();
    assert!(!message(1).contains("Plan 0"));
    assert!(message(2).contains("Plan 0") && message(2).contains("Plan 1"));
    for brief in state.games[0]["briefs"].as_array().unwrap() {
        let text = brief.as_str().unwrap();
        assert!(text.contains("If contested, pivot by turn five"));
        assert!(!text.contains("Early lead") && !text.contains("Uncontested pile"));
    }
    assert!(message(4).contains("Early lead") && message(4).contains("Uncontested pile"));
}

#[tokio::test]
async fn native_pilot_recovers_saved_results_before_contacting_arena() {
    let mut p = plan(include_str!("../../../../examples/studies/quick.toml"));
    p.spec.budget.max_research_calls = Some(2);
    let dir = TempDir::new().unwrap();
    let server = Mock::default();
    let mut run = study(&dir, &p, &server);
    for (id, signal) in [
        ("sol", "Opponent buys Gold"),
        ("opus", "Opponent buys Province"),
    ] {
        let key = format!("proposal-1-{id}.0");
        run.log.put(&format!("request-{key}"), &json!({})).unwrap();
        run.log.put(&format!("native-{key}"),&json!({"output":{"brief":"Identical opening","prediction":"turn 9","assumption":"sufficient draw","response":signal,"parent":null}})).unwrap();
    }
    run.log
        .put(
            "answer-critique-1-sol",
            &json!({"objection":"Pile race </pre><script>","alternative":null}),
        )
        .unwrap();
    assert!(
        run.execute()
            .await
            .unwrap_err()
            .contains("research call cap reached before vote")
    );
    assert_eq!(run.log.records["pool-1"].as_object().unwrap().len(), 2);
    run.log
        .put(
            "manifest",
            &json!({"endpoint":{"arena":"private-endpoint"}}),
        )
        .unwrap();
    let html = run.html(None).unwrap();
    assert!(html.contains("Research call cap reached"));
    assert!(html.contains("Identical opening"));
    assert!(html.contains("Pile race &lt;/pre&gt;&lt;script&gt;"));
    assert!(!html.contains("<script>") && !html.contains("private-endpoint"));
    let path = dir.path().join("report.html");
    run.export(&path, dir.path()).unwrap();
    assert!(run.export(&path, dir.path()).is_err());
    assert_eq!(run.log.count("answer-proposal-"), 2);
    assert!(server.0.borrow().games.is_empty());
}

#[tokio::test]
async fn changing_critique_reuses_only_blind_answers_on_the_same_board() {
    let dir = TempDir::new().unwrap();
    let mut p = plan(DICTATOR);
    p.spec.pause_before_play = true;
    let server = Mock::default();
    let mut run = study(&dir, &p, &server);
    run.log.put("manifest", &json!({"plan":p})).unwrap();
    run.execute().await.unwrap();
    let mut next = plan(DICTATOR);
    next.spec.critique_focus = Some("Check the contested pile".into());
    next.deliberation_seed = 0;
    let answers = baseline(&mut next, &run.log).unwrap();
    assert_eq!(answers.as_object().unwrap().len(), 2);
    assert_eq!(
        answers["answer-proposal-1-astra"],
        run.log.records["answer-proposal-1-astra"]
    );
    assert_eq!(next.deliberation_seed, p.deliberation_seed);
    next.spec.researchers.get_mut("astra").unwrap().model = "different".into();
    assert!(
        baseline(&mut next, &run.log)
            .unwrap_err()
            .contains("researcher")
    );
    let mut other = plan(&DICTATOR.replace("Wharf", "Smithy"));
    assert!(
        baseline(&mut other, &run.log)
            .unwrap_err()
            .contains("board")
    );
}

#[tokio::test]
async fn solo_checks_are_cached_and_only_summaries_reach_the_panel() {
    let p = plan(&format!(
        "verification_seeds = [1, 2]\npause_before_play = true\n{DICTATOR}"
    ));
    let dir = TempDir::new().unwrap();
    let server = Mock::default();
    let mut run = study(&dir, &p, &server);
    run.execute().await.unwrap();
    let pool = run.log.get("pool-1").unwrap();
    let before = run.log.records.clone();
    run.verify_candidates(&pool).unwrap();
    assert_eq!(before, run.log.records);
    assert_eq!(run.log.count("verify-model-"), 2);
    let html = run.html(None).unwrap();
    assert!(html.contains("buy Province") && html.contains("Board at stop"));
    let s = server.0.borrow();
    assert_eq!(s.turns.len(), 4);
    assert!(s.games.is_empty());
    let ballot = s.turns[3]["message"].as_str().unwrap();
    assert!(ballot.contains("0 of 2 deals met the target · 2 blocked"));
    assert!(!ballot.contains("buy Province"));
    assert!(!ballot.contains("Solo starts turn"));
}

#[tokio::test]
async fn offline_replay_can_be_reproduced_but_cannot_replace_evidence_or_preview_validation() {
    let mut p = plan(DICTATOR);
    p.spec.pause_before_play = true;
    let dir = TempDir::new().unwrap();
    let server = Mock::default();
    let mut run = study(&dir, &p, &server);
    run.execute().await.unwrap();
    let pool: BTreeMap<String, Candidate> = run.log.get("pool-1").unwrap();
    let id = pool.keys().next().unwrap();
    let path = dir.path().join("demo.toml");
    let input = |seed| {
        format!(
            "seeds = [{seed}]\n[demo]\nby_turn=2\nmin_vp=3\n[[demo.blocks]]\nrepeat=1\nsteps='treasures; next'\n"
        )
    };
    std::fs::write(&path, input(p.validation[0])).unwrap();
    assert!(
        run.manual(id, &path)
            .unwrap_err()
            .contains("scheduled Arena deals")
    );
    std::fs::write(&path, input(1)).unwrap();
    run.manual(id, &path).unwrap();
    let saved: verify::Check = run.log.get(&format!("verify-manual-{id}")).unwrap();
    std::fs::write(&path, saved.file().unwrap()).unwrap();
    run.manual(id, &path).unwrap();
    std::fs::write(&path, input(2)).unwrap();
    assert!(
        run.manual(id, &path)
            .unwrap_err()
            .contains("already recorded")
    );
    assert_eq!(run.log.count("verify-manual-"), 1);
    assert_eq!(server.0.borrow().turns.len(), 4);
    assert!(server.0.borrow().games.is_empty());
}
