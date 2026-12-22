//! Shared game and playbook tools for direct model conversations.
use super::{
    AgentSpec,
    analyst::Advice,
    aside::{Asides, Fork, PromptState, steer_message, wait_for_prompt},
    provider::{PlayerOpening, Seat},
};
use crate::archive::Archive;
use crate::client::{Client, Reply};
use crate::harness::Sandbox;
use crate::house::Job;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub(crate) const CANCELLED: &str = "cancelled";

pub(crate) fn read_body_cancellable(
    body: &mut ureq::Body,
    limit: usize,
    cancel: &CancellationToken,
) -> Result<String, String> {
    use std::io::Read;
    let mut reader = body.as_reader();
    let mut bytes = Vec::new();
    let mut buf = [0_u8; 8192];
    loop {
        if cancel.is_cancelled() {
            return Err(CANCELLED.into());
        }
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if bytes.len().saturating_add(n) > limit {
            return Err("response exceeded size limit".into());
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

/// Game results kept verbatim once the conversation has outgrown its limit; older ones
/// are replaced by a note. Each replacing rewrites the provider's cached conversation,
/// so it waits for the limit and then for a batch of results to replace.
pub(crate) const DEFAULT_KEEP_RESULTS: usize = 60;
/// Times the model may stop calling tools while the game still runs.
pub(crate) const MAX_NUDGES: u32 = 3;

pub(crate) const BRIEF: &str = "You play one assigned seat of Dominion. Play to win with the game tools. step answers your decision: its decision id, indices (ordered: top first) or name only when nameAny is true, and expect with each chosen option's label or card, in index order. When there is no decision for you (WAITING), call wait. Results are text: what changed since your last decision, the text of cards new to you, then your next decision. state shows the whole game; cards looks up card text and current costs; log rereads log entries; play_treasures plays every Treasure offered in one call. When your next decisions are fixed, include up to six in step's then — e.g. after playing Cellar use then=[{\"action\":\"discard\",\"cards\":[\"Estate\",\"Estate\"]}], or play Treasures and buy in one call with then=[{\"action\":\"treasure\",\"card\":\"Copper\"},{\"action\":\"buy\",\"card\":\"Silver\"}]. For Actions already in hand you can use then_play with card names instead. Check Actions left. Never queue past a draw or reveal that could change your choice. Completed answers stand. Read BATCH for what ran and resume from the returned decision. Say why you buy, gain or trash in step's why instead of before the call, and give plan, standing and read with the step after a NOTES line asks for them. Keep playing until GAME OVER, then write a short review of your plan, the turns that decided the game and what you would do differently. Never ask a person for help.";
pub(crate) const CLOCKED_BRIEF_NOTE: &str = "This game has an active clock. Make timely legal moves and answer immediately when a CLOCK PRESSURE or LOW TIME cue appears.";
pub(crate) const PLAYBOOK: &str = "The Dominion playbook is open to you, read-only: its AGENTS.md follows. read_file reads its other files and card_ratings is its `python3 data/card-ratings.py` lookup. Use the full opening analysis in skills/play-game/SKILL.md, including on a timed table. A BRIEF from the game's creator supplies the plan.";

pub(crate) fn direct_instructions(
    playbook: Option<&Path>,
    clocked: bool,
) -> Result<String, String> {
    let mut instructions = format!("{BRIEF} {}", crate::harness::RESIGNING);
    if let Some(dir) = playbook {
        let agents = std::fs::read_to_string(dir.join("AGENTS.md"))
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        if clocked {
            instructions.push_str("\n\nUse read_file for the Dominion playbook and card_ratings for its ratings lookup. ");
            instructions.push_str(crate::harness::CLOCKED_OPENING);
            crate::harness::append_live_guidance(&mut instructions, Some(dir))?;
        } else {
            instructions.push_str(&format!("\n\n{PLAYBOOK}"));
        }
        instructions.push_str(&format!("\n\n# AGENTS.md\n{agents}"));
    } else if clocked {
        instructions.push_str(&format!(" {CLOCKED_BRIEF_NOTE}"));
    }
    Ok(instructions)
}

/// The function tools the model gets: the `game` tools its seat is offered, and the
/// playbook's when there is one.
pub(crate) fn tools(game: &[&str], playbook: bool) -> Vec<Value> {
    let mut tools: Vec<Value> = game
        .iter()
        .map(|name| {
            let definition = crate::mcp::tool_definition(name).expect("game tool");
            let mut parameters = Value::Object((*definition.input_schema).clone());
            if let Some(Value::Object(properties)) = parameters.get_mut("properties") {
                properties.remove("token");
            }
            if let Some(Value::Array(required)) = parameters.get_mut("required") {
                required.retain(|v| v != "token");
            }
            json!({"type": "function", "name": name, "parameters": parameters,
                "description": description(name)})
        })
        .collect();
    if playbook {
        tools.extend(playbook_tools());
    }
    tools
}

/// The tools that read the playbook.
pub(crate) fn playbook_tools() -> Vec<Value> {
    vec![
        json!({"type": "function", "name": "read_file",
            "description": "Read a file of the Dominion playbook (a path relative to it, such as skills/play-game/SKILL.md), optionally from line `offset` (1-based) for `limit` lines.",
            "parameters": {"type": "object", "properties": {
                "path": {"type": "string"},
                "offset": {"type": "integer"},
                "limit": {"type": "integer"}},
                "required": ["path"], "additionalProperties": false}}),
        json!({"type": "function", "name": "list_files",
            "description": "List the files under a directory of the playbook (default: all of it).",
            "parameters": {"type": "object", "properties": {"dir": {"type": "string"}},
                "additionalProperties": false}}),
        json!({"type": "function", "name": "card_ratings",
            "description": "The playbook's ratings lookup (`python3 data/card-ratings.py NAME ...`): the community rating of each named card or landscape, matched exactly, ignoring case.",
            "parameters": {"type": "object", "properties": {
                "names": {"type": "array", "items": {"type": "string"}}},
                "required": ["names"], "additionalProperties": false}}),
    ]
}

fn description(tool: &str) -> &'static str {
    match tool {
        "state" => "The whole game as your seat sees it, and your decision.",
        "step" => {
            "Answer your decision, then wait for your next one (timeout_s defaults to 45, at most 60). Returns what changed and the next decision. Optionally queue up to six fixed answers with then, or Actions already in hand with then_play. A stopped batch keeps completed answers. why, plan, standing and read are optional notes for whoever follows your game: why with an answer that changes your deck, the others when a NOTES line asks."
        }
        "wait" => {
            "Wait without answering until your next decision, an undo request (answer_undo) or the game's end. WAITING means call it again."
        }
        "advise" => {
            "While results say ADVISING (a person holds your seat): write them a short note, then wait."
        }
        "cards" => "Card text and current costs, by name.",
        "log" => "Reread log entries after a sequence number.",
        "turns" => {
            "What each turn did (played, bought, gained, trashed, ...), by player and turn number; detail adds its log entries."
        }
        "play_treasures" => {
            "In a Buy phase, play every Treasure the decision offers, one after another."
        }
        "resign" => {
            "Resign a two-player game you cannot win: it ends at once and you lose. why gives the arithmetic that makes it lost."
        }
        _ => "",
    }
}

/// A path inside the playbook, never outside it.
fn inside(playbook: &Path, path: &str) -> Result<PathBuf, String> {
    let root = playbook.canonicalize().map_err(|e| e.to_string())?;
    let full = root
        .join(path.trim_start_matches('/').trim_start_matches("playbook/"))
        .canonicalize()
        .map_err(|_| format!("{path}: no such file in the playbook"))?;
    if full.starts_with(&root) {
        Ok(full)
    } else {
        Err(format!("{path}: outside the playbook"))
    }
}

pub(crate) fn read_file(playbook: &Path, args: &Value) -> Result<String, String> {
    let path = inside(playbook, args["path"].as_str().unwrap_or(""))?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let offset = args["offset"].as_u64().unwrap_or(1).max(1) as usize - 1;
    let limit = args["limit"]
        .as_u64()
        .map(|l| l as usize)
        .unwrap_or(usize::MAX);
    Ok(text
        .lines()
        .skip(offset)
        .take(limit)
        .collect::<Vec<_>>()
        .join("\n"))
}

pub(crate) fn list_files(playbook: &Path, args: &Value) -> Result<String, String> {
    let root = playbook.canonicalize().map_err(|e| e.to_string())?;
    let start = inside(playbook, args["dir"].as_str().unwrap_or("."))?;
    let mut found = vec![];
    let mut stack = vec![start];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .flatten()
        {
            let path = entry.path();
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(relative) = path.strip_prefix(&root) {
                found.push(relative.display().to_string());
            }
        }
    }
    found.sort();
    Ok(found.join("\n"))
}

pub(crate) async fn card_ratings(
    sandbox: &Sandbox,
    playbook: &Path,
    args: &Value,
) -> Result<String, String> {
    let names: Vec<String> = (args["names"].as_array().into_iter().flatten())
        .filter_map(|n| n.as_str().map(String::from))
        .collect();
    let mut path: Vec<PathBuf> = sandbox.path.clone();
    path.extend(
        std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
            .unwrap_or_default(),
    );
    let run = tokio::process::Command::new("python3")
        .arg("data/card-ratings.py")
        .args(&names)
        .current_dir(playbook)
        .env(
            "PATH",
            std::env::join_paths(path).map_err(|e| e.to_string())?,
        )
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(30), run)
        .await
        .map_err(|_| "the ratings lookup timed out".to_string())?
        .map_err(|e| format!("running the ratings lookup: {e}"))?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok(text)
}

/// Adds the seat's token to a game tool's arguments, except in an official game, where
/// the connection is the seat.
pub(crate) fn token(job: &Job, mut args: Value) -> Value {
    if !job.official {
        args["token"] = json!(job.token);
    }
    args
}

pub(crate) fn playbook_call(
    archive: &mut Archive,
    tool: &str,
    args: &Value,
    result: Result<String, String>,
) -> Result<String, String> {
    archive.record(
        "request",
        json!({"source": "playbook", "tool": tool, "arguments": args}),
    )?;
    let (ok, text) = match result {
        Ok(text) => (true, text),
        Err(e) => (false, format!("ERROR: {e}")),
    };
    archive.record(
        "response",
        json!({"source": "playbook", "tool": tool,
        "reply": {"ok": ok, "text": text}}),
    )?;
    Ok(text)
}

pub(crate) trait GameClient {
    async fn run(
        &self,
        archive: &mut Archive,
        tool: &'static str,
        args: Value,
    ) -> Result<Reply, String>;
    fn seen(&self, count: usize);
}

impl GameClient for Client {
    async fn run(
        &self,
        archive: &mut Archive,
        tool: &'static str,
        args: Value,
    ) -> Result<Reply, String> {
        crate::archive::call(self, archive, "dominion", tool, args).await
    }
    fn seen(&self, count: usize) {
        self.note_prompts_seen(count);
    }
}

/// Runs a playbook tool.
pub(crate) async fn playbook(
    sandbox: &Sandbox,
    archive: &mut Archive,
    name: &str,
    args: &Value,
) -> Result<Output, String> {
    let result = match (name, sandbox.playbook.as_deref()) {
        ("read_file", Some(dir)) => read_file(dir, args),
        ("list_files", Some(dir)) => list_files(dir, args),
        ("card_ratings", Some(dir)) => card_ratings(sandbox, dir, args).await,
        _ => return Ok(Output::Other(format!("ERROR: no tool named {name:?}"))),
    };
    playbook_call(archive, name, args, result).map(Output::Other)
}

/// What a direct model works at through its tools: a seat in a game, or coaching.
pub(crate) trait Conversation {
    fn tools(&self) -> Vec<Value>;
    /// Keeps the request about to be made, for questions asked on the side.
    fn keep(&self, request: Fork);
    /// Whether to answer at the least effort from here on.
    fn hurried(&self) -> bool;
    /// Waits for something the model must be told even as it thinks.
    async fn interrupted(&mut self);
    /// What to tell the model now, if anything.
    fn news(&mut self, archive: &mut Archive) -> Result<Option<String>, String>;
    /// Goes on from a reply that called no tool.
    async fn no_calls(&mut self, archive: &mut Archive, said: String) -> Result<Next, String>;
    async fn dispatch(
        &mut self,
        archive: &mut Archive,
        name: &str,
        args: Value,
    ) -> Result<Output, String>;
}

/// The effort to ask of `spec`'s model for its next reply.
pub(crate) fn effort(spec: &AgentSpec, at: &impl Conversation) -> Option<String> {
    match at.hurried() {
        true => super::coach::hurry(spec).effort,
        false => spec.effort.clone(),
    }
}

pub(crate) struct Direct<'a, C> {
    client: &'a C,
    job: &'a Job,
    sandbox: &'a Sandbox,
    advice: Advice,
    game_tools: Vec<&'static str>,
    pub seen_prompts: usize,
    pub over: bool,
    asked: bool,
    nudges: u32,
    asides: Asides,
    prompts: tokio::sync::watch::Receiver<PromptState>,
}

pub(crate) enum Output {
    Game(String),
    Other(String),
    Closed,
}

pub(crate) enum Next {
    Message(String),
    Done(String),
}

impl<'a> Direct<'a, Client> {
    /// A seat's instructions, first message and conversation.
    pub fn open(
        seat: &'a Seat<'_>,
        opening: PlayerOpening,
    ) -> Result<(String, String, Self), String> {
        let playbook = seat.sandbox.playbook.as_deref();
        let mut instructions = direct_instructions(playbook, opening.clocked)?;
        instructions.push_str(&opening.guidance);
        let at = Self::new(
            seat.client.as_ref(),
            seat.job,
            seat.sandbox,
            opening.advice,
            opening.seen_prompts,
            seat.asides.clone(),
        );
        Ok((instructions, opening.message, at))
    }
}

impl<'a, C: GameClient> Direct<'a, C> {
    pub fn new(
        client: &'a C,
        job: &'a Job,
        sandbox: &'a Sandbox,
        advice: Advice,
        seen_prompts: usize,
        asides: Asides,
    ) -> Self {
        Self {
            prompts: asides.prompts(),
            asides,
            client,
            job,
            sandbox,
            advice,
            game_tools: crate::harness::game_tools(job),
            seen_prompts,
            over: false,
            asked: false,
            nudges: 0,
        }
    }

    fn seen(&mut self, count: usize) {
        if count > self.seen_prompts {
            self.seen_prompts = count;
            self.client.seen(count);
        }
    }

    pub fn steer(
        &mut self,
        archive: &mut Archive,
        state: &PromptState,
    ) -> Result<Option<String>, String> {
        if self.over || state.prompts.len() <= self.seen_prompts {
            return Ok(None);
        }
        let fresh = &state.prompts[self.seen_prompts..];
        archive.record(
            "direct_steer",
            json!({"prompts": fresh, "advising": state.advising}),
        )?;
        self.seen(state.prompts.len());
        Ok(Some(steer_message(fresh, state.advising)))
    }
}

impl<C: GameClient> Conversation for Direct<'_, C> {
    fn tools(&self) -> Vec<Value> {
        tools(&self.game_tools, self.sandbox.playbook.is_some())
    }

    fn keep(&self, request: Fork) {
        self.asides.keep(request);
    }

    fn hurried(&self) -> bool {
        false
    }

    async fn interrupted(&mut self) {
        match self.over {
            true => std::future::pending().await,
            false => {
                wait_for_prompt(&mut self.prompts, self.seen_prompts).await;
            }
        }
    }

    fn news(&mut self, archive: &mut Archive) -> Result<Option<String>, String> {
        let state = self.prompts.borrow().clone();
        self.steer(archive, &state)
    }

    async fn no_calls(&mut self, archive: &mut Archive, said: String) -> Result<Next, String> {
        if self.over
            || archive.has_result()
            || self
                .client
                .run(archive, "state", token(self.job, json!({})))
                .await?
                .game_over()
        {
            self.over = true;
            archive.record("native_response", json!({"response":said}))?;
            if !self.asked
                && !self.job.official
                && let Some(request) = crate::harness::debrief_request(self.job)
            {
                self.asked = true;
                return Ok(Next::Message(request));
            }
            return Ok(Next::Done(if self.asked { said } else { String::new() }));
        }
        self.nudges += 1;
        if self.nudges > MAX_NUDGES {
            return Err("the model stopped playing before the game finished".into());
        }
        Ok(Next::Message("The game isn't over: keep playing (step to answer your decision, wait when there is none).".into()))
    }

    async fn dispatch(
        &mut self,
        archive: &mut Archive,
        name: &str,
        mut args: Value,
    ) -> Result<Output, String> {
        if let Some(&tool) = self.game_tools.iter().find(|&&t| t == name) {
            let Some(fields) = args.as_object_mut() else {
                return Ok(Output::Other(
                    "ERROR: tool arguments must be an object".into(),
                ));
            };
            fields.remove("token");
            if !matches!(tool, "cards" | "log" | "turns") {
                args = token(self.job, args);
            }
            // The archive gives up after 90 seconds.
            if args["timeout_s"].as_u64().is_some_and(|t| t > 60) {
                args["timeout_s"] = json!(60);
            }
            let mut reply = match self.client.run(archive, tool, args).await {
                Ok(reply) => reply,
                // An official seat's access ends with its game.
                Err(_) if archive.has_result() => return Ok(Output::Closed),
                Err(error) => return Err(error),
            };
            self.advice.deliver(&mut reply);
            self.seen(reply.model_prompts.len());
            self.over |= reply.game_over();
            return Ok(Output::Game(if reply.ok {
                reply.text
            } else {
                format!("ERROR: {}", reply.text)
            }));
        }
        playbook(self.sandbox, archive, name, &args).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_schemas_omit_absent_requirements_and_keep_required_arguments() {
        let tools = tools(&["resign", "step"], false);
        let resign = &tools[0]["parameters"];
        assert!(resign.get("required").is_none());
        assert!(resign["properties"].get("token").is_none());
        assert_eq!(tools[1]["parameters"]["required"], json!(["decision"]));
        let queue = &tools[1]["parameters"]["properties"]["then_play"];
        assert_eq!(queue["maxItems"], 6);
        assert_eq!(queue["items"]["type"], "string");
        let mixed = &tools[1]["parameters"]["properties"]["then"];
        assert_eq!(mixed["maxItems"], 6);
        let item = &mixed["items"];
        assert_eq!(item["type"], "object");
        assert!(item.get("anyOf").is_none());
        assert!(item.get("oneOf").is_none());
        assert_eq!(item["required"], json!(["action"]));
        let actions = item["properties"]["action"]["enum"].as_array().unwrap();
        assert_eq!(actions.len(), 14);
        assert!(actions.contains(&json!("discard")));
        assert!(actions.contains(&json!("treasure")));
        assert!(actions.contains(&json!("buy")));
        assert_eq!(
            item["properties"]["cards"]["type"],
            json!(["array", "null"])
        );
        assert_eq!(item["properties"]["cards"]["items"]["type"], "string");
        assert_eq!(
            item["properties"]["card"]["type"],
            json!(["string", "null"])
        );
        assert_eq!(
            item["properties"]["value"]["type"],
            json!(["integer", "null"])
        );
        assert_eq!(
            item["properties"]["phase"]["type"],
            json!(["string", "null"])
        );
    }
    #[test]
    fn timed_instructions_load_the_configured_playbook_reference_when_available() {
        let dir = tempfile::tempdir().unwrap();
        let playbook = Some(dir.path());
        std::fs::write(dir.path().join("AGENTS.md"), "General instructions").unwrap();
        let older = super::direct_instructions(playbook, true).unwrap();
        let references = dir.path().join("skills/play-game/references");
        std::fs::create_dir_all(&references).unwrap();
        std::fs::write(
            references.join("live-decisions.md"),
            "Custom table guidance",
        )
        .unwrap();
        let timed = super::direct_instructions(playbook, true).unwrap();
        assert!(timed.contains("Custom table guidance"));
        assert!(!older.contains("Custom table guidance"));
        assert!(
            !super::direct_instructions(playbook, false)
                .unwrap()
                .contains("Custom table guidance")
        );
    }

    #[test]
    fn playbook_reads_stay_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("skills/a")).unwrap();
        std::fs::write(dir.path().join("skills/a/SKILL.md"), "one\ntwo\nthree").unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "x").unwrap();
        let read = |args: Value| read_file(dir.path(), &args);
        assert_eq!(
            read(json!({"path":"skills/a/SKILL.md","offset":2,"limit":1})).unwrap(),
            "two"
        );
        assert_eq!(read(json!({"path":"/playbook/AGENTS.md"})).unwrap(), "x");
        assert!(read(json!({"path":"../../etc/passwd"})).is_err());
        assert!(read(json!({"path":"/etc/passwd"})).is_err());
        assert_eq!(
            list_files(dir.path(), &json!({})).unwrap(),
            "AGENTS.md\nskills/a/SKILL.md"
        );
    }

    #[derive(Default)]
    struct Script {
        calls: std::cell::RefCell<Vec<(&'static str, Value)>>,
        seen: std::cell::Cell<usize>,
    }

    impl GameClient for Script {
        async fn run(
            &self,
            archive: &mut Archive,
            tool: &'static str,
            args: Value,
        ) -> Result<Reply, String> {
            self.calls.borrow_mut().push((tool, args));
            if archive.has_result() {
                return Err("seat closed".into());
            }
            Ok(Reply {
                ok: true,
                text: "played".into(),
                model_prompts: vec!["first".into()],
                json: Some(json!({"game":{"running":tool != "step"}})),
            })
        }
        fn seen(&self, count: usize) {
            self.seen.set(count);
        }
    }

    #[tokio::test]
    async fn provider_calls_share_capabilities_prompts_and_one_debrief() {
        let dir = tempfile::tempdir().unwrap();
        let sandbox = Sandbox::default();
        for official in [false, true] {
            let mut job = crate::harness::bridge::test_job(official, false);
            job.debrief = Some("What worked?".into());
            for messages in [false, true] {
                let script = Script::default();
                let mut archive = Archive::create(dir.path()).unwrap();
                let mut direct = Direct::new(
                    &script,
                    &job,
                    &sandbox,
                    Advice::default(),
                    0,
                    Asides::default(),
                );
                let advertised = direct.tools().iter().any(|t| t["name"] == "resign");
                assert_eq!(advertised, !official);
                let normalize = |name: &str, args: Value| {
                    if messages {
                        json!({"name":name,"input":args})
                    } else {
                        json!({"name":name,"arguments":args.to_string()})
                    }
                };
                let parse = if messages {
                    crate::anthropic::tool_call
                } else {
                    crate::openai::tool_call
                };
                for name in ["read_file", if official { "resign" } else { "unknown" }] {
                    let item = normalize(name, json!({}));
                    let (name, args) = parse(&item);
                    assert!(
                        matches!(direct.dispatch(&mut archive,name,args).await.unwrap(), Output::Other(text) if text.starts_with("ERROR"))
                    );
                }
                assert!(script.calls.borrow().is_empty());
                assert!(
                    matches!(direct.no_calls(&mut archive,String::new()).await.unwrap(),Next::Message(text) if text.contains("keep playing"))
                );
                for tool in ["wait", "step"] {
                    let item = normalize(tool, json!({"timeout_s":100, "token":"other"}));
                    let (name, args) = parse(&item);
                    assert!(matches!(
                        direct.dispatch(&mut archive, name, args).await.unwrap(),
                        Output::Game(_)
                    ));
                    if tool == "wait" {
                        assert_eq!(script.seen.get(), 1);
                        let state = PromptState {
                            prompts: vec!["first".into(), "second".into()],
                            advising: false,
                        };
                        let steer = direct.steer(&mut archive, &state).unwrap().unwrap();
                        assert!(steer.contains("second") && !steer.contains("first"));
                        assert!(direct.steer(&mut archive, &state).unwrap().is_none());
                    }
                }
                assert_eq!(script.seen.get(), 2);
                let expected = token(&job, json!({"timeout_s":60}));
                assert_eq!(
                    &*script.calls.borrow(),
                    &[
                        ("state", token(&job, json!({}))),
                        ("wait", expected.clone()),
                        ("step", expected)
                    ]
                );
                assert!(direct.over);
                if official {
                    archive.record("result", json!({})).unwrap();
                    assert!(matches!(
                        direct
                            .dispatch(&mut archive, "state", json!({}))
                            .await
                            .unwrap(),
                        Output::Closed
                    ));
                } else {
                    assert!(
                        matches!(direct.no_calls(&mut archive,String::new()).await.unwrap(),Next::Message(text) if text.contains("What worked?"))
                    );
                    assert!(
                        matches!(direct.no_calls(&mut archive,"done".into()).await.unwrap(), Next::Done(text) if text == "done")
                    );
                }
            }
        }
    }
}
