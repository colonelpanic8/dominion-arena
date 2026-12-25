use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use tempfile::tempdir;

#[test]
fn an_mcp_client_can_create_a_run_and_another_process_can_resume_it() {
    let dir = tempdir().unwrap();
    let config = dir.path().join("settings.toml");
    std::fs::write(
        &config,
        format!("jobs = 1\nstate = {:?}\n", dir.path().join("runs")),
    )
    .unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_dominion-lab"));
    cmd.arg("--config").arg(&config);
    let mut child = cmd
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut rpc = |id: u32, method: &str, params: Value| {
        let mut msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        if id != 0 {
            msg["id"] = json!(id);
        }
        writeln!(child.stdin.as_mut().unwrap(), "{msg}").unwrap();
        if id == 0 {
            return Value::Null;
        }
        let answer: Value = serde_json::from_str(&out.next().unwrap().unwrap()).unwrap();
        assert_eq!(answer["id"], id, "{answer}");
        assert!(answer["error"].is_null(), "{answer}");
        answer["result"].clone()
    };
    let init = rpc(
        1,
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
    );
    assert_eq!(init["serverInfo"]["name"], "dominion-lab");
    rpc(0, "notifications/initialized", json!({}));
    let catalog = rpc(2, "tools/list", json!({}));
    assert!(
        catalog["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "fork" && t["inputSchema"]["properties"]["samples"].is_object())
    );
    let data = rpc(
        3,
        "tools/call",
        json!({"name":"simulate","arguments":{"name":"test","board":{"cards":["Village"]},"play":{"policies":["ask(\"buy\")",""]}}}),
    );
    assert_eq!(
        data["structuredContent"]["groups"][0]["group"], "buy",
        "{data}"
    );
    let bad = rpc(
        4,
        "tools/call",
        json!({"name":"inspect","arguments":{"name":"../outside"}}),
    );
    assert_eq!(bad["isError"], true);
    child.stdin.take();
    assert!(child.wait().unwrap().success());
    let path = dir.path().join("resume.toml");
    std::fs::write(
        &path,
        "name='patch'\nparent='test'\n[play]\nrules=['s.play(\"Copper\")', '']\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_dominion-lab"))
        .arg("--config")
        .arg(&config)
        .arg("resume")
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let data: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(data["answers"].as_u64().unwrap() >= 2);
    assert_eq!(data["statuses"]["ask"], 1);
}
