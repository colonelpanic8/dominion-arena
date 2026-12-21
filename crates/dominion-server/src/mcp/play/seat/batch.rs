//! A bounded sequence of explicit answers, submitted one at a time.
mod resolve;

use super::super::FollowUp;
use super::{DEFAULT_WAIT_S, Play, PlaySeat};
use crate::hub::{PlayObservation, Seat};
use dominion_agent::{AgentDecision, AgentOption, AgentView, Answer, WayChoice};
use dominion_engine::Card;
use resolve::offered;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::json;
use std::time::Duration;
use tokio::time::Instant;

pub(super) struct Batch<'a> {
    seat: &'a Seat,
    initial: &'a PlayObservation,
    queue: Vec<FollowUp>,
    shorthand: bool,
    source: Option<String>,
    completed: Vec<String>,
    /// The last log entry seen before each completed answer.
    after: Vec<Option<usize>>,
    decisions: Vec<String>,
    successor: Option<String>,
    deadline: Instant,
}

fn decision<'a>(seat: &Seat, view: &'a AgentView) -> Result<&'a AgentDecision, &'static str> {
    if !view.game.running
        || view.spectating
        || view.game.id.as_ref() != Some(&seat.game)
        || view.seat != Some(seat.seat.0)
        || view.you.as_ref().map(|p| p.index) != view.seat
        || !view.turn.your_turn
        || view.turn.player != view.seat
        || view.turn.number.is_none()
    {
        return Err("the game, seat or turn changed");
    }
    let d = view.decision.as_ref().ok_or("no decision for this seat")?;
    if d.player != view.seat || d.groups.len() > 1 || d.is_mutually_exclusive() {
        return Err("unexpected player or compound decision");
    }
    Ok(d)
}

fn check_phase(view: &AgentView, d: &AgentDecision, phase: &str) -> Result<(), &'static str> {
    if d.phase.as_deref() != Some(phase)
        || view.turn.phase != d.phase
        || d.source.is_some()
        || !matches!(d.purpose.as_str(), "turn" | "play")
        || d.ordered
        || d.name_any
    {
        return Err(if phase == "action" {
            "the open decision is not an ordinary Action phase play"
        } else {
            "unexpected phase or card effect"
        });
    }
    Ok(())
}

fn hand_play(o: &AgentOption) -> Option<&str> {
    (o.action == "play" && o.zone.as_deref() == Some("hand"))
        .then_some(o.card.as_deref())
        .flatten()
}

fn selected<'a>(d: &'a AgentDecision, answer: &Answer) -> Vec<&'a AgentOption> {
    answer
        .indices
        .iter()
        .flatten()
        .filter_map(|i| d.options.iter().find(|o| o.index == *i))
        .collect()
}

fn source(d: &AgentDecision, options: &[&AgentOption]) -> Option<String> {
    match options {
        [o] if matches!(o.action.as_str(), "play" | "buy" | "buy-landscape") => o.card.clone(),
        _ => d.source.clone(),
    }
}

fn describe(d: &AgentDecision, labels: &[String]) -> String {
    let choices = if labels.is_empty() {
        "[]".into()
    } else {
        labels.join(", ")
    };
    match &d.source {
        Some(card) => format!("{card} {} {choices}", d.purpose),
        None => choices,
    }
}

impl<'a> Batch<'a> {
    pub(super) fn prepare(
        seat: &'a Seat,
        initial: &'a PlayObservation,
        first: &Answer,
        names: Option<Vec<String>>,
        steps: Option<Vec<FollowUp>>,
        timeout_s: Option<u64>,
    ) -> Result<Option<Self>, String> {
        let names = names.unwrap_or_default();
        let mut queue = steps.unwrap_or_default();
        let shorthand = !names.is_empty();
        if shorthand && !queue.is_empty() {
            return Err("use either then_play or then".into());
        }
        if !shorthand && queue.is_empty() {
            return Ok(None);
        }
        if queue.len() > 6 {
            return Err("then takes at most six additional answers".into());
        }
        for (i, step) in queue.iter().enumerate() {
            step.validate()
                .map_err(|e| format!("then item {}: {e}", i + 1))?;
        }
        if names.len() > 6 {
            return Err("then_play takes at most six additional cards".into());
        }
        if initial.advising.is_some() {
            return Err("a person holds the seat".into());
        }
        let d = decision(seat, &initial.view)?;
        let options = selected(d, first);
        let source = source(d, &options);
        let description = if shorthand {
            check_phase(&initial.view, d, "action")?;
            let [first_play] = options.as_slice() else {
                return Err("then_play needs one initial Action play".into());
            };
            let name = hand_play(first_play)
                .filter(|_| first.name.is_none())
                .ok_or("then_play needs one initial Action play from hand")?;
            for (i, name) in names.iter().enumerate() {
                let option = offered(d, name.trim())
                    .map_err(|e| format!("then_play item {}: {e}", i + 1))?;
                queue.push(FollowUp::Play {
                    card: hand_play(option).unwrap().to_owned(),
                });
            }
            name.to_owned()
        } else {
            let labels = options
                .iter()
                .map(|o| o.label.clone())
                .chain(first.name.clone())
                .collect::<Vec<_>>();
            describe(d, &labels)
        };
        // Budget copies across both spellings. A draw cannot supply a missing play.
        let mut hand = initial.view.you.as_ref().unwrap().hand.known.clone();
        let plays = queue.iter().filter_map(|step| match step {
            FollowUp::Play { card } | FollowUp::Treasure { card } => Some(card.as_str()),
            _ => None,
        });
        for card in options.iter().filter_map(|o| hand_play(o)).chain(plays) {
            let (_, count) = hand
                .iter_mut()
                .find(|(name, n)| **n > 0 && name.eq_ignore_ascii_case(card))
                .ok_or_else(|| {
                    format!("a batch requires enough copies of {card} in the starting hand")
                })?;
            *count -= 1;
        }
        let wait =
            Duration::from_secs(timeout_s.unwrap_or(DEFAULT_WAIT_S)).min(crate::mcp::MAX_WAIT);
        Ok(Some(Self {
            seat,
            initial,
            queue,
            shorthand,
            source,
            completed: vec![description],
            after: vec![initial.log.last().map(|e| e.seq)],
            decisions: vec![],
            successor: None,
            deadline: Instant::now() + wait,
        }))
    }

    fn remaining_wait(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    pub(super) async fn submit(
        &mut self,
        seat: &impl PlaySeat,
        answer: &Answer,
        expect: Option<&[String]>,
        way: Option<WayChoice>,
    ) -> Result<Option<String>, String> {
        let note = if self.decisions.len() == self.queue.len() {
            seat.answer(answer, expect, way).await?
        } else {
            let (answered, next) = seat
                .answer_and_next(answer, expect, way, self.remaining_wait())
                .await?;
            self.successor = next;
            answered.note()
        };
        self.decisions.push(answer.decision.clone());
        Ok(note)
    }

    fn next(&self, seat: &Seat, now: &PlayObservation) -> Result<Answer, &'static str> {
        if seat != self.seat
            || self.initial.view.turn.number != now.view.turn.number
            || self.initial.undos != now.undos
            || now.advising.is_some()
        {
            return Err("seat, control, turn or undo changed");
        }
        if now.prompts != self.initial.prompts || now.note != self.initial.note {
            return Err("new instruction or undo notice");
        }
        let d = decision(seat, &now.view)?;
        if Some(&d.id) != self.successor.as_ref() || self.decisions.contains(&d.id) {
            return Err("the next decision changed");
        }
        let step = &self.queue[self.decisions.len() - 1];
        if let Some(phase) = step.phase() {
            check_phase(&now.view, d, phase)?;
        }
        if self
            .events(now)
            .any(|e| e.player == now.view.seat && e.kind.starts_with("shuffle"))
        {
            return Err("the deck was shuffled");
        }
        let indices = step.resolve(d, self.source.as_deref())?;
        let me = now.view.you.as_ref().unwrap();
        let initial = self.initial.view.you.as_ref().unwrap();
        if matches!(step, FollowUp::Play { .. } | FollowUp::Treasure { .. }) {
            let name = d
                .options
                .iter()
                .find(|o| o.index == indices[0])
                .and_then(hand_play)
                .unwrap();
            if me.hand.known.get(name).copied().unwrap_or_default() == 0 {
                return Err("card is no longer visible in hand");
            }
            if Card::from_name(name).is_some_and(|c| u32::from(c.def().plus.cards) > me.deck.count)
            {
                return Err("the printed draw exceeds the remaining deck");
            }
        }
        let original = self.initial.view.decision.as_ref().unwrap();
        if step.phase() == Some("action")
            && d.options.iter().filter_map(hand_play).any(|card| {
                if self.shorthand {
                    !original.options.iter().any(|o| hand_play(o) == Some(card))
                } else {
                    !initial.hand.known.contains_key(card)
                }
            })
        {
            return Err("a new Action is available");
        }
        Ok(Answer::indices(&d.id, indices))
    }

    fn events<'b>(
        &self,
        now: &'b PlayObservation,
    ) -> impl Iterator<Item = &'b dominion_agent::LogEntry> + use<'b> {
        let seen = self.initial.log.last().map(|e| e.seq);
        now.log
            .iter()
            .filter(move |e| seen.is_none_or(|seq| e.seq > seq))
    }

    async fn run(&mut self, play: &Play<'_, impl PlaySeat>) -> Result<(), String> {
        // Low time lets the first answer beat a steer. It never authorizes a second one.
        if play
            .seen_prompt_count(self.seat)
            .is_some_and(|n| n < self.initial.prompts.len())
        {
            return Err("new instruction before the first play".into());
        }
        let seat = play.seat;
        while self.decisions.len() <= self.queue.len() {
            if self.successor.is_none() {
                return Err("no confirmed consecutive decision for this seat".into());
            }
            // Local answers can all be ready in the same poll. Allow cancellation between them.
            tokio::task::yield_now().await;
            let (bound, now) = seat.observe()?.ok_or("game unavailable")?;
            let answer = self.next(&bound, &now)?;
            let d = now.view.decision.as_ref().unwrap();
            let options = selected(d, &answer);
            let expected: Vec<_> = options.iter().map(|o| o.label.clone()).collect();
            self.submit(seat, &answer, Some(&expected), None).await?;
            self.source = source(d, &options);
            self.after.push(now.log.last().map(|e| e.seq));
            self.completed.push(if self.shorthand {
                hand_play(options[0]).unwrap().to_owned()
            } else {
                describe(d, &expected)
            });
        }
        Ok(())
    }

    pub(super) async fn finish(mut self, play: &Play<'_, impl PlaySeat>) -> CallToolResult {
        let stopped = self.run(play).await.err();
        let remaining = &self.queue[self.decisions.len() - 1..];
        let (mut summary, mut batch) = if self.shorthand {
            let names = remaining
                .iter()
                .map(|step| match step {
                    FollowUp::Play { card } => card,
                    _ => unreachable!(),
                })
                .collect::<Vec<_>>();
            (
                format!("BATCH played {}.", self.completed.join(", ")),
                json!({"played":self.completed,"remaining":names}),
            )
        } else {
            (
                format!("BATCH completed {}.", self.completed.join(" → ")),
                json!({"completed":self.completed,"remaining":remaining}),
            )
        };
        if let Some(why) = &stopped {
            let next = &batch["remaining"][0];
            let item = next
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| next.to_string());
            summary.push_str(&format!(" Stopped before {item} ({why})."));
        } else if let Err(why) = play.seat.wait(self.remaining_wait()).await {
            summary.push_str(&format!(" Wait failed: {why}."));
        }
        batch["decisions"] = json!(self.decisions);
        batch["after"] = json!(self.after);
        batch["stopped"] = json!(stopped);
        let mut result = match play.seat.observe() {
            Ok(Some((seat, now))) if seat == *self.seat => {
                if self.initial.undos == now.undos {
                    batch["log"] = json!(self.events(&now).collect::<Vec<_>>());
                }
                play.present(seat, now, false)
            }
            _ => CallToolResult::success(vec![ContentBlock::text(
                "Current view unavailable. Call state before continuing.",
            )]),
        };
        result.structured_content.get_or_insert_with(|| json!({}))["batch"] = batch;
        result.content.insert(0, ContentBlock::text(summary));
        result
    }
}
