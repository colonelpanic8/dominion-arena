//! The game page's model: the latest view of one seat (or of someone watching), the
//! game's change counter, the log accumulated across fetches, who plays and what was said
//! in its chat, plus the rules for turning a selection of options into an answer. Plain
//! data, so it is tested natively against real games.

use crate::api::ApiError;
use crate::cards::CardDb;
use dominion_protocol::api::{Change, LogTail, SeatView};
use dominion_protocol::lobby::{ChatMessage, GameMeta};
use dominion_protocol::{AgentDecision, AgentView, Answer, DecisionGroup, LogEntry};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GameState {
    /// The latest view; its `since_last_decision` is whatever the response carried; read
    /// the whole log from `log`.
    pub view: Option<AgentView>,
    pub version: u64,
    /// The seat deciding as of `version`, if any.
    pub deciding: Option<u8>,
    /// What the table shows beside the view, as of `version`.
    pub table: dominion_protocol::api::TableExtras,
    /// Every log entry from seq 0, without gaps.
    pub log: Vec<LogEntry>,
    /// Bumped whenever `log` changes (entries appended, cleared or rewritten).
    pub log_gen: u64,
    /// The server's count of undone answers the log was read under.
    pub undos: u64,
    /// The seat may ask to take back its last answer, as of `version`.
    pub can_undo: bool,
    /// The undo rule and the request waiting, as of `version`.
    pub undo: dominion_protocol::api::UndoState,
    /// The message of the last failed call, until the next success.
    pub error: Option<String>,
    /// An answer is on its way.
    pub answering: bool,
    /// The server has no such game, or refused the seat's token: nothing will change.
    pub gone: bool,
    /// Who plays, who is connected and what kind of game it is, as of the last response.
    pub meta: GameMeta,
    /// How far the server's clock is ahead of this browser's, in milliseconds: times the
    /// server names (`meta.forfeit_at`) are on its clock.
    pub server_ahead: i64,
    /// Bumped when a replay jumps to another point of the game: nothing animates across
    /// it.
    pub jumps: u64,
    /// The game's chat, in order.
    pub chat: Vec<ChatMessage>,
    /// The feed's chat counter the chat was last fetched at, once it has been.
    pub chat_seen: Option<u64>,
    /// Who answers the seat shown, where it isn't simply the page's own player.
    pub hold: Hold,
    /// The decision and the watching mark the server's view carried, whatever `hold`
    /// makes of them.
    pub(super) served: (Option<dominion_protocol::AgentDecision>, bool),
}

/// Who answers the decisions of the seat a page shows, where a model is at that seat.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Hold {
    /// Whoever the view says: the page's own player, or nobody here.
    #[default]
    Served,
    /// The model attached to the page's own seat holds it: its decisions aren't the
    /// page's to answer.
    Model,
    /// The page holds a seat it otherwise watches: that seat's decision as of `version`
    /// of the game.
    Taken {
        decision: Option<Box<dominion_protocol::AgentDecision>>,
        version: u64,
    },
}

/// What to do after applying a response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    Done,
    /// The response's log started after the end of ours: fetch from [`GameState::log_from`].
    Refetch,
    /// Answers were undone and the response's log doesn't start at 0: fetch from 0.
    Restart,
}

impl GameState {
    /// Says who answers the seat shown, and makes the view agree.
    pub fn set_hold(&mut self, hold: Hold) {
        if self.hold != hold {
            self.hold = hold;
            self.settle();
        }
    }

    /// Makes the view's decision the one `hold` leaves the page: none while a model holds
    /// the seat, the held seat's own while the page holds a seat it watches.
    fn settle(&mut self) {
        let Some(view) = &mut self.view else {
            return;
        };
        (view.decision, view.spectating) = match &self.hold {
            Hold::Served => self.served.clone(),
            Hold::Model => (None, self.served.1),
            Hold::Taken { decision, version } => {
                let decision = decision.as_deref().cloned();
                (decision.filter(|_| *version == self.version), false)
            }
        };
    }

    /// The seat shown is held here and deciding, and its decision hasn't come yet: it
    /// comes with the seat, after the view.
    pub fn awaits_decision(&self) -> bool {
        let Some(view) = &self.view else { return false };
        matches!(self.hold, Hold::Taken { .. })
            && view.decision.is_none()
            && view.seat.is_some()
            && self.deciding == view.seat
    }

    /// The `logFrom` to ask for next: the seq after the last one held.
    pub fn log_from(&self) -> usize {
        self.log.last().map_or(0, |e| e.seq + 1)
    }

    pub fn reset(&mut self) {
        *self = Self {
            log_gen: self.log_gen + 1,
            ..Self::default()
        };
    }

    /// Appends entries in order, skipping those already held. Stops at a gap rather
    /// than leave one, returning false.
    pub fn merge_log(&mut self, entries: &[LogEntry]) -> bool {
        let mut next = self.log_from();
        let before = next;
        for entry in entries {
            if entry.seq < next {
                continue;
            }
            if entry.seq > next {
                return false;
            }
            if next == before {
                self.log_gen += 1;
            }
            self.log.push(entry.clone());
            next += 1;
        }
        true
    }

    /// Takes in a view response (a fetch, or the answer to an answer). A view older than
    /// the one held only contributes its log.
    pub fn apply(&mut self, sv: SeatView) -> Applied {
        if self.view.is_some() && sv.undos != self.undos {
            if sv.undos < self.undos {
                return Applied::Done;
            }
            if sv.view.since_last_decision.first().map(|e| e.seq) != Some(0) {
                return Applied::Restart;
            }
            self.log.clear();
            self.log_gen += 1;
            self.undos = sv.undos;
        } else if self.view.is_none() {
            self.undos = sv.undos;
        }
        let newer = self.view.is_none() || sv.version >= self.version;
        let entries = &sv.view.since_last_decision;
        // A log from seq 0 is the whole log, which a server relaying dominion.games' may
        // have rewritten since.
        let complete = if newer && entries.first().is_some_and(|e| e.seq == 0) {
            if self.log != *entries {
                self.log.clone_from(entries);
                self.log_gen += 1;
            }
            true
        } else {
            self.merge_log(entries)
        };
        if newer {
            self.version = sv.version;
            self.served = (sv.view.decision.clone(), sv.view.spectating);
            self.view = Some(sv.view);
            self.deciding = sv.deciding;
            self.table = sv.table;
            self.can_undo = sv.can_undo;
            self.undo = sv.undo;
            self.meta = sv.meta;
            self.settle();
        }
        self.error = None;
        if complete {
            Applied::Done
        } else {
            Applied::Refetch
        }
    }

    /// Whether `sv`, the view one step on in a replay, goes on from the one held: its
    /// log is whole, or starts where the log held ends.
    pub fn goes_on(&self, sv: &SeatView) -> bool {
        let first = sv.view.since_last_decision.first().map(|e| e.seq);
        self.view.is_some() && first.is_none_or(|seq| seq == 0 || seq == self.log_from())
    }

    /// Takes in a view that is whole in itself, as one relayed from dominion.games is: it
    /// has the whole log, under counters that start again when its server reconnects or
    /// restarts. One of another game, or under other counters, replaces all that is held.
    pub fn apply_whole(&mut self, sv: SeatView) {
        let continues = (self.view.as_ref()).is_some_and(|v| v.game.id == sv.view.game.id)
            && sv.undos == self.undos
            && sv.version >= self.version;
        if !continues {
            let log_gen = self.log_gen + 1;
            *self = GameState {
                server_ahead: self.server_ahead,
                log_gen,
                ..GameState::default()
            };
        }
        self.apply(sv);
    }

    /// Whether `sv`, a view relayed from dominion.games with its log given only from
    /// `tail` on, goes on from the game held.
    pub fn follows(&self, sv: &SeatView, tail: LogTail) -> bool {
        (self.view.as_ref()).is_some_and(|v| v.game.id == sv.view.game.id)
            && sv.undos == self.undos
            && tail.since == self.version
            && sv.version >= self.version
    }

    /// Takes in such a view, which [`GameState::follows`] the game held.
    pub fn apply_tail(&mut self, mut sv: SeatView, tail: LogTail) {
        if !sv.view.since_last_decision.is_empty()
            || self.log.last().is_some_and(|e| e.seq >= tail.from)
        {
            self.log_gen += 1;
        }
        let mut log = std::mem::take(&mut self.log);
        tail.join(&mut log, std::mem::take(&mut sv.view.since_last_decision));
        self.apply(sv);
        self.log = log;
    }

    /// Whether the page may take back its seat's last answer: the seat is its own, or
    /// one it holds, and the server says there is an answer to take back.
    pub fn may_undo(&self) -> bool {
        self.can_undo
            && (self.view.as_ref().is_some_and(|v| !v.spectating)
                || matches!(self.hold, Hold::Taken { .. }))
    }

    /// Whether the page plays a seat whose answers the game's rule lets it take back.
    pub fn plays_undoable(&self) -> bool {
        self.undo.rule != dominion_protocol::lobby::UndoRule::Off
            && self.view.as_ref().is_some_and(|v| {
                v.game.running && (!v.spectating || matches!(self.hold, Hold::Taken { .. }))
            })
    }

    /// Whether a change event means the view must be fetched again.
    pub fn is_news(&self, change: Change) -> bool {
        self.view.is_none() || change.version != self.version
    }

    /// Whether a response fetched to see who is still connected says nothing new.
    pub fn is_current(&self, sv: &SeatView) -> bool {
        self.view.is_some()
            && self.error.is_none()
            && sv.version == self.version
            // But for when the server read it.
            && sv.meta.connected == self.meta.connected
            && sv.meta.forfeit_at == self.meta.forfeit_at
            && sv.meta.watchers == self.meta.watchers
            && sv.meta.ended == self.meta.ended
            && sv
                .view
                .since_last_decision
                .last()
                .is_none_or(|e| e.seq < self.log_from())
    }

    /// Whether a change event means the chat must be fetched from [`GameState::chat_from`].
    pub fn chat_is_news(&self, change: Change) -> bool {
        self.chat_seen != Some(change.chat)
    }

    /// The `after` to ask the chat for next: the number of the last message held.
    pub fn chat_from(&self) -> u64 {
        self.chat.last().map_or(0, |m| m.seq)
    }

    /// Appends the messages not held yet, fetched when the feed's chat counter was
    /// `counter`.
    pub fn merge_chat(&mut self, counter: u64, messages: Vec<ChatMessage>) {
        for m in messages {
            if m.seq > self.chat_from() {
                self.chat.push(m);
            }
        }
        self.chat_seen = Some(counter);
    }

    /// Whether the view is of someone watching: no seat's.
    pub fn watching(&self) -> bool {
        self.view.as_ref().is_some_and(|v| v.seat.is_none())
    }

    /// Records a failed answer; true if the view is stale and must be fetched again.
    pub fn answer_failed(&mut self, e: &ApiError) -> bool {
        self.answering = false;
        self.error = Some(e.message.clone());
        e.is_stale()
    }

    pub fn decision(&self) -> Option<&AgentDecision> {
        self.view.as_ref()?.decision.as_ref()
    }
}

fn bounds(d: &AgentDecision) -> (u32, u32) {
    (d.min.unwrap_or(1), d.max.unwrap_or(1))
}

fn group_of(d: &AgentDecision, index: u32) -> Option<u32> {
    d.options.iter().find(|o| o.index == index).map(|o| o.group)
}

fn group(d: &AgentDecision, g: u32) -> Option<&DecisionGroup> {
    d.groups.iter().find(|x| x.group == g)
}

/// A decision of exactly one pick, which a click on an option answers.
pub fn answers_on_click(d: &AgentDecision) -> bool {
    bounds(d) == (1, 1) && d.groups.iter().filter(|g| g.min > 0).count() <= 1
}

/// The options picked for a decision, in the order picked: for an `ordered` decision
/// that order is the answer's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    picks: Vec<u32>,
}

impl Selection {
    pub fn new(picks: Vec<u32>) -> Selection {
        Selection { picks }
    }

    pub fn picks(&self) -> &[u32] {
        &self.picks
    }

    pub fn position(&self, index: u32) -> Option<usize> {
        self.picks.iter().position(|&p| p == index)
    }

    pub fn clear(&mut self) {
        self.picks.clear();
    }

    fn in_group(&self, d: &AgentDecision, g: u32) -> usize {
        self.picks
            .iter()
            .filter(|&&p| group_of(d, p) == Some(g))
            .count()
    }

    /// Picks or unpicks an option. A full group (or decision) of one swaps its pick;
    /// a full one of more ignores further picks.
    pub fn toggle(&mut self, d: &AgentDecision, index: u32) {
        if let Some(i) = self.position(index) {
            self.picks.remove(i);
        } else {
            self.add(d, index);
        }
    }

    fn add(&mut self, d: &AgentDecision, index: u32) -> bool {
        let Some(g) = group_of(d, index) else {
            return false;
        };
        if let Some(gr) = group(d, g)
            && self.in_group(d, g) >= gr.max as usize
        {
            if gr.max != 1 {
                return false;
            }
            self.picks.retain(|&p| group_of(d, p) != Some(g));
        }
        let (_, max) = bounds(d);
        if self.picks.len() >= max as usize {
            if max != 1 {
                return false;
            }
            self.picks.clear();
        }
        self.picks.push(index);
        true
    }

    /// Picks the next unpicked option of a target's interchangeable `options`, under the
    /// same limits as [`Selection::toggle`]. False if nothing was picked.
    pub fn click(&mut self, d: &AgentDecision, options: &[u32]) -> bool {
        match options.iter().find(|&&o| self.position(o).is_none()) {
            Some(&o) => self.add(d, o),
            None => false,
        }
    }

    /// Unpicks the option of `options` picked last.
    pub fn unclick(&mut self, options: &[u32]) -> bool {
        match self.picks.iter().rposition(|p| options.contains(p)) {
            Some(i) => {
                self.picks.remove(i);
                true
            }
            None => false,
        }
    }

    /// How many of `options` are picked.
    pub fn count(&self, options: &[u32]) -> usize {
        self.picks.iter().filter(|p| options.contains(p)).count()
    }

    /// The positions in the answer of the picked ones among `options`, in answer order.
    pub fn positions(&self, options: &[u32]) -> Vec<usize> {
        (0..self.picks.len())
            .filter(|&i| options.contains(&self.picks[i]))
            .collect()
    }

    /// Moves the pick at position `from` to position `to`.
    pub fn reorder(&mut self, from: usize, to: usize) {
        if from < self.picks.len() && to < self.picks.len() {
            let p = self.picks.remove(from);
            self.picks.insert(to, p);
        }
    }

    pub fn is_legal(&self, d: &AgentDecision) -> bool {
        let (min, max) = bounds(d);
        let n = self.picks.len() as u32;
        let mut seen = std::collections::BTreeSet::new();
        (min..=max).contains(&n)
            && self
                .picks
                .iter()
                .all(|&p| seen.insert(p) && group_of(d, p).is_some())
            && d.groups.iter().all(|g| {
                let k = self.in_group(d, g.group) as u32;
                (g.min..=g.max).contains(&k)
            })
    }

    /// The answer this selection gives, if it is a legal one.
    pub fn answer(&self, d: &AgentDecision) -> Option<Answer> {
        self.is_legal(d)
            .then(|| Answer::indices(d.id.clone(), self.picks.clone()))
    }
}

/// For a decision ordering all its cards, the order they are offered in: dominion.games
/// lets that be confirmed as it stands.
pub fn default_order(d: &AgentDecision) -> Option<Vec<u32>> {
    let (min, max) = bounds(d);
    (d.ordered && min == max && max as usize == d.options.len())
        .then(|| d.options.iter().map(|o| o.index).collect())
}

/// The answer naming `input`, for a decision that takes any card's name.
pub fn name_answer(d: &AgentDecision, cards: &CardDb, input: &str) -> Option<Answer> {
    if !d.name_any {
        return None;
    }
    cards
        .card_name(input.trim())
        .map(|name| Answer::name(d.id.clone(), name))
}
