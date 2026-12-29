//! The player owns the game bridge. Its analyst receives public strategy observations.
mod background;
mod board;
use super::provider::{AnalysisModel, AnalysisPlan};
use crate::harness::{game_state, has_decision, is_clock_active, is_running};
use crate::runner::strategy::ModelRunnerStrategy;
use crate::{
    archive::Archive,
    client::{Client, Reply},
    house::Job,
};
use background::Position;
pub(super) use board::opening_facts;
use dominion_protocol::transcript::{Evaluation, EvaluationStatus, Usage};
use serde_json::Value;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinSet;

struct Note {
    game: String,
    text: String,
    position: Option<Position>,
}

/// Completes a visible request even if its seat stops while the analyst is writing.
struct Review<'a> {
    advice: &'a Advice,
    position: Option<&'a Position>,
    finished: bool,
}

impl<'a> Review<'a> {
    fn start(advice: &'a Advice, position: Option<&'a Position>) -> Self {
        advice.report(
            position,
            EvaluationStatus::Writing,
            Some(("", Usage::default())),
        );
        Self {
            advice,
            position,
            finished: false,
        }
    }

    fn finish(mut self, delivery: EvaluationStatus, full: &str, mut usage: Usage) {
        for sample in &mut usage.samples {
            sample.turn = self.position.map_or(Some(0), |p| p.turn.try_into().ok());
        }
        self.advice
            .report(self.position, delivery, Some((full, usage)));
        self.finished = true;
    }
}

impl Drop for Review<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.advice.report(
                self.position,
                EvaluationStatus::NoReply,
                Some(("", Usage::default())),
            );
        }
    }
}

impl Note {
    /// Who wrote it, as the seat's notes name them.
    fn from(&self) -> &'static str {
        match self.position {
            None => "Opening analyst",
            Some(_) => "Strategy analyst",
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Advice {
    pending: Arc<Mutex<Option<Note>>>,
    updates: Arc<OnceLock<(String, watch::Sender<Option<Position>>)>>,
    notices: crate::runner::clock_guard::Notices,
    /// The seat's session: each note is kept with the seat's own, for whoever holds it.
    seat: Option<Arc<Client>>,
    reporter: Option<(crate::transcript::TranscriptWriter, String)>,
}

impl Advice {
    /// Advice that also carries what the harness has to tell the player.
    pub(crate) fn with_notices(notices: crate::runner::clock_guard::Notices) -> Self {
        Self {
            notices,
            ..Self::default()
        }
    }

    /// Advice whose notes the seat `client` plays keeps too.
    pub(crate) fn kept_by(mut self, client: Arc<Client>) -> Self {
        self.seat = Some(client);
        self
    }

    pub(super) fn report_to(mut self, archive: &Archive, plan: Option<&AnalysisPlan>) -> Self {
        self.reporter = archive
            .transcript()
            .zip(plan.map(|p| p.model.model.as_ref().unwrap_or(&p.model.name).clone()));
        self
    }

    fn report(
        &self,
        position: Option<&Position>,
        delivery: EvaluationStatus,
        reply: Option<(&str, Usage)>,
    ) {
        if let Some((writer, analyst)) = &self.reporter {
            let evaluation = Evaluation {
                analyst: analyst.clone(),
                turn: position.map(|p| p.turn),
                delivery,
                log_end: None,
            };
            if let Err(error) = writer.evaluation(evaluation, reply) {
                eprintln!("dominion agents: recording an analyst evaluation: {error}");
            }
        }
    }

    fn publish(&self, note: Note) {
        if let Some(client) = self.seat.clone() {
            let args = serde_json::json!({"from": note.from(), "text": note.text});
            let game = note.game.clone();
            tokio::spawn(async move {
                let refused = match client.call("note", args).await {
                    Ok(reply) if reply.ok => return,
                    Ok(reply) => reply.text,
                    Err(e) => e.to_string(),
                };
                eprintln!("dominion agents: an analyst's note for {game} was not kept: {refused}");
            });
        }
        *self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(note);
    }

    fn note_for(&self, game: &str) -> Option<String> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .filter(|note| note.game == game)
            .map(|note| note.text.clone())
    }

    pub(crate) fn deliver(&self, reply: &mut Reply) {
        if reply.json.is_some() {
            for notice in self.notices.take() {
                reply.text = format!("{notice}\n\n{}", reply.text);
            }
        }
        let Some(json) = &reply.json else {
            return;
        };
        if !reply.ok || !is_running(json) {
            return;
        }
        let view = game_state(json);
        let game = view["game"]["id"].as_str();
        let mut position = None;
        if let Some((expected, sender)) = self.updates.get()
            && Some(expected.as_str()) == game
        {
            position = Position::read(view);
            if position.is_some() {
                sender.send_if_modified(|old| {
                    if *old == position {
                        false
                    } else {
                        *old = position.clone();
                        true
                    }
                });
            }
        }
        if !has_decision(json) {
            return;
        }
        let mut slot = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(note) = slot.as_ref() else {
            return;
        };
        if Some(note.game.as_str()) != game {
            return;
        }
        if note.position.is_none() && view["turn"]["number"].as_u64().is_some_and(|turn| turn > 5) {
            self.report(note.position.as_ref(), EvaluationStatus::Stale, None);
            *slot = None;
            return;
        }
        if note
            .position
            .as_ref()
            .is_some_and(|p| !position.as_ref().is_some_and(|v| p.still_relevant(v)))
        {
            self.report(note.position.as_ref(), EvaluationStatus::Stale, None);
            *slot = None;
            return;
        }
        if note.position.is_some() && !background::strategic_decision(view) {
            return;
        }
        if is_clock_active(json)
            && !available_time(json, crate::hub::now_ms())
                .is_some_and(|(_, ms)| ms > crate::mcp::play::CLOCK_PRESSURE_MS)
        {
            return;
        }
        let label = note.position.as_ref().map_or_else(
            || format!("{} (initial kingdom)", note.from()),
            |p| {
                let score_shifted = position.as_ref().is_some_and(|cur| !p.same_scores(cur));
                if score_shifted {
                    format!("{} (as of turn {})", note.from(), p.turn)
                } else {
                    format!("{} (turn {})", note.from(), p.turn)
                }
            },
        );
        reply.text = format!("{label}: {}\n\n{}", note.text, reply.text);
        self.report(note.position.as_ref(), EvaluationStatus::Delivered, None);
        *slot = None;
    }
}

// Native conversation storage uses the archive basename across all seats.
fn analysis_dir(archive: &Archive, role: &str) -> std::path::PathBuf {
    let attempt = archive
        .dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    archive.dir.join(format!("{role}-{attempt}"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Started {
    pub opening: bool,
    pub background: bool,
}

pub(super) fn start(
    tasks: &mut JoinSet<()>,
    advice: &Advice,
    plan: Option<&AnalysisPlan>,
    model: &AnalysisModel,
    job: &Job,
    reply: &Reply,
    archive: &Archive,
) -> Started {
    let (Some(config), Some(json)) = (plan, &reply.json) else {
        return Started::default();
    };
    // A person's seat is advised on any game, under the server's own brief; a model's
    // own, where its clock runs and no creator gave it a plan.
    let wanted = match job.attached {
        true => is_running(json),
        false => job.brief.is_none() && job.options.strategy.timed_opening(json),
    };
    if !wanted {
        return Started::default();
    }
    let game = &game_state(json)["game"];
    let Some(_) = game["kingdom"].as_array().filter(|a| !a.is_empty()) else {
        return Started::default();
    };
    if game["id"].as_str() != Some(job.game_id.as_str()) {
        return Started::default();
    }
    let Ok(view) = serde_json::from_value::<dominion_agent::AgentView>(game_state(json).clone())
    else {
        return Started::default();
    };
    let skip_opening = should_skip_opening(view.turn.number);
    let board = board::setup(&view);
    let analyst = model.for_model(&config.model);
    let dir = analysis_dir(archive, "analyst");
    let advice = advice.clone();
    let game = job.game_id.clone();
    let (done, opened) = oneshot::channel();
    if config.background {
        let (tx, rx) = watch::channel(None);
        let _ = advice.updates.set((game.clone(), tx));
        let (advice, game, board, analyst, dir) = (
            advice.clone(),
            game.clone(),
            board.clone(),
            analyst.clone(),
            dir.clone(),
        );
        tasks.spawn(async move {
            if opened.await.is_ok() {
                background::run(rx, &advice, &game, &board, &analyst, &dir).await;
            }
        });
    }
    if skip_opening {
        let _ = done.send(());
        return Started {
            opening: false,
            background: config.background,
        };
    }
    tasks.spawn(async move {
        let brief = "Write a detailed Kingdom analysis and game plan for spectators from this public setup. \
            Explain which cards and landscapes work together, how the deck functions and what limits it. \
            Compare the strongest competing strategy against the recommended one with a concrete example of what each can achieve. \
            Give openings for the possible splits, priorities through the first shuffles, when to start scoring and likely endings. \
            Identify the biggest uncertainty and how to respond if the opponent or a contested pile changes the plan. \
            Use paragraphs. Finish with STRATEGY NOTE: followed by concise, actionable opening advice. Only that advice goes to the player.";
        let review = Review::start(&advice, None);
        match analyze(&analyst, &dir, board, brief).await {
            Ok(answer) => {
                review.finish(EvaluationStatus::NotSent, &answer.full, answer.usage);
                if let Some(text) = answer.note {
                    advice.publish(Note { game, text, position: None });
                }
            }
            Err(error) => eprintln!("dominion agents: opening analyst for {game}: {error}"),
        }
        let _ = done.send(());
    });
    Started {
        opening: true,
        background: config.background,
    }
}

/// Opening plans are dropped as stale past turn 5, so reconnecting late skips the opening
/// run entirely instead of publishing a stale note and blocking background strategy notes.
fn should_skip_opening(turn: Option<u32>) -> bool {
    turn.is_some_and(|n| n > 5)
}

pub(super) fn available_time(reply: &Value, now_ms: u64) -> Option<(u64, u64)> {
    let view = game_state(reply);
    let seat = view["seat"].as_u64()?;
    let clock = &reply["clock"];
    let info = &reply["clockInfo"];
    if clock["running"].as_u64() != Some(seat) || info["status"] != "available" {
        return None;
    }
    let seat = usize::try_from(seat).ok()?;
    let bank = clock["left"].get(seat)?.as_u64()?;
    let free = clock["free"].get(seat).and_then(Value::as_u64).unwrap_or(0);
    let as_of = info["asOfMs"].as_u64()?;
    if as_of > now_ms.saturating_add(1000) {
        return None;
    }
    let age = now_ms.saturating_sub(as_of);
    let available = bank.saturating_add(free).saturating_sub(age);
    Some((bank, available))
}

/// Default wall-clock limit for an analyst evaluation when its profile does not set
/// `response_seconds`. Matches `Harness::reply`'s default (300 s) so high-effort
/// reasoning models (such as `gemini-4-neon-high`) are not cut off mid-thought.
const DEFAULT_ANALYSIS_SECONDS: u32 = 300;

fn analysis_timeout(spec: &crate::runner::AgentSpec) -> Duration {
    Duration::from_secs(u64::from(
        spec.response_seconds.unwrap_or(DEFAULT_ANALYSIS_SECONDS),
    ))
}

struct Analysis {
    usage: Usage,
    full: String,
    note: Option<String>,
}

async fn analyze(
    model: &AnalysisModel,
    dir: &Path,
    board: Value,
    brief: &str,
) -> Result<Analysis, String> {
    let deadline = tokio::time::Instant::now() + analysis_timeout(model.spec());
    let (answer, usage) = model
        .analyze(dir, brief, &board.to_string(), deadline)
        .await?;
    if answer.trim().is_empty() {
        return Err("empty analyst reply".into());
    }
    let note = strategy_note(&answer).ok();
    Ok(Analysis {
        full: answer,
        note,
        usage,
    })
}

fn strategy_note(answer: &str) -> Result<String, String> {
    let answer = answer.trim();
    let body = answer
        .rsplit_once("STRATEGY NOTE:")
        .map(|(_, note)| note.trim())
        .unwrap_or_else(|| {
            if answer.chars().count() > 1000 {
                answer
                    .rsplit("\n\n")
                    .find(|p| !p.trim().is_empty())
                    .unwrap_or("")
                    .trim()
            } else {
                answer
            }
        });
    let note: String = body.chars().take(1000).collect();
    if note.is_empty() {
        Err("empty opening analysis".into())
    } else {
        Ok(note)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn analysis_timeout_defaults_to_five_minutes_and_respects_profile_override() {
        let mut spec: crate::runner::AgentSpec = serde_json::from_value(json!({
            "name": "Neon High",
            "program": "antigravity",
            "model": "gemini-4-neon-high"
        }))
        .unwrap();
        assert_eq!(analysis_timeout(&spec), Duration::from_secs(300));
        spec.response_seconds = Some(420);
        assert_eq!(analysis_timeout(&spec), Duration::from_secs(420));
        spec.response_seconds = Some(90);
        assert_eq!(analysis_timeout(&spec), Duration::from_secs(90));
    }

    #[test]
    fn opening_analyst_is_skipped_on_late_reconnect() {
        assert!(!should_skip_opening(None));
        assert!(!should_skip_opening(Some(1)));
        assert!(!should_skip_opening(Some(5)));
        assert!(should_skip_opening(Some(6)));
        assert!(should_skip_opening(Some(21)));
    }

    #[test]
    fn a_long_analysis_delivers_its_conclusion() {
        let explanation = "Detailed evaluation. ".repeat(100);
        assert_eq!(
            strategy_note(&format!("{explanation} STRATEGY NOTE: Buy Chapel.")).unwrap(),
            "Buy Chapel."
        );
        assert_eq!(
            strategy_note(&format!("{explanation}\n\nBuy Chapel.")).unwrap(),
            "Buy Chapel."
        );
        assert!(strategy_note("STRATEGY NOTE: ").is_err());
    }

    #[test]
    fn the_spectator_receives_the_full_evaluation_before_the_player_receives_its_note() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let writer = crate::transcript::TranscriptWriter::open(dir.path(), tx).unwrap();
        let advice = Advice {
            reporter: Some((writer, "Research".into())),
            ..Advice::default()
        };
        let full = format!(
            "{}\n\nSTRATEGY NOTE: Open Silver.",
            "Village or Silver? ".repeat(500)
        );
        let review = Review::start(&advice, None);
        let writing = rx.try_recv().unwrap();
        assert_eq!(
            writing.evaluation.unwrap().delivery,
            EvaluationStatus::Writing
        );
        review.finish(
            EvaluationStatus::NotSent,
            &full,
            Usage {
                reported_micros: Some(100),
                ..Default::default()
            },
        );
        advice.publish(Note {
            game: "g".into(),
            text: strategy_note(&full).unwrap(),
            position: None,
        });
        let first = rx.try_recv().unwrap();
        let more = rx.try_recv().unwrap();
        assert!(!first.append && more.append);
        assert_eq!(first.usage.reported_micros, Some(100));
        assert!(more.usage.is_empty());
        assert_eq!(first.text + &more.text, full);
        assert_eq!(
            first.evaluation.unwrap().delivery,
            EvaluationStatus::NotSent
        );
        assert!(rx.try_recv().is_err());

        let mut reply = Reply {
            ok: true,
            model_prompts: vec![],
            text: "DECISION".into(),
            json: Some(json!({"view":{"game":{"id":"g","running":true},"decision":{"id":"d1"}}})),
        };
        advice.deliver(&mut reply);
        assert!(
            reply
                .text
                .starts_with("Opening analyst (initial kingdom): Open Silver.")
        );
        assert!(!reply.text.contains("Village or Silver?"));
        let delivered = rx.try_recv().unwrap();
        assert_eq!(delivered.block, more.block);
        assert_eq!(delivered.offset, more.offset + 1);
        assert!(delivered.append && delivered.text.is_empty());
        assert_eq!(
            delivered.evaluation.unwrap().delivery,
            EvaluationStatus::Delivered
        );
    }

    #[test]
    fn a_late_note_reaches_one_open_decision_in_its_own_game() {
        let advice = Advice::default();
        let mut reply = Reply {
            model_prompts: vec![],
            ok: true,
            text: "decision text".into(),
            json: Some(
                json!({"clockInfo":{"status":"available","asOfMs":crate::hub::now_ms()},"clock":{"left":[120000],"running":0},"view":{"seat":0,
                    "game":{"id":"g1","running":true}, "decision":{"id":"d7","options":[3,4]}
                }}),
            ),
        };
        let decision = reply.json.clone();
        advice.deliver(&mut reply);
        assert_eq!(reply.text, "decision text");
        advice.publish(Note {
            game: "g1".into(),
            text: "Watch the Province pile.".into(),
            position: None,
        });
        for (id, running, open) in [("g2", true, true), ("g1", true, false), ("g1", false, true)] {
            let mut other = Reply {
                json: Some(json!({"view":{"game":{"id":id,"running":running},
                "decision":open.then(|| json!({"id":"d7"}))}})),
                ..reply.clone()
            };
            advice.deliver(&mut other);
            assert_eq!(other.text, "decision text");
        }
        let mut low = reply.clone();
        low.json.as_mut().unwrap()["clock"]["left"][0] = json!(5000);
        advice.deliver(&mut low);
        assert_eq!(low.text, "decision text");
        advice.deliver(&mut reply);
        assert!(
            reply
                .text
                .starts_with("Opening analyst (initial kingdom): Watch the Province pile.")
        );
        assert_eq!(reply.json, decision);
        reply.text = "next decision".into();
        advice.deliver(&mut reply);
        assert_eq!(reply.text, "next decision");
    }
}
