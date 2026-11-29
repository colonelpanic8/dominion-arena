use super::*;
use dominion_online::transport::outgoing::{Command, MatchingCriteria};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct HumanTable {
    pub table: TableDetails,
    pub mode: OnlineMode,
    pub owner: i32,
    /// Its other player is another account this server hosts, at a table one of them made.
    #[serde(default)]
    pub paired: bool,
}
impl HumanTable {
    pub fn validate_players(&self, players: &[i32], own: i32) -> Result<(), String> {
        let mut actual = players.to_vec();
        let mut expected: Vec<_> = self.table.players.iter().map(|p| p.id).collect();
        actual.sort_unstable();
        expected.sort_unstable();
        if own != self.owner
            || !(2..=3).contains(&expected.len())
            || expected.windows(2).any(|p| p[0] == p[1])
            || !expected.contains(&own)
            || actual != expected
        {
            return Err(format!(
                "REFUSED: matched player identities differ from the verified roster \
                 (table {}: expected {expected:?} as {}, got {actual:?} as {own})",
                self.table.table_id, self.owner
            ));
        }
        Ok(())
    }
    /// Whether `table` is this match's. While its game runs (`running`), the server may
    /// leave a player out of the table's list, as it did the opponent of an account
    /// coming back to its game: the list need only hold this account and none but the
    /// roster's players, and the game's snapshot is held to the whole roster.
    pub fn validate(&self, table: &TableDetails, own: i32, running: bool) -> Result<(), String> {
        let listed: Vec<i32> = table.players.iter().map(|p| p.id).collect();
        let roster: Vec<i32> = self.table.players.iter().map(|p| p.id).collect();
        let partial = running && listed.contains(&own) && listed.iter().all(|p| roster.contains(p));
        self.validate_players(if partial { &roster } else { &listed }, own)?;
        if table.table_id != self.table.table_id
            || !table.bots.is_empty()
            || self.mode == OnlineMode::Bots
            || table.rules.iter().filter(|(r, _)| r.id == 19).count() != 1
            || !table.rules.iter().any(|(r, _)| {
                r.id == 19 && r.value == RuleValue::Boolean(self.mode == OnlineMode::Rated)
            })
        {
            return Err("REFUSED: matched table identity, opponents or rating rule changed".into());
        }
        Ok(())
    }
}
const SEARCH_GRACE: Duration = Duration::from_secs(8);
pub(super) fn criteria(
    mode: OnlineMode,
    options: &OnlineMatching,
    searching: bool,
) -> Result<Vec<u8>, String> {
    if mode == OnlineMode::Bots
        || !(2..=3).contains(&options.players)
        || options.timer > 3
        || !(-100..=100).contains(&options.min_rating)
        || !(-100..=100).contains(&options.max_rating)
        || options.min_rating > options.max_rating
    {
        return Err("REJECTED: choose 2–3 players, a standard timer and an ordered rating range within -100..100".into());
    }
    Command::RequestAutomatch {
        criteria: MatchingCriteria {
            bot: 0,
            human: searching,
            min_rating: options.min_rating,
            max_rating: options.max_rating,
            preferences: vec![
                (0, 0),
                (1, if options.players == 2 { 2 } else { 0 }),
                (2, if mode == OnlineMode::Rated { 2 } else { 0 }),
                (3, 0),
            ],
            timers: (0..4)
                .map(|n| {
                    (
                        n,
                        if n == i32::from(options.timer) {
                            n + 1
                        } else {
                            -1
                        },
                    )
                })
                .collect(),
        },
    }
    .encode()
    .map_err(|e| e.to_string())
}
impl Runtime {
    pub(super) fn awaiting_match(&self) -> bool {
        self.search.is_some() && self.human.is_none() && self.update.mode != OnlineMode::Bots
    }
    pub(super) async fn start_match(
        &mut self,
        mode: OnlineMode,
        options: OnlineMatching,
    ) -> Result<(), String> {
        self.update.view()?;
        let bytes = criteria(mode, &options, true)?;
        if self.update.reducer.running || self.update.searching || self.search.is_some() {
            return Err("REFUSED: a game or matchmaking search already exists".into());
        }
        self.leave_finished().await?;
        self.human = None;
        self.completed_table = None;
        self.pending_match.clear();
        self.update.reducer.invalidate();
        self.update.mode = mode;
        self.search = Some(options);
        self.queue_status = None;
        self.update.queue_feedback.clear();
        self.send(bytes).await?;
        while self.queue_status.is_none() && self.human.is_none() {
            self.receive().await?;
        }
        // dominion.games can report a search as not started and still match it later.
        let grace = tokio::time::Instant::now() + SEARCH_GRACE;
        while !self.update.searching && self.human.is_none() {
            match tokio::time::timeout_at(grace, self.receive()).await {
                Ok(received) => received?,
                Err(_) => break,
            }
        }
        if !self.update.searching && self.human.is_none() {
            let feedback = self.update.queue_feedback.join("; ");
            self.cancel_match().await?;
            if self.human.is_none() {
                return Err(format!("Matchmaking was not started: {feedback}"));
            }
        }
        Ok(())
    }
    pub(super) async fn cancel_match(&mut self) -> Result<(), String> {
        if let Some(options) = &self.search {
            let bytes = criteria(self.update.mode, options, false)?;
            self.queue_status = None;
            self.send(bytes).await?;
            while self.queue_status != Some(false) && self.human.is_none() {
                self.receive().await?;
            }
            self.search = None;
            if self.human.is_none() {
                self.pending_match.clear();
            }
        }
        while self.human.is_some() && self.update.searching {
            self.receive().await?;
        }
        Ok(())
    }
}
