//! Exact, parent-selected Action plays. A later index is resolved only from the next view.
use super::{DEFAULT_WAIT_S, Play, PlaySeat};
use crate::hub::{PlayObservation, Seat};
use dominion_agent::{AgentDecision, AgentOption, AgentView, Answer, WayChoice};
use dominion_engine::Card;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::json;
use std::time::Duration;
use tokio::time::Instant;

pub(super) struct Batch<'a> {
    seat: &'a Seat,
    initial: &'a PlayObservation,
    cards: Vec<String>,
    decisions: Vec<String>,
    successor: Option<String>,
    deadline: Instant,
}

fn action<'a>(seat: &Seat, view: &'a AgentView) -> Result<&'a AgentDecision, &'static str> {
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
    if d.player != view.seat
        || d.phase.as_deref() != Some("action")
        || view.turn.phase != d.phase
        || d.source.is_some()
        || !matches!(d.purpose.as_str(), "turn" | "play")
        || d.groups.len() > 1
        || d.is_mutually_exclusive()
        || d.ordered
        || d.name_any
    {
        return Err("the open decision is not an ordinary Action phase play");
    }
    Ok(d)
}

fn hand_play(o: &AgentOption) -> Option<&str> {
    (o.action == "play" && o.zone.as_deref() == Some("hand"))
        .then_some(o.card.as_deref())
        .flatten()
}

fn offered<'a>(d: &'a AgentDecision, name: &str) -> Result<&'a AgentOption, &'static str> {
    let mut matches = d
        .options
        .iter()
        .filter(|o| hand_play(o).is_some_and(|c| c.eq_ignore_ascii_case(name)));
    let o = matches.next().ok_or("card is not offered from hand")?;
    if matches.any(|other| {
        other.label != o.label
            || other.group != o.group
            || other.value != o.value
            || other.player != o.player
            || other.cost != o.cost
    }) {
        return Err("ambiguous card options");
    }
    Ok(o)
}

impl<'a> Batch<'a> {
    pub(super) fn new(
        seat: &'a Seat,
        initial: &'a PlayObservation,
        first: &Answer,
        names: &[String],
        timeout_s: Option<u64>,
    ) -> Result<Self, String> {
        if names.len() > 6 {
            return Err("then_play takes at most six additional cards".into());
        }
        if initial.advising.is_some() {
            return Err("a person holds the seat".into());
        }
        let d = action(seat, &initial.view)?;
        let Some([index]) = first.indices.as_deref().filter(|_| first.name.is_none()) else {
            return Err("then_play needs one initial Action play".into());
        };
        let name = d
            .options
            .iter()
            .find(|o| o.index == *index)
            .and_then(hand_play)
            .ok_or("then_play needs one initial Action play from hand")?;
        let mut cards = vec![name.to_owned()];
        for (i, name) in names.iter().enumerate() {
            let option =
                offered(d, name.trim()).map_err(|e| format!("then_play item {}: {e}", i + 1))?;
            cards.push(hand_play(option).unwrap().to_owned());
        }
        let mut hand = initial.view.you.as_ref().unwrap().hand.known.clone();
        for card in &cards {
            let count = hand.get_mut(card).filter(|n| **n > 0).ok_or_else(|| {
                format!("then_play requires enough copies of {card} in the starting hand")
            })?;
            *count -= 1;
        }
        let wait =
            Duration::from_secs(timeout_s.unwrap_or(DEFAULT_WAIT_S)).min(crate::mcp::MAX_WAIT);
        Ok(Self {
            seat,
            initial,
            cards,
            decisions: vec![],
            successor: None,
            deadline: Instant::now() + wait,
        })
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
        let note = if self.decisions.len() + 1 == self.cards.len() {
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
        let d = action(seat, &now.view)?;
        if Some(&d.id) != self.successor.as_ref() || self.decisions.contains(&d.id) {
            return Err("the next decision changed");
        }
        let name = &self.cards[self.decisions.len()];
        let option = offered(d, name)?;
        let me = now.view.you.as_ref().unwrap();
        if me.hand.known.get(name).copied().unwrap_or_default() == 0 {
            return Err("card is no longer visible in hand");
        }
        if self
            .events(now)
            .any(|e| e.player == now.view.seat && e.kind.starts_with("shuffle"))
        {
            return Err("the deck was shuffled");
        }
        if Card::from_name(name).is_some_and(|c| u32::from(c.def().plus.cards) > me.deck.count) {
            return Err("the printed draw exceeds the remaining deck");
        }
        let original = self.initial.view.decision.as_ref().unwrap();
        if d.options
            .iter()
            .filter_map(hand_play)
            .any(|card| !original.options.iter().any(|o| hand_play(o) == Some(card)))
        {
            return Err("a new Action is available");
        }
        Ok(Answer::indices(&d.id, vec![option.index]))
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
        while self.decisions.len() < self.cards.len() {
            if self.successor.is_none() {
                return Err("no confirmed consecutive decision for this seat".into());
            }
            // Local answers can all be ready in the same poll. Allow cancellation between them.
            tokio::task::yield_now().await;
            let (bound, now) = seat.observe()?.ok_or("game unavailable")?;
            let answer = self.next(&bound, &now)?;
            let expected = self.cards[self.decisions.len()].clone();
            self.submit(seat, &answer, Some(&[expected]), None).await?;
        }
        Ok(())
    }

    pub(super) async fn finish(mut self, play: &Play<'_, impl PlaySeat>) -> CallToolResult {
        let stopped = self.run(play).await.err();
        let (played, remaining) = self.cards.split_at(self.decisions.len());
        let mut summary = format!("BATCH played {}.", played.join(", "));
        if let Some(why) = &stopped {
            summary.push_str(&format!(" Stopped before {} ({why}).", remaining[0]));
        } else if let Err(why) = play.seat.wait(self.remaining_wait()).await {
            summary.push_str(&format!(" Wait failed: {why}."));
        }
        let mut batch = json!({"played":played,"decisions":self.decisions,"remaining":remaining,"stopped":stopped});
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
