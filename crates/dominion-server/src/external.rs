//! Agents that are programs of their own (`program = "external"`). For each seat the
//! runner starts `command` with `args`, the seat's credentials in its environment, and
//! waits for it to finish: the program plays over the HTTP API (`/api/games/...`) with
//! the seat token as its bearer token, like any token seat; a dominion.games seat's
//! `DOMINION_SERVER` is its official account's, which serves the same routes. Its output goes to
//! `program.log` in the seat's archive.
//!
//! The environment: `DOMINION_SERVER` (the server's base URL), `DOMINION_SEAT_TOKEN`,
//! `DOMINION_GAME_ID` and `DOMINION_SEAT`.

use crate::archive::Archive;
use crate::house::Job;
use crate::runner::AgentSpec;
use serde_json::json;
use std::process::Stdio;
use tokio_util::sync::CancellationToken;

/// The server's base URL, from the runner's MCP endpoint.
pub fn base_url(server: &str) -> &str {
    let server = server.trim_end_matches('/');
    server.strip_suffix("/mcp").unwrap_or(server)
}

/// Where the seat's token-seat API is: the server's, or for a dominion.games seat its
/// official account's (`/online/<id>`).
fn seat_base(server: &str, job: &Job) -> String {
    match (job.official, &job.official_account) {
        (true, Some(account)) => format!("{}/online/{account}", base_url(server)),
        _ => base_url(server).to_string(),
    }
}

pub async fn play(
    spec: &AgentSpec,
    job: &Job,
    server: &str,
    archive: &mut Archive,
    cancelled: CancellationToken,
) -> Result<(), String> {
    let command = (spec.command.as_deref()).ok_or("an external agent needs a command")?;
    let log = archive.dir.join("program.log");
    let out = std::fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    archive.record(
        "external_start",
        json!({"command": command, "args": spec.args}),
    )?;
    let mut child = tokio::process::Command::new(command)
        .args(&spec.args)
        .env("DOMINION_SERVER", seat_base(server, job))
        .env("DOMINION_SEAT_TOKEN", &job.token)
        .env("DOMINION_GAME_ID", &job.game_id)
        .env("DOMINION_SEAT", job.seat.to_string())
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("starting {command}: {e}"))?;
    let status = tokio::select! {
        status = child.wait() => status.map_err(|e| e.to_string())?,
        _ = cancelled.cancelled() => {
            let _ = child.kill().await;
            return Err("stopped".into());
        }
    };
    archive.record("external_exit", json!({"code": status.code()}))?;
    match status.success() {
        true => Ok(()),
        false => Err(format!(
            "{command} exited with {status}; see {}",
            log.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{Job, base_url, seat_base};

    #[test]
    fn base_url_drops_the_mcp_endpoint() {
        assert_eq!(
            base_url("http://127.0.0.1:8080/mcp"),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            base_url("http://127.0.0.1:8080/mcp/"),
            "http://127.0.0.1:8080"
        );
        assert_eq!(base_url("http://host"), "http://host");
    }

    #[test]
    fn an_official_seat_is_played_through_its_account() {
        let mut job: Job = serde_json::from_value(serde_json::json!({
            "agent": "Bot", "gameId": "g", "seat": 0, "name": "Bot", "token": "t",
        }))
        .unwrap();
        assert_eq!(seat_base("http://h:1/mcp", &job), "http://h:1");
        job.official = true;
        job.official_account = Some("sol".into());
        assert_eq!(seat_base("http://h:1/mcp", &job), "http://h:1/online/sol");
    }
}
