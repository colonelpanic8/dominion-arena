//! Questions asked of a seat's model on the side (`dominion_protocol::api::Aside`),
//! answered beside its game: the player is told nothing and waits for nothing. A direct
//! API player leaves each request where this can copy it ([`Fork`]), and the question is
//! put to that copy, so the model answers from all it has seen and thought. A native
//! harness keeps its conversation to itself: its questions go to a fresh conversation
//! with the same model, given what the player was shown and said ([`record`]).

use super::Program;
use super::provider::AnalysisModel;
use crate::archive::Archive;
use crate::client::{CallError, Client};
use crate::house::Job;
use dominion_protocol::api::Aside;
use dominion_protocol::transcript::{TranscriptInput, TranscriptKind as Kind};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// What a tool called in an aside returns.
pub(crate) const NO_TOOLS: &str = "ERROR: no tool works in an aside. Answer in words only.";

const ASKED: &str = "ASIDE, not part of the game. Someone following your game asks you something on the side. The game goes on without this exchange: nothing said here is kept in your conversation at the table, and nothing you do here is a move. Answer from what you have seen and thought in this game, plainly, in at most 150 words. No tool works here: answer in words only. If they ask you to play differently, or answering shows you something worth telling yourself at the table, end with one line starting SUGGEST: and at most 40 words for the player at the table. A person decides whether it is sent. Leave the line out when there is nothing to pass on.";

const READER: &str = "A model is playing one seat of a game of Dominion. Someone following the game asks it something on the side, and you answer for it: the player itself plays on and is told nothing. You are given the record of its game so far, oldest first with older parts left out: what it was shown (SHOWN, RESULT, GAME), and what it thought, said and did (THOUGHT, SAID, WHY, PLAN, READ, DID). Answer as that player, in the first person, from the record alone, plainly, in at most 150 words; say so when the record doesn't show what is asked. If they ask the player to play differently, or answering shows something worth telling the player, end with one line starting SUGGEST: and at most 40 words for it. A person decides whether it is sent. Leave the line out when there is nothing to pass on.";

/// How long one `aside` call waits for a question.
const WAIT_S: u64 = 45;
const RETRY: Duration = Duration::from_secs(5);
/// The longest one answer may take.
const LIMIT: Duration = Duration::from_secs(240);
/// How long a question waits for a direct player's first request.
const FORK_WAIT: Duration = Duration::from_secs(90);
/// The earlier exchanges an answer is given.
const EARLIER: usize = 6;
/// The most of the record a native player's reader is given, in characters, and the
/// most of any one thing the player was shown.
const RECORD_CHARS: usize = 60_000;
const SHOWN_CHARS: usize = 6_000;

/// A direct API player's last request, whole: the conversation a question is put to.
#[derive(Clone)]
pub(crate) enum Fork {
    OpenAi(Arc<Value>),
    Anthropic(Arc<Value>),
}

/// One seat's questions on the side, shared by its player and what answers them.
#[derive(Clone, Default)]
pub(crate) struct Asides {
    fork: Arc<Mutex<Option<Fork>>>,
    /// Every question as the server last listed it, with the answers given since.
    said: Arc<Mutex<Vec<Aside>>>,
}

impl Asides {
    /// Keeps the request a direct player is about to make.
    pub(crate) fn keep(&self, fork: Fork) {
        *self.fork.lock().unwrap_or_else(PoisonError::into_inner) = Some(fork);
    }

    async fn fork(&self) -> Result<Fork, String> {
        let deadline = tokio::time::Instant::now() + FORK_WAIT;
        loop {
            let fork = (self.fork.lock().unwrap_or_else(PoisonError::into_inner)).clone();
            match fork {
                Some(fork) => return Ok(fork),
                None if tokio::time::Instant::now() >= deadline => {
                    return Err("the player has no conversation yet".into());
                }
                None => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
    }

    /// Records what was asked and answered, for the seat's transcript: only once its
    /// game is over, as an answer says what the seat holds and plans.
    pub(crate) fn publish(&self, archive: &mut Archive) -> Result<(), String> {
        let said = (self.said.lock().unwrap_or_else(PoisonError::into_inner)).clone();
        for aside in said.iter().filter(|a| a.answer.is_some()) {
            archive.record(
                "aside",
                json!({"question": aside.question, "answer": aside.answer, "turn": aside.turn}),
            )?;
        }
        Ok(())
    }
}

/// Answers the questions asked of `job`'s seat on the side, until dropped. `model` is
/// the player's own; `dir` its attempt's archive.
pub(super) async fn answer(
    asides: Asides,
    client: Arc<Client>,
    job: Job,
    model: AnalysisModel,
    dir: PathBuf,
) {
    let mut answered: Option<Value> = None;
    let mut count = 0_u32;
    loop {
        let mut args = crate::openai::token(&job, json!({"timeout_s": WAIT_S}));
        for (key, value) in answered.iter().flat_map(|a| a.as_object()).flatten() {
            args[key] = value.clone();
        }
        let reply = match client.call("aside", args).await {
            Ok(reply) if reply.ok => reply,
            // A server that takes no such questions.
            Err(CallError::Refused(_)) => return,
            // The answer isn't wanted any more, or there is no game to ask about now.
            Ok(_) => {
                answered = None;
                tokio::time::sleep(RETRY).await;
                continue;
            }
            Err(CallError::Lost(_)) => {
                tokio::time::sleep(RETRY).await;
                continue;
            }
        };
        answered = None;
        let listed: Vec<Aside> = (reply.json.as_ref())
            .and_then(|v| serde_json::from_value(v["asides"].clone()).ok())
            .unwrap_or_default();
        *asides.said.lock().unwrap_or_else(PoisonError::into_inner) = listed.clone();
        let Some(open) = listed.iter().find(|a| a.answer.is_none()) else {
            continue;
        };
        count += 1;
        let prompt = question(open, &listed);
        let log = attempt_dir(&dir, count);
        let written = tokio::time::timeout(LIMIT, reply_to(&asides, &model, &dir, &log, &prompt));
        let written = match written.await {
            Ok(written) => written.and_then(|text| match text.trim().is_empty() {
                true => Err("it wrote nothing".into()),
                false => Ok(text),
            }),
            Err(_) => Err("it took too long".into()),
        };
        let (text, suggest) = match written {
            Ok(text) => split(&text),
            Err(error) => {
                eprintln!(
                    "dominion agents: an aside in {} went unanswered: {error}",
                    job.game_id
                );
                (format!("(No answer: {error}.)"), None)
            }
        };
        {
            let mut said = asides.said.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(kept) = said.iter_mut().find(|a| a.id == open.id) {
                (kept.answer, kept.suggestion) = (Some(text.clone()), suggest.clone());
            }
        }
        answered = Some(json!({"id": open.id, "text": text, "suggest": suggest}));
    }
}

/// Native conversation storage uses the archive basename across all seats.
fn attempt_dir(dir: &Path, count: u32) -> PathBuf {
    let attempt = dir.file_name().unwrap_or_default().to_string_lossy();
    dir.join(format!("aside-{count}-{attempt}"))
}

async fn reply_to(
    asides: &Asides,
    model: &AnalysisModel,
    dir: &Path,
    log: &Path,
    prompt: &str,
) -> Result<String, String> {
    let spec = model.spec();
    match spec.program {
        Program::OpenAi | Program::Anthropic => {
            let fork = asides.fork().await?;
            let mut archive = Archive::open(log)?;
            archive.record("aside_request", json!({"prompt": prompt}))?;
            let text = match fork {
                Fork::OpenAi(body) => crate::openai::aside(spec, &body, prompt, &mut archive).await,
                Fork::Anthropic(body) => {
                    crate::anthropic::aside(spec, &body, prompt, &mut archive).await
                }
            }?;
            archive.record("aside_response", json!({"text": text}))?;
            Ok(text)
        }
        Program::T3Code => Err("a T3 Code agent answers nothing on the side".into()),
        Program::External => Err("an external program answers nothing on the side".into()),
        Program::Claude | Program::Codex | Program::Antigravity => {
            let from = dir.to_path_buf();
            let shown = tokio::task::spawn_blocking(move || crate::transcript::read(&from))
                .await
                .map_err(|e| e.to_string())??;
            let position = format!("{}\n\n{prompt}", record(&shown));
            let deadline = tokio::time::Instant::now() + LIMIT;
            model.analyze(log, READER, &position, deadline).await
        }
    }
}

/// What the model is asked: `open`, after the latest exchanges of those `listed`.
fn question(open: &Aside, listed: &[Aside]) -> String {
    let mut earlier: Vec<String> = (listed.iter().rev())
        .filter_map(|a| Some(format!("Q: {}\nA: {}", a.question, a.answer.as_ref()?)))
        .take(EARLIER)
        .collect();
    earlier.reverse();
    let mut text = ASKED.to_string();
    if !earlier.is_empty() {
        text.push_str(&format!(
            "\n\nEarlier in this aside:\n{}",
            earlier.join("\n\n")
        ));
    }
    text.push_str(&format!("\n\nQuestion: {}", open.question));
    text
}

/// An answer, and what its `SUGGEST:` line offers to tell the player.
fn split(answer: &str) -> (String, Option<String>) {
    let line = (answer.lines().enumerate())
        .filter_map(|(i, l)| {
            Some((
                i,
                l.trim().trim_start_matches('*').strip_prefix("SUGGEST:")?,
            ))
        })
        .last();
    let Some((at, suggest)) = line else {
        return (answer.trim().into(), None);
    };
    let suggest = suggest.trim().trim_matches('*').trim();
    let said: Vec<&str> = (answer.lines().enumerate())
        .filter(|(i, _)| *i != at)
        .map(|(_, l)| l)
        .collect();
    let said = said.join("\n").trim().to_string();
    match (said.is_empty(), suggest.is_empty()) {
        (_, true) => (said, None),
        (true, false) => (suggest.into(), Some(suggest.into())),
        (false, false) => (said, Some(suggest.into())),
    }
}

/// A player's transcript as its reader is given it: each thing it was shown, thought,
/// said or did under a word for which, the latest whole and what came before left out
/// past `RECORD_CHARS`, but for what it was shown first (the kingdom and its cards).
fn record(entries: &[TranscriptInput]) -> String {
    let mut blocks: Vec<(Kind, &str, String)> = vec![];
    for entry in entries {
        let at = (blocks.iter())
            .rposition(|(kind, block, _)| *kind == entry.kind && *block == entry.block.as_str());
        match at {
            Some(at) if entry.append => blocks[at].2.push_str(&entry.text),
            Some(at) => blocks[at].2 = entry.text.clone(),
            None => blocks.push((entry.kind, &entry.block, entry.text.clone())),
        }
    }
    let word = |kind: Kind| match kind {
        Kind::Observation => Some("SHOWN"),
        Kind::Result => Some("RESULT"),
        Kind::Game => Some("GAME"),
        Kind::Reasoning => Some("THOUGHT"),
        Kind::Message => Some("SAID"),
        Kind::Action => Some("DID"),
        Kind::Why => Some("WHY"),
        Kind::Plan => Some("PLAN"),
        Kind::Read => Some("READ"),
        Kind::Standing => Some("STANDING"),
        Kind::System
        | Kind::Call
        | Kind::Status
        | Kind::Asked
        | Kind::Answered
        | Kind::Evaluation => None,
    };
    let lines: Vec<String> = (blocks.iter())
        .filter_map(|(kind, _, text)| Some((word(*kind)?, kind, text.trim())))
        .filter(|(_, _, text)| !text.is_empty())
        .map(|(word, kind, text)| {
            let shown = matches!(kind, Kind::Observation | Kind::Result);
            match shown && text.chars().count() > SHOWN_CHARS {
                true => {
                    let cut: String = text.chars().take(SHOWN_CHARS).collect();
                    format!("{word}: {cut} […]")
                }
                false => format!("{word}: {text}"),
            }
        })
        .collect();
    let mut kept = 0;
    let mut size = lines.first().map_or(0, String::len);
    for line in lines.iter().skip(1).rev() {
        if size + line.len() > RECORD_CHARS {
            break;
        }
        size += line.len();
        kept += 1;
    }
    let (first, rest) = match lines.split_first() {
        Some(parts) => parts,
        None => return "RECORD: nothing yet.".into(),
    };
    let latest = &rest[rest.len() - kept..];
    let left_out = match rest.len() > kept {
        true => "\n\n[… earlier parts left out …]",
        false => "",
    };
    format!("RECORD\n\n{first}{left_out}\n\n{}", latest.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aside(id: u32, question: &str, answer: Option<&str>) -> Aside {
        Aside {
            id,
            question: question.into(),
            answer: answer.map(String::from),
            suggestion: None,
            turn: Some(3),
            at: 0,
        }
    }

    #[test]
    fn an_answer_gives_up_its_suggestion_line() {
        assert_eq!(
            split("Village draws.\nSUGGEST: Buy Duchy at $5 from now on.\n"),
            (
                "Village draws.".into(),
                Some("Buy Duchy at $5 from now on.".into())
            )
        );
        assert_eq!(split(" Just an answer. "), ("Just an answer.".into(), None));
        assert_eq!(split("Fine.\n**SUGGEST:**  "), ("Fine.".into(), None));
        assert_eq!(
            split("SUGGEST: Green now."),
            ("Green now.".into(), Some("Green now.".into()))
        );
    }

    #[test]
    fn a_question_follows_what_was_said_before_it() {
        let listed = [
            aside(1, "Why Militia?", Some("It hurts their draw.")),
            aside(2, "And now?", None),
        ];
        let asked = question(&listed[1], &listed);
        let tail = "Earlier in this aside:\nQ: Why Militia?\nA: It hurts their draw.\n\nQuestion: And now?";
        assert!(asked.starts_with("ASIDE"), "{asked}");
        assert!(asked.ends_with(tail), "{asked}");
        let first = [aside(1, "Why Militia?", None)];
        assert!(question(&first[0], &first).ends_with("pass on.\n\nQuestion: Why Militia?"));
    }

    /// The runner's end against the server's: a question asked of a playing seat is
    /// found, answered and kept, here by an agent that can only say it has no answer.
    #[tokio::test]
    async fn a_question_is_fetched_answered_and_published() {
        use crate::hub::{Hub, NewGame};
        use crate::model_control::Standing;
        use dominion_protocol::api::{ModelAction, ModelRequest};
        use rmcp::transport::streamable_http_server::{
            StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
        };
        let hub = Arc::new(Hub::default());
        let arena = crate::arena::Arena::open(hub.clone(), Default::default()).unwrap();
        let service = StreamableHttpService::new(
            move || {
                let wait = Duration::from_secs(2);
                Ok(crate::mcp::Session::new(arena.clone(), wait, false))
            },
            Arc::new(LocalSessionManager::default()),
            StreamableHttpServerConfig::default(),
        );
        let router = axum::Router::new().nest_service("/mcp", service);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await });
        let created = hub
            .create(&NewGame {
                players: 2,
                seed: Some(7),
                ..Default::default()
            })
            .unwrap();
        let id = created.game_id.clone();
        hub.restore_model_host(&id, vec![false, true], "host".into())
            .unwrap();
        let job = Job {
            options: Default::default(),
            official: false,
            official_account: None,
            transcript: false,
            configuration: None,
            agent: "Astra".into(),
            brief: None,
            debrief: None,
            game_id: id.clone(),
            seat: 1,
            name: "P2".into(),
            token: created.seats[1].token.clone(),
            attached: false,
        };
        let mut spec = crate::runner::default_agents().remove(0);
        spec.program = Program::T3Code;
        let dir = tempfile::tempdir().unwrap();
        let mut archive = Archive::open(&dir.path().join("attempt")).unwrap();
        let asides = Asides::default();
        let client = Arc::new(Client::connect(&url).await.unwrap());
        let answering = tokio::spawn(answer(
            asides.clone(),
            client.clone(),
            job,
            AnalysisModel::new(&spec, &Default::default()),
            archive.dir.clone(),
        ));
        let host = Some(Standing::Prompt);
        let seat = || hub.model_seats(&id, "host", host, true).unwrap().remove(0);
        let until = async |done: &dyn Fn() -> bool| {
            let waited = tokio::time::timeout(Duration::from_secs(20), async {
                while !done() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            });
            waited.await.expect("in time");
        };
        until(&|| seat().aside).await;
        // The wait for a question holds up nothing the player does on the same session.
        let state = client.call("state", json!({"token": created.seats[1].token}));
        let state = tokio::time::timeout(Duration::from_secs(5), state).await;
        assert!(state.expect("in time").unwrap().ok);
        let request = ModelRequest {
            game: id.clone(),
            seat: 1,
            action: ModelAction::Ask {
                text: "Why Silver?".into(),
            },
        };
        hub.model_action(&id, "host", host, &request).unwrap();
        until(&|| seat().asides[0].answer.is_some()).await;
        answering.abort();
        let answered = seat().asides.remove(0).answer.unwrap();
        assert_eq!(
            answered,
            "(No answer: a T3 Code agent answers nothing on the side.)"
        );

        asides.publish(&mut archive).unwrap();
        let published: Vec<_> = (crate::transcript::read(&archive.dir).unwrap().into_iter())
            .map(|e| (e.kind, e.text))
            .collect();
        assert_eq!(
            published,
            [
                (Kind::Asked, "Turn 1: Why Silver?".to_string()),
                (Kind::Answered, format!("Turn 1: {answered}")),
            ]
        );
    }

    #[test]
    fn a_record_keeps_the_first_thing_shown_and_the_latest() {
        let entry = |kind, block: &str, text: &str, append| TranscriptInput {
            evaluation: None,
            attempt: "a".into(),
            offset: 0,
            time: 0,
            kind,
            block: block.into(),
            append,
            text: text.into(),
        };
        let mut entries = vec![
            entry(Kind::System, "s", "You play Dominion.", false),
            entry(Kind::Observation, "o1", "Kingdom: Village", false),
            entry(Kind::Reasoning, "r1", "Buy ", true),
            entry(Kind::Reasoning, "r1", "Silver", true),
            entry(Kind::Call, "c1", "step {}", false),
            entry(Kind::Why, "w1", "Economy first", false),
        ];
        assert_eq!(
            record(&entries),
            "RECORD\n\nSHOWN: Kingdom: Village\n\nTHOUGHT: Buy Silver\n\nWHY: Economy first"
        );
        let long = "x".repeat(SHOWN_CHARS - 10);
        for i in 0..20 {
            entries.push(entry(Kind::Result, &format!("res{i}"), &long, false));
        }
        entries.push(entry(Kind::Message, "m", "Done.", false));
        let cut = record(&entries);
        assert!(cut.len() < RECORD_CHARS + SHOWN_CHARS, "{}", cut.len());
        assert!(cut.starts_with(
            "RECORD\n\nSHOWN: Kingdom: Village\n\n[… earlier parts left out …]\n\nRESULT: x"
        ));
        assert!(cut.ends_with("SAID: Done."));
        assert!(!cut.contains("THOUGHT"));
    }
}
