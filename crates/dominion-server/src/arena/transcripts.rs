use super::{Arena, Error, Login, Result};
use crate::house::Job;
use crate::hub::Seat;
use dominion_protocol::lobby::{OFFICIAL_GAME_PREFIX, official_game_id};
use dominion_protocol::transcript::{TranscriptInput, TranscriptPage};
use std::sync::Arc;
use tokio::sync::watch;

pub(super) fn check(input: &TranscriptInput) -> Result<()> {
    if input.attempt.is_empty()
        || input.attempt.len() > 96
        || !input
            .attempt
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        || input.block.is_empty()
        || input.block.len() > 256
        || (input.kind == dominion_protocol::transcript::TranscriptKind::Evaluation)
            != input.evaluation.is_some()
        || input
            .evaluation
            .as_ref()
            .is_some_and(|e| e.analyst.trim().is_empty() || e.analyst.len() > 256)
        || input.usage.samples.iter().any(|s| {
            s.estimated_micros.is_some()
                || s.reasoning > s.output
                || s.model.trim().is_empty()
                || s.model.len() > 256
        })
        || input.batch.as_ref().is_some_and(|b| !b.is_valid())
        || input.text.len() > 8192
        || input.offset > i64::MAX as u64
    {
        return Err(Error::BadRequest("invalid transcript entry".into()));
    }
    Ok(())
}

/// The entries of an upload's body: one entry, or an array of them in order.
pub fn uploaded(body: &[u8]) -> serde_json::Result<Vec<TranscriptInput>> {
    if body.trim_ascii_start().starts_with(b"[") {
        serde_json::from_slice(body)
    } else {
        serde_json::from_slice(body).map(|one| vec![one])
    }
}

/// Whether `game` is a dominion.games game's id here ([`official_game_id`]).
pub fn is_official(game: &str) -> bool {
    game.starts_with(OFFICIAL_GAME_PREFIX)
}

impl Arena {
    /// Fetches model prices that are due. Only a request before the first fetch ends waits
    /// for it: later ones use the last prices until new ones arrive.
    pub(crate) async fn refresh_prices(self: &Arc<Self>) {
        let tried = self.prices.tried();
        if !self.db.has_usage() || (tried && !self.prices.stale()) {
            return;
        }
        let arena = self.clone();
        let fetch = tokio::task::spawn_blocking(move || {
            if arena.prices.refresh() {
                arena.invalidate_stats();
            }
        });
        if !tried {
            let _ = fetch.await;
        }
    }

    pub(super) fn add_usage(&self, games: &mut [dominion_protocol::lobby::PastGame]) -> Result<()> {
        if !self.db.has_usage() {
            return Ok(());
        }
        let prices = self.prices.snapshot();
        for game in games {
            // A seat token grants extra access only on the transcript route.
            if is_official(&game.id) || self.hub.meta(&game.id).is_ok_and(|m| m.watchable) {
                game.usage = self.db.game_usage(&game.id, &prices)?;
            }
        }
        Ok(())
    }

    pub fn append_transcript(&self, seat: &Seat, mut inputs: Vec<TranscriptInput>) -> Result<()> {
        let meta = self.hub.meta(&seat.game)?;
        let owner = meta
            .owners
            .get(seat.seat.index())
            .and_then(Option::as_ref)
            .ok_or_else(|| {
                Error::Forbidden("only a server agent can publish its transcript".into())
            })?;
        let user = self.user(owner)?;
        if !matches!(user.login, Login::House) {
            return Err(Error::Forbidden(
                "only a server agent can publish its transcript".into(),
            ));
        }
        for input in &mut inputs {
            check(input)?;
            if let Some(e) = &mut input.evaluation {
                e.log_end = Some(self.hub.transcript_log_end(&seat.game)?);
            }
        }
        if self
            .db
            .append_transcript(&seat.game, seat.seat.0, &user.name, &inputs)?
        {
            self.invalidate_stats();
        }
        self.hub.transcript_changed(&seat.game)?;
        Ok(())
    }

    /// Adds to the transcript of the agent `job` sends to play on dominion.games. Everyone
    /// may read it, whether the game is rated or not.
    pub fn append_official_transcript(&self, job: &Job, inputs: &[TranscriptInput]) -> Result<()> {
        if job.game_id.is_empty() {
            return Err(Error::Forbidden("the agent has no game yet".into()));
        }
        inputs.iter().try_for_each(check)?;
        let game = official_game_id(&job.game_id);
        if self
            .db
            .append_transcript(&game, job.seat, &job.agent, inputs)?
        {
            self.invalidate_stats();
        }
        self.official_transcripts.send_modify(|n| *n += 1);
        Ok(())
    }

    /// A page of `game`'s transcript; `notes`: only what its notes are worked out from.
    pub fn transcript(&self, game: &str, after: u64, notes: bool) -> Result<TranscriptPage> {
        let meta = if !is_official(game) {
            Some(self.hub.meta(game)?)
        } else {
            None
        };
        let mut page = self.db.transcript(game, after, notes)?;
        if !page.entries.is_empty() {
            let setups = self.agent_setups();
            for entry in &mut page.entries {
                let mut agent = meta
                    .as_ref()
                    .and_then(|m| m.runs.get(usize::from(entry.seat)).and_then(Option::as_ref))
                    .map(|run| dominion_protocol::lobby::SeatAgent::from(&run.setup))
                    .or_else(|| {
                        setups
                            .get(&entry.agent.trim().to_lowercase())
                            .map(dominion_protocol::lobby::SeatAgent::from)
                    });
                if let Some(a) = &mut agent {
                    super::records::complete_seat_agent(a, &setups);
                    if a.model.is_some() {
                        entry.agent = a.display_name(&entry.agent);
                    }
                }
            }
        }
        Ok(page)
    }

    /// Bumped whenever a dominion.games game's transcript grows.
    pub fn official_transcript_changes(&self) -> watch::Receiver<u64> {
        self.official_transcripts.subscribe()
    }

    #[cfg(test)]
    pub(crate) fn append_transcript_raw(
        &self,
        game: &str,
        seat: u8,
        agent: &str,
        inputs: &[TranscriptInput],
    ) -> Result<()> {
        self.db.append_transcript(game, seat, agent, inputs)?;
        Ok(())
    }
}
