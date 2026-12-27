use dominion_lab::{
    Lab,
    spec::{Board, Compare, Inspect, Timeline},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::fs;
use tempfile::{TempDir, tempdir};

fn new() -> (TempDir, Lab) {
    let dir = tempdir().unwrap();
    let lab = Lab::new(dir.path().to_owned(), 3, None).unwrap();
    (dir, lab)
}
fn parse<T: DeserializeOwned>(s: Value) -> T {
    serde_json::from_value(s).unwrap()
}
fn start(name: &str, play: Value) -> Value {
    json!({"name":name,"board":{"cards":["Village","Smithy"]},"seed":101,"count":3,"swap":true,"play":play})
}
fn rows(lab: &Lab, name: &str) -> Vec<Value> {
    let mut bytes = vec![];
    lab.export(name, true, true, true, &mut bytes).unwrap();
    String::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

const TREASURES: &str = r#"
let t=s.play(["Gold","Silver","Copper"]);
if t>=0 {return t;}
"#;
const BUY: &str = r#"
if s.hand_size==s.hand("Estate")+s.hand("Province") && s.phase=="buy" {
    let buy=s.buy(["Province","Gold","Silver"]);
    if buy>=0{return buy;}
    return s.act("end-phase");
}
"#;

#[test]
fn partial_rules_fill_a_group_and_keep_the_others_exactly() {
    let (_d, lab) = new();
    let gap = format!("{TREASURES} ask(if s.seat==0 {{ \"first\" }} else {{ \"second\" }})");
    let pending = lab
        .simulate(parse(start("pilot", json!({"policies":[gap,gap]}))))
        .unwrap();
    assert_eq!(pending["statuses"]["ask"], 6);
    let parent = rows(&lab, "pilot");
    let child = lab
        .resume(parse(
            json!({"name":"step","parent":"pilot","group":"first","play":{"rules":[BUY,""]}}),
        ))
        .unwrap();
    assert_eq!(child["pending_groups"], 2);
    for (i, r) in rows(&lab, "step").iter().enumerate() {
        if i % 2 == 1 {
            assert_eq!(r, &parent[i]);
        } else {
            assert_eq!(r["group"], "second");
        }
    }
    let finished = lab
        .resume(parse(
            json!({"name":"finish","parent":"step","play":{"rules":["",BUY],"turns":50}}),
        ))
        .unwrap();
    assert_eq!(finished["statuses"]["finished"], 6, "{finished}");
    assert_eq!(finished["role0"]["score_bounds"], json!([0.5, 0.5]));
    let full = format!("{TREASURES} {BUY}");
    lab.simulate(parse(start(
        "fresh",
        json!({"policies":[full,full],"turns":50}),
    )))
    .unwrap();
    assert_eq!(rows(&lab, "fresh"), rows(&lab, "finish"));
    assert_eq!(rows(&lab, "pilot"), parent);
    let paired = lab
        .compare(parse(json!({"left":"finish","right":"fresh"})))
        .unwrap();
    assert_eq!(paired["unchanged"], 6);
    assert_eq!(paired["left_minus_right_score_bounds"], json!([0., 0.]));
}

#[test]
fn invalid_or_looping_programs_never_pick_an_arbitrary_move() {
    let (_d, lab) = new();
    for (name, program) in [
        ("illegal", "999"),
        ("empty", "[]"),
        ("looping", "loop {}"),
        ("hidden", "s.seed"),
        ("wrong_type", "true"),
    ] {
        let result = lab
            .simulate(parse(start(name, json!({"policies":[program,program]}))))
            .unwrap();
        assert_eq!(result["statuses"]["invalid"], 6, "{result}");
        assert_eq!(result["answers"], 0);
        assert_eq!(result["role0"]["score_bounds"], json!([0., 1.]));
        assert!(result["groups"][0]["error"].is_string());
    }
    let select = r#"if s.view().you.hand.count==5 && s.enemy("Copper")==7 && s.other_hand_size==5 { stop("legal view") }"#;
    let stopped = lab
        .simulate(parse(start("visible", json!({"policies":[select,select]}))))
        .unwrap();
    assert_eq!(stopped["statuses"]["stop"], 6, "{stopped}");
    let result = lab
        .simulate(parse(start(
            "bounds",
            json!({"steps":1,"policies":[TREASURES,TREASURES]}),
        )))
        .unwrap();
    assert_eq!(result["statuses"]["limit"], 6);
    assert_eq!(result["role0"]["unknown"], 6);
}

#[test]
fn audit_rewinds_the_first_matching_choice_per_case_and_preserves_swapped_roles() {
    let (_d, lab) = new();
    let full = format!("{TREASURES} {BUY}");
    let played = lab
        .simulate(parse(start(
            "original",
            json!({"policies":[full,full],"turns":50}),
        )))
        .unwrap();
    assert_eq!(played["statuses"]["finished"], 6);
    let query = r#"s.turn == 1 && picks.len() == 1 && s.play("Copper") == picks[0] && named == """#;
    let page = lab
        .audit(parse(
            json!({"name":"original","when":query,"role":1,"from":1,"count":4}),
        ))
        .unwrap();
    assert_eq!(page["matched_cases"], 4);
    assert!(page["matches"].as_u64().unwrap() > 4);
    assert_eq!(page["next_from"], 5);
    let mut positions = page["positions"].as_array().unwrap().clone();
    for (n, item) in positions.iter().enumerate() {
        assert_eq!(item["case"], n + 1);
        let v = lab
            .inspect(parse(
                json!({"name":"original","case":item["case"],"at":item["at"]}),
            ))
            .unwrap();
        assert_eq!(v["role"], 1);
        assert_eq!(v["seat"], n % 2);
        assert_eq!(v["turn"]["coins"], 0);
    }
    positions.reverse();
    let alternative = lab
        .fork(parse(
            json!({"name":"skip","parent":"original","positions":positions,
        "first":"s.act(\"end-phase\")","play":{"breakpoint":"true"}}),
        ))
        .unwrap();
    assert_eq!(alternative["statuses"]["breakpoint"], 4);
    let original = rows(&lab, "original");
    let frame = lab
        .inspect(parse(json!({"name":"original","case":0,"log":4})))
        .unwrap();
    let entries = original[0]["log"].as_array().unwrap();
    assert_eq!(
        entries.len(),
        original[0]["events"].as_array().unwrap().len()
    );
    assert_eq!(
        &entries[entries.len() - 4..],
        frame["log"].as_array().unwrap()
    );
    for (n, branch) in rows(&lab, "skip").iter().enumerate() {
        let at = page["positions"][n]["at"].as_u64().unwrap() as usize;
        let parent = &original[n + 1];
        assert_eq!(branch["seed"], parent["seed"]);
        assert_eq!(
            branch["history"].as_array().unwrap()[..at],
            parent["history"].as_array().unwrap()[..at]
        );
        assert_ne!(branch["history"][at], parent["history"][at]);
        assert_eq!(branch["answers"], at + 1);
    }
    for bad in [
        json!([]),
        json!([positions[0], positions[0]]),
        json!([{"case":10,"at":0}]),
        json!([{"case":0,"at":original[0]["answers"]}]),
    ] {
        assert!(
            lab.fork(parse(
                json!({"name":"bad","parent":"original","positions":bad})
            ))
            .is_err()
        );
    }
    assert!(
        lab.fork(parse(
            json!({"name":"bad","parent":"original","case":2,"positions":positions})
        ))
        .is_err()
    );
    assert!(
        lab.audit(parse(json!({"name":"original","when":"42"})))
            .is_err()
    );
}

#[test]
fn sampled_forks_follow_the_same_view_and_rewind_even_across_another_sample() {
    let (_d, lab) = new();
    let full = format!("{TREASURES} {BUY}");
    let out = lab
        .simulate(parse(start(
            "base",
            json!({"policies":[full,full],"turns":50}),
        )))
        .unwrap();
    assert_eq!(out["statuses"]["finished"], 6);
    let timeline = lab
        .timeline(parse::<Timeline>(
            json!({"name":"base","case":0,"find":"Buy Silver","seat":0,"count":1}),
        ))
        .unwrap();
    let at = timeline["entries"][0]["at"].as_u64().unwrap();
    assert!(at > 0);
    let inspect = |name: &str, case: usize, at: u64| {
        lab.inspect(parse::<Inspect>(
            json!({"name":name,"case":case,"at":at,"full":true}),
        ))
        .unwrap()
    };
    let before = inspect("base", 0, at);
    assert!(before["recorded_answer"]["indices"].is_array());
    let fork = |name: &str, seed: u64, first: &str| {
        lab.fork(parse(json!({"parent":"base","name":name,"case":0,"at":at,
            "samples":4,"sample_seed":seed,"first":first,"play":{"breakpoint":"true"}})))
            .unwrap()
    };
    let left = fork("buy", 8, r#"s.buy("Silver")"#);
    let right = fork("pass", 8, r#"s.act("end-phase")"#);
    assert_eq!(left["statuses"]["breakpoint"], 4);
    assert_eq!(right["statuses"]["breakpoint"], 4);
    for i in 0..4 {
        let v = inspect("buy", i, at);
        assert_eq!(v["view"], before["view"]);
        assert_eq!(v["recorded_answer"], before["recorded_answer"]);
        assert_ne!(
            v["recorded_answer"],
            inspect("pass", i, at)["recorded_answer"]
        );
    }
    lab.fork(parse(
        json!({"name":"again","parent":"buy","case":0,"samples":2,"play":{"breakpoint":"true"}}),
    ))
    .unwrap();
    for (i, row) in rows(&lab, "again").iter().enumerate() {
        assert_eq!(row["samples"].as_array().unwrap().len(), 2);
        assert_eq!(inspect("again", i, at)["view"], before["view"]);
        assert_eq!(
            inspect("again", i, at + 1)["view"],
            inspect("buy", 0, at + 1)["view"]
        );
    }
    let compare = |right: &str| lab.compare(parse::<Compare>(json!({"left":"buy","right":right})));
    assert_eq!(compare("pass").unwrap()["unknown"], 4);
    fork("others", 9, r#"s.buy("Silver")"#);
    assert!(compare("others").is_err());
    let invalid = fork("no_answer", 8, "()");
    assert_eq!(invalid["statuses"]["invalid"], 4);

    for (name, pause) in [("direct", false), ("paused", true)] {
        lab.fork(parse(json!({"parent":"base","name":name,"case":0,"at":at,
            "samples":2,"sample_seed":30,"play":{"breakpoint":pause.to_string()}})))
            .unwrap();
    }
    lab.resume(parse(json!({"parent":"paused","name":"resumed","play":{}})))
        .unwrap();
    assert_eq!(rows(&lab, "resumed"), rows(&lab, "direct"));
}

#[test]
fn writer_lock_restart_and_pause_do_not_replace_saved_cases() {
    let (dir, lab) = new();
    lab.simulate(parse(start(
        "batch",
        json!({"policies":[TREASURES,TREASURES]}),
    )))
    .unwrap();
    let expected = rows(&lab, "batch");
    let first = dir.path().join("batch/0.cbor");
    let first_before = fs::metadata(&first).unwrap().modified().unwrap();
    fs::remove_file(dir.path().join("batch/3.cbor")).unwrap();
    lab.pause("batch").unwrap();
    assert_eq!(lab.pending("batch").unwrap()["saved"], 5);
    let page = lab
        .results(parse(json!({"name":"batch","from":3,"count":2})))
        .unwrap();
    assert_eq!(page["entries"][0]["case"], 3);
    assert!(page["entries"][0]["result"].is_null());
    assert_eq!(page["entries"][1]["result"]["seed"], expected[4]["seed"]);
    assert_eq!(page["next_from"], 5);
    assert!(
        lab.resume(parse(json!({"name":"wrong","parent":"batch"})))
            .is_err()
    );
    let lock = fs::File::open(dir.path().join("batch/plan.json")).unwrap();
    lock.try_lock().unwrap();
    assert!(lab.continue_run("batch").is_err());
    drop(lock);
    drop(lab);
    let restarted = Lab::new(dir.path().to_owned(), 1, None).unwrap();
    let result = restarted.continue_run("batch").unwrap();
    assert_eq!(result["complete"], true);
    assert_eq!(result["pause_requested"], false);
    assert_eq!(
        fs::metadata(first).unwrap().modified().unwrap(),
        first_before
    );
    assert_eq!(rows(&restarted, "batch"), expected);
    assert!(
        restarted
            .simulate(parse(start("batch", json!({}))))
            .is_err()
    );
}

#[test]
fn setup_is_fixed_including_choices_and_extra_landscapes() {
    let board = parse::<Board>(
        json!({"cards":["Importer","Village","Smithy","Young Witch","Workshop"],
        "landscapes":["Fated"],"setup_seed":47}),
    );
    let resolved = board.resolve().unwrap();
    assert_eq!(resolved.landscapes.len(), 2);
    assert_eq!(resolved.setup_choices.len(), 2);
    let mut hands = std::collections::BTreeSet::new();
    for seed in 1..=6 {
        let mut cfg = resolved.clone();
        cfg.seed = seed;
        let t = dominion_agent::Table::new("test", cfg, vec![]).unwrap();
        assert_eq!(t.game().landscapes(), resolved.landscapes);
        hands.insert(t.view(dominion_engine::PlayerId(0)).you.unwrap().hand.known);
    }
    assert!(hands.len() > 1);
}

#[test]
fn reject_malformed_requests_before_publishing_a_run() {
    let (_d, lab) = new();
    for name in ["", "../oops", "a/b", ".", "ä"] {
        assert!(lab.simulate(parse(start(name, json!({})))).is_err());
    }
    for play in [
        json!({"turns":0}),
        json!({"policies":["let",""]}),
        json!({"steps":5001}),
        json!({"policies":["","a".repeat(65537)]}),
    ] {
        assert!(lab.simulate(parse(start("bad", play))).is_err());
    }
    let mut input = start("large", json!({}));
    input["count"] = json!(2049);
    assert!(lab.simulate(parse(input)).is_err());
    assert_eq!(lab.list().unwrap()["runs"], json!([]));
}
#[test]
fn public_gain_history_and_role_follow_a_policy_through_swaps_and_resumes() {
    let (_dir, lab) = new();
    let script = format!(
        r#"
    if s.role==0 && s.enemy_gains("Silver")>0 {{
        return stop("first silver on "+s.enemy_first_gain("Silver"));
    }}
    {TREASURES} {BUY}
    "#
    );
    let bp = r#"s.enemy_gains("Silver")>0 && s.role==0"#;
    let result = lab
        .simulate(parse(start(
            "open",
            json!({"policies":[script,script],"breakpoint":bp}),
        )))
        .unwrap();
    assert_eq!(result["statuses"]["breakpoint"], 6, "{result}");
    lab.resume(parse(json!({"name":"resumed","parent":"open"})))
        .unwrap();
    lab.simulate(parse(start("fresh", json!({"policies":[script,script]}))))
        .unwrap();
    let resumed = rows(&lab, "resumed");
    assert_eq!(resumed, rows(&lab, "fresh"));
    for r in resumed {
        assert_eq!(r["deciding"], u8::from(r["swapped"].as_bool().unwrap()));
        assert!(matches!(
            r["group"].as_str(),
            Some("first silver on 1" | "first silver on 2")
        ));
    }
}
#[test]
fn a_winning_defender_has_the_right_score_on_either_side_of_a_swap() {
    let (_dir, lab) = new();
    let buy = format!("{TREASURES} {BUY}");
    let result = lab
        .simulate(parse(start(
            "defense",
            json!({
                "policies":[r#"s.act("end-phase")"#,buy],"turns":60,"steps":3000
            }),
        )))
        .unwrap();
    assert_eq!(result["role1"]["wins"], 6, "{result}");
    assert_eq!(result["role0"]["losses"], 6);
    for row in rows(&lab, "defense") {
        let seat = if row["swapped"] == true { 0 } else { 1 };
        assert_eq!(row["role_points"], json!([0.0, 1.0]));
        assert_eq!(row["role_seats"], json!([1 - seat, seat]));
        assert_eq!(row["winners"], json!([seat]));
    }
}
