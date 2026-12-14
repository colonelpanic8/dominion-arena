use super::capture::{
    CaptureOptions, clean_state_prompt, extract_case, list_decisions, normalize_action,
};
use super::grade::{Trial, build_report, compare, grade_action, report_markdown};
use super::ir::{DecisionCase, Rubric, RubricEntry};
use super::transform::{patch_playbook, replace_section, strip_analyst_notes};
use super::*;
use crate::bench::playbook::tests::playbook_repo;
use serde_json::{Value, json};

fn view(decision: &str) -> Value {
    json!({
        "game": {"id": "g1", "kingdom": ["Torturer", "Worker's Village", "Farrier"], "landscapes": ["Hasty"]},
        "turn": {"number": 4, "yourTurn": true, "actions": 3, "buys": 2, "coins": 6},
        "you": {"name": "P2", "vp": 2, "hand": {"count": 2, "known": {"Estate": 2}, "unknown": 0}},
        "opponents": [{"name": "P1", "vp": 2, "hand": {"count": 5, "known": {}, "unknown": 5}}],
        "supply": [{"card": "Torturer", "cost": {"coins": 5}, "count": 10, "tokens": {"debt": 1}}],
        "landscapes": [{"card": "Hasty", "kind": "trait"}],
        "trash": {"count": 2, "known": {"Estate": 2}, "unknown": 0},
        "sinceLastDecision": [{"seq": 1, "text": "P2 plays 6 Copper. (+$6)", "type": "play"}],
        "decision": {
            "id": decision, "prompt": "You may buy cards", "kind": "cards", "min": 0, "max": 1,
            "options": [
                {"index": 0, "label": "Buy Torturer"},
                {"index": 1, "label": "Buy Worker's Village"},
                {"index": 2, "label": "Buy Farrier"},
                {"index": 3, "label": "End Buys"},
            ],
        },
    })
}

fn archive(records: &[Value]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let lines: Vec<String> = records.iter().map(Value::to_string).collect();
    std::fs::write(dir.path().join("interactions.jsonl"), lines.join("\n")).unwrap();
    dir
}

fn rec(kind: &str, data: Value) -> Value {
    json!({"time": 0, "kind": kind, "data": data})
}

fn options() -> CaptureOptions {
    CaptureOptions {
        best: vec!["Buy Torturer".into()],
        blunder: vec!["Buy Worker's Village".into()],
        now: "2026-12-01T00:00:00Z".into(),
        ..CaptureOptions::default()
    }
}

/// An Antigravity seat that read the playbook through `.agents/skills`, a whole file and
/// a range of one, before buying.
fn antigravity_archive() -> tempfile::TempDir {
    let v = view("d_t4");
    let read = |params: Value, output: &str| {
        rec(
            "native_event",
            json!({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE",
            "tool_info": {"name": "read_file", "parameters": params, "output": output}}}),
        )
    };
    archive(&[
        rec(
            "setup",
            json!({"agent": "Neon", "model": "gemini-4-neon-high", "program": "Antigravity", "playbook": {"digest": "abc"}}),
        ),
        rec(
            "seat",
            json!({"agent": {"program": "antigravity"}, "job": {"game_id": "g1"}}),
        ),
        rec(
            "native_request",
            json!({"program": "antigravity",
            "system": "Brief.\n\n# Decisions at the table\n\nOld text.\nYour game tools are named mcp_dominion_step.",
            "prompt": "Brief.\n\n# Decisions at the table\n\nOld text.\nYour game tools are named mcp_dominion_step.\n\n| Card | Rating |\n| --- | ---: |\n| Torturer | 5.0 |"}),
        ),
        rec(
            "native_event",
            json!({"event": "step_update", "step_update": {"step_type": "agent_thought", "text_delta": "Read the skill."}}),
        ),
        read(
            json!({"Path": "/playbook/.agents/skills/play-game/SKILL.md"}),
            "3 lines, 22 bytes",
        ),
        read(
            json!({"Path": "/playbook/context/strategy.md", "StartLine": 2, "EndLine": 3}),
            "3 lines",
        ),
        read(
            json!({"Path": "/playbook/context/strategy.md", "ByteOffset": 10}),
            "3 lines",
        ),
        rec(
            "request",
            json!({"source": "dominion", "tool": "mcp_dominion_wait", "arguments": {"token": "secret"}}),
        ),
        rec(
            "response",
            json!({"source": "dominion", "tool": "wait", "reply": {"ok": true,
            "text": "Opening analyst (initial kingdom): Torturer is key.\nDECISION d_t4",
            "json": {"view": v, "glossary": [{"name": "Torturer", "cost": {"coins": 5}, "types": ["Action", "Attack"], "text": "+3 Cards."}]}}}),
        ),
        rec(
            "request",
            json!({"source": "dominion", "tool": "step", "arguments": {"decision": "d_t4", "indices": [1], "expect": ["Buy Worker's Village"], "why": "Contest WV"}}),
        ),
    ])
}

#[test]
fn antigravity_captures_keep_the_prefix_state_and_skill_reads() {
    let dir = antigravity_archive();
    let records = capture::load_records(dir.path()).unwrap();
    let found = list_decisions(&records);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].chosen, "Buy Worker's Village");

    let case = extract_case(dir.path(), "#1", "agy-test", options()).unwrap();
    assert_eq!(case.validate(Some("agy-test")), Vec::<String>::new());
    let meta = &case.meta;
    assert_eq!(
        meta.observed.as_ref().unwrap().canonical,
        "Buy Worker's Village"
    );
    assert_eq!(
        meta.observed.as_ref().unwrap().harness.as_deref(),
        Some("Antigravity")
    );
    assert_eq!(meta.metadata["source_runner"], "antigravity");
    assert_eq!(meta.target["decision_id"], "d_t4");
    assert_eq!(case.context.system_refs.len(), 1);

    let messages = &case.context.messages;
    assert_eq!(messages.last().unwrap().role, "tool");
    assert_eq!(messages[1].thinking.as_deref(), Some("Read the skill."));
    let refs: Vec<_> = (messages.iter().flat_map(|m| &m.tool_results))
        .map(|r| r.file_ref.as_ref().map(|f| f.path.as_str()))
        .collect();
    assert_eq!(
        refs,
        [
            Some("skills/play-game/SKILL.md"),
            Some("context/strategy.md"),
            None,
            None
        ]
    );
    let wait = &messages[messages.len() - 2].tool_calls[0];
    assert_eq!(
        (wait.name.as_str(), wait.arguments.contains_key("token")),
        ("wait", false)
    );

    let state = &case.context.state;
    assert_eq!(
        state["card_ratings"],
        "| Card | Rating |\n| --- | ---: |\n| Torturer | 5.0 |"
    );
    assert_eq!(state["log"][0]["seq"], 1);
    let clean = clean_state_prompt(&case, true);
    assert!(clean.contains("DECISION d_t4: You may buy cards"));
    assert!(clean.contains("  Torturer: $5 (10 left) tokens={\"debt\":1}"));
    assert!(clean.contains("ANALYST NOTES\nOpening analyst"));
    assert!(!clean_state_prompt(&case, false).contains("ANALYST NOTES"));

    let (stripped, removed) = strip_analyst_notes(&case);
    assert_eq!(removed, 1);
    assert!(
        !stripped.context.messages.last().unwrap().tool_results[0]
            .content
            .contains("Opening analyst")
    );
}

#[test]
fn playbook_patches_reach_the_brief_and_every_read_at_its_lines() {
    let repo = playbook_repo();
    let case = extract_case(antigravity_archive().path(), "d_t4", "agy", options()).unwrap();
    for (rev, version) in [(Some("HEAD"), 1), (None, 2)] {
        let snapshot = crate::bench::playbook::Snapshot::new(repo.path(), rev).unwrap();
        let (patched, notes) = patch_playbook(&case, &snapshot).unwrap();
        assert_eq!(notes.len(), 4, "{notes:?}");
        assert!(
            patched
                .context
                .system
                .contains(&format!("Version {version}.\nYour game tools"))
        );
        assert!(!patched.context.system.contains("Old text."));
        assert!(
            patched.context.messages[0]
                .content
                .contains(&format!("Version {version}."))
        );
        let results: Vec<&str> = (patched
            .context
            .messages
            .iter()
            .flat_map(|m| &m.tool_results))
        .map(|r| r.content.as_str())
        .collect();
        assert_eq!(results[0], format!("play v{version}\nsecond\nthird\n"));
        assert_eq!(results[1], "line 2\nline 3");
        assert_eq!(results[2], "3 lines", "a byte-range read stays as it was");
    }
    let diff = transform::system_diff(
        &case,
        &patch_playbook(&case, &Snapshot::new(repo.path(), None).unwrap())
            .unwrap()
            .0,
    )
    .unwrap();
    assert!(
        diff.contains("-Old text.") && diff.contains("+Version 2."),
        "{diff}"
    );
}

#[test]
fn the_decision_after_a_batch_sees_all_its_events_once() {
    let mut current = view("d3");
    let last = json!({"seq":2, "text":"Play Smithy"});
    current["sinceLastDecision"] = json!([last]);
    let dir = archive(&[
        rec("setup", json!({"agent":"test"})),
        rec(
            "seat",
            json!({"agent":{"provider":"openai"},"job":{"game_id":"g1"}}),
        ),
        rec(
            "response",
            json!({"source":"dominion","tool":"step","reply":{"ok":true,"json":{
                "view":current,"batch":{"log":[{"seq":1,"text":"Play Village"}, last]}
            }}}),
        ),
        rec(
            "request",
            json!({"source":"dominion","tool":"step","arguments":{"decision":"d3","indices":[0]}}),
        ),
    ]);
    let case = extract_case(dir.path(), "d3", "direct", options()).unwrap();
    assert_eq!(
        case.context.state["log"],
        json!([{"seq":1,"text":"Play Village"}, last])
    );
}

#[test]
fn direct_captures_reread_with_the_agents_own_tool_and_report_missing_files() {
    let v = view("d10");
    let call = |id: &str, name: &str, args: &str| {
        rec(
            "native_event",
            json!({"type": "item.completed", "item": {"type": "function_call", "call_id": id, "name": name, "arguments": args}}),
        )
    };
    let output = |id: &str, out: &str| {
        rec(
            "direct_input",
            json!({"type": "function_call_output", "call_id": id, "output": out}),
        )
    };
    let dir = archive(&[
        rec(
            "setup",
            json!({"agent": "Astra", "model": "gpt-6.2-astra", "playbook": {"digest": "def"}}),
        ),
        rec(
            "seat",
            json!({"agent": {"provider": "openai"}, "job": {"game_id": "g2"}}),
        ),
        rec(
            "direct_instructions",
            json!({"instructions": "Direct system prompt."}),
        ),
        rec("direct_input", crate::openai::user_message("Start game.")),
        rec(
            "native_event",
            json!({"type": "item.completed", "item": {"type": "reasoning", "text": "Read strategy first."}}),
        ),
        call(
            "c1",
            "read_file",
            r#"{"path":"context/strategy.md","offset":2,"limit":1}"#,
        ),
        output("c1", "old line"),
        call("c2", "read_file", r#"{"path":"context/combos.md"}"#),
        output("c2", "# Old combos"),
        call("c3", "state", "{}"),
        rec(
            "response",
            json!({"source": "dominion", "tool": "state", "reply": {"ok": true, "text": "STATE", "json": {"view": v}}}),
        ),
        output("c3", "STATE"),
        call(
            "c4",
            "step",
            r#"{"decision":"d10","indices":[0],"expect":["Buy Torturer"]}"#,
        ),
        rec(
            "request",
            json!({"source": "dominion", "tool": "step", "arguments": {"decision": "d10", "indices": [0], "expect": ["Buy Torturer"], "why": "Need draw"}}),
        ),
    ]);
    let case = extract_case(dir.path(), "d10", "direct", options()).unwrap();
    assert_eq!(case.validate(Some("direct")), Vec::<String>::new());
    assert_eq!(case.context.system, "Direct system prompt.");
    assert_eq!(case.context.messages[0].content, "Start game.");
    let calls: Vec<&str> = (case.context.messages.iter().flat_map(|m| &m.tool_calls))
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(
        calls,
        ["c1", "c2", "c3"],
        "the decision's own call stays out"
    );

    let repo = playbook_repo();
    let snapshot = Snapshot::new(repo.path(), Some("HEAD")).unwrap();
    let (patched, notes) = patch_playbook(&case, &snapshot).unwrap();
    assert!(notes[1].ends_with("(missing)"), "{notes:?}");
    let results: Vec<_> = (patched
        .context
        .messages
        .iter()
        .flat_map(|m| &m.tool_results))
    .map(|r| (r.content.as_str(), r.ok))
    .collect();
    assert_eq!(results[0], ("line 2", true));
    assert_eq!(
        results[1],
        (
            "ERROR: context/combos.md: no such file in the playbook",
            false
        )
    );
    assert_eq!(results[2], ("STATE", true));
}

#[test]
fn claude_blocks_streamed_apart_make_one_message() {
    let v = view("d2");
    let block = |id: &str, b: Value| {
        rec(
            "native_event",
            json!({"type": "assistant", "message": {"id": id, "content": [b]}}),
        )
    };
    let dir = archive(&[
        rec(
            "native_request",
            json!({"program": "claude", "system": "S", "prompt": "Play."}),
        ),
        block("m1", json!({"type": "thinking", "thinking": "Look first."})),
        block("m1", json!({"type": "text", "text": "Reading."})),
        block(
            "m1",
            json!({"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "/playbook/.claude/skills/play-game/SKILL.md"}}),
        ),
        block(
            "m1",
            json!({"type": "tool_use", "id": "t2", "name": "mcp__dominion__state", "input": {}}),
        ),
        rec(
            "native_event",
            json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "old skill"}]},
            {"type": "tool_result", "tool_use_id": "t2", "content": "STATE"}]}}),
        ),
        rec(
            "response",
            json!({"source": "dominion", "tool": "state", "reply": {"ok": true, "json": {"view": v}}}),
        ),
        block(
            "m2",
            json!({"type": "tool_use", "id": "t3", "name": "mcp__dominion__step", "input": {"decision": "d2", "indices": [3]}}),
        ),
        rec(
            "request",
            json!({"source": "dominion", "tool": "step", "arguments": {"decision": "d2", "indices": [3]}}),
        ),
    ]);
    let case = extract_case(dir.path(), "d2", "claude", CaptureOptions::default()).unwrap();
    let messages = &case.context.messages;
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1].thinking.as_deref(), Some("Look first."));
    assert_eq!(messages[1].content, "Reading.");
    let names: Vec<&str> = messages[1]
        .tool_calls
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, ["Read", "state"]);
    let file = messages[2].tool_results[0].file_ref.as_ref().unwrap();
    assert_eq!(file.path, "skills/play-game/SKILL.md");
    // No rubric given: the observed move is a placeholder blunder.
    assert_eq!(case.meta.rubric.entries[0].patterns, ["End Buys"]);
    assert_eq!(case.meta.title, "Turn 4: You may buy cards");
}

#[test]
fn answers_normalize_against_the_legal_options() {
    let target = view("d1")["decision"].clone();
    let parse = |v: Value| v.as_object().cloned();
    let check = |v: Value| normalize_action(parse(v).as_ref(), &target);
    assert_eq!(
        check(json!({"indices": [0], "expect": ["Buy Torturer"]})),
        ("Buy Torturer".into(), true, None)
    );
    assert_eq!(check(json!({"expect": ["buy farrier"]})).0, "Buy Farrier");
    assert_eq!(
        check(json!({"indices": []})),
        ("Pass / None".into(), true, None)
    );
    let (_, legal, problem) = check(json!({"indices": [0], "expect": ["Buy Worker's Village"]}));
    assert!(!legal && problem.unwrap().contains("expect"));
    assert!(!check(json!({"indices": [9]})).1);
    assert!(!check(json!({"indices": [0, 1]})).1, "max 1");
    assert_eq!(
        normalize_action(None, &target).2.as_deref(),
        Some("no parsed decision object")
    );
}

fn rubric() -> Rubric {
    Rubric {
        entries: vec![
            RubricEntry::new("best", 1.0, vec!["Buy Torturer".into()]),
            RubricEntry::new("acceptable", 0.5, vec!["re:^buy (gold|dame)".into()]),
            RubricEntry::new("blunder", 0.0, vec!["Buy Worker's Village".into()]),
        ],
        ..Rubric::default()
    }
}

#[test]
fn rubric_tiers_grade_actions() {
    let r = rubric();
    assert_eq!(grade_action("buy torturer", true, &r), ("best".into(), 1.0));
    assert_eq!(
        grade_action("Buy Dame Josephine", true, &r),
        ("acceptable".into(), 0.5)
    );
    assert_eq!(
        grade_action("Buy Worker's Village", true, &r),
        ("blunder".into(), 0.0)
    );
    assert_eq!(
        grade_action("Buy Farrier", true, &r),
        ("other".into(), 0.25)
    );
    assert_eq!(
        grade_action("Buy Torturer", false, &r),
        ("illegal".into(), 0.0)
    );
    let entry: RubricEntry =
        serde_json::from_value(json!({"match": ["x"], "tier": "acceptable"})).unwrap();
    assert_eq!(entry.score, 0.5);
}

fn case(id: &str) -> DecisionCase {
    DecisionCase {
        meta: ir::CaseMeta {
            schema: ir::SCHEMA.into(),
            id: id.into(),
            title: "Test".into(),
            domain: "dominion".into(),
            created_at: String::new(),
            tags: vec![],
            target: view("d1")["decision"].clone(),
            rubric: rubric(),
            metadata: json!({}),
            observed: None,
        },
        context: ir::Context {
            schema: ir::SCHEMA.into(),
            system: "S".into(),
            system_refs: vec![],
            messages: vec![ir::Message::user("u")],
            state: json!({}),
        },
    }
}

fn graded(id: &str, action: &str, tier: &str, score: f64) -> Trial {
    let mut trial: Trial = serde_json::from_value(json!({"case_id": id, "sample_index": 0,
        "backend": "agy", "model": "neon", "effort": null, "mode": "exact"}))
    .unwrap();
    trial.canonical_action = action.into();
    trial.tier = tier.into();
    trial.score = score;
    trial.legal = true;
    trial
}

#[test]
fn reports_summarize_and_compare_runs() {
    let c = case("c1");
    let a = build_report(
        "old",
        "now",
        json!({"backend": "agy", "mode": "exact"}),
        &[(
            c.clone(),
            vec![
                graded("c1", "Buy Worker's Village", "blunder", 0.0),
                graded("c1", "Buy Torturer", "best", 1.0),
            ],
        )],
    );
    let b = build_report(
        "new",
        "now",
        json!({"backend": "agy", "mode": "exact"}),
        &[(
            c,
            vec![
                graded("c1", "Buy Torturer", "best", 1.0),
                graded("c1", "Buy Torturer", "best", 1.0),
            ],
        )],
    );
    assert_eq!(
        (
            a.overall.mean_score,
            a.overall.best_rate,
            a.overall.blunder_rate
        ),
        (0.5, 0.5, 0.5)
    );
    let md = report_markdown(&a);
    assert!(
        md.contains("**0.50** mean score · **50%** best · **50%** blunder"),
        "{md}"
    );
    assert!(
        md.contains("| `c1` | 2 | 0.50 | 50% | 50% | Buy Worker's Village (1), Buy Torturer (1) |")
    );
    let ab = compare(&a, &b);
    assert!(ab.contains("- **Score:** 0.50 → 1.00 (+0.50)"), "{ab}");
    assert!(ab.contains("(+50pp)") && ab.contains("(-50pp)"));
    // Reports read back as written, the order of their cases and actions kept.
    let text = serde_json::to_string(&b).unwrap();
    assert_eq!(serde_json::from_str::<grade::Report>(&text).unwrap(), b);
}

#[tokio::test]
async fn a_dry_run_replays_every_case_and_saves_a_report() {
    let dir = tempfile::tempdir().unwrap();
    let decisions = dir.path().join("decisions");
    let original = extract_case(antigravity_archive().path(), "#1", "agy-case", options()).unwrap();
    original.save(&decisions.join("agy-case")).unwrap();
    let loaded = DecisionCase::load(&decisions.join("agy-case")).unwrap();
    assert_eq!(loaded, original);
    let saved: Value = serde_json::from_str(
        &std::fs::read_to_string(decisions.join("agy-case/case.json")).unwrap(),
    )
    .unwrap();
    let keys: Vec<&str> = saved
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert!(keys.contains(&"observed") && keys.contains(&"rubric"));

    let dirs = case_dirs(&decisions, &[]).unwrap();
    assert_eq!(dirs.len(), 1);
    let model = Model {
        backend: Backend::DryRun,
        model: None,
        effort: None,
        auth_dir: None,
        api_key_env: None,
        timeout: std::time::Duration::from_secs(5),
        sandbox: crate::harness::Sandbox::default(),
    };
    for mode in [Mode::Exact, Mode::Clean] {
        let replay = Replay {
            model: model.clone(),
            mode,
            include_analyst: true,
            include_thinking: true,
            archives: None,
        };
        let graded = run_trials(std::slice::from_ref(&loaded), &replay, 2, 2, true).await;
        let trials = &graded[0].1;
        assert_eq!(
            trials.iter().map(|t| t.sample_index).collect::<Vec<_>>(),
            [0, 1]
        );
        assert!(
            trials
                .iter()
                .all(|t| t.tier == "dry-run" && t.error.as_deref() == Some("dry-run"))
        );
        let info: Value = serde_json::from_str(&trials[0].raw_output).unwrap();
        assert_eq!(info["mode"], mode.name());
        assert_eq!(info["prefix_messages"], loaded.context.messages.len());
        let report = build_report("dry", "now", json!({"backend": "dry-run"}), &graded);
        let path = dir.path().join(format!("{}.json", mode.name()));
        crate::bench::write_json(&path, &report).unwrap();
        assert_eq!(grade::load_report(&path).unwrap(), report);
    }
}

#[test]
fn sections_end_at_their_next_heading_or_stop_marker() {
    let text = "Intro.\n\n# Decisions at the table\n\n**Old.**\n\nYour game tools are named x.";
    let inline = "Brief.\n# Decisions at the table\nOld. Your game tools are named x.";
    let markers = vec!["Your game tools are named".to_string()];
    let new = "# Decisions at the table\n\n**New.**\n";
    assert_eq!(
        replace_section(text, "# Decisions at the table", new, &markers).unwrap(),
        "Intro.\n\n# Decisions at the table\n\n**New.**\n\nYour game tools are named x."
    );
    assert_eq!(
        replace_section(inline, "# Decisions at the table", new, &markers).unwrap(),
        "Brief.\n# Decisions at the table\n\n**New.** Your game tools are named x."
    );
    let text = "# A\nold\n## Sub\nmore\n# B\nkept\n";
    assert_eq!(
        replace_section(text, "# A", "# A\nnew", &[]).unwrap(),
        "# A\nnew\n# B\nkept\n"
    );
    assert!(replace_section(text, "# Missing", "x", &[]).is_none());
}
