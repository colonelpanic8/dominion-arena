//! What the agents said of their moves, their plans and how their games stood, placed in
//! the game: each note at the first log line the move it came with made. Worked out
//! from the agents' transcripts (`Notes`, pure), read for a game as its notes page and
//! followed (`use_notes`).

use crate::api;
use dioxus::prelude::*;
use dominion_protocol::LogEntry;
use dominion_protocol::transcript::{
    EvaluationStatus, TranscriptEntry, TranscriptKind as Kind, TranscriptPage,
};
use futures_util::StreamExt;
use std::borrow::Cow;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    /// Why the move was made.
    Why,
    /// The plan for the game, from that move on.
    Plan,
    /// How the game stood and what held the deck back.
    Read,
}

impl NoteKind {
    pub fn label(self) -> &'static str {
        match self {
            NoteKind::Why => "Why",
            NoteKind::Plan => "Plan",
            NoteKind::Read => "Assessment",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    FarBehind,
    Behind,
    SlightlyBehind,
    Even,
    SlightlyAhead,
    Ahead,
    FarAhead,
    Unclear,
}

impl Standing {
    /// Those that place the game, best first.
    pub const LEVELS: [Standing; 7] = [
        Standing::FarAhead,
        Standing::Ahead,
        Standing::SlightlyAhead,
        Standing::Even,
        Standing::SlightlyBehind,
        Standing::Behind,
        Standing::FarBehind,
    ];

    pub fn parse(word: &str) -> Option<Standing> {
        Some(match word.trim() {
            "far behind" => Standing::FarBehind,
            "behind" => Standing::Behind,
            "slightly behind" => Standing::SlightlyBehind,
            "even" => Standing::Even,
            "slightly ahead" => Standing::SlightlyAhead,
            "ahead" => Standing::Ahead,
            "far ahead" => Standing::FarAhead,
            "unclear" => Standing::Unclear,
            _ => return None,
        })
    }

    pub fn word(self) -> &'static str {
        match self {
            Standing::FarBehind => "far behind",
            Standing::Behind => "behind",
            Standing::SlightlyBehind => "slightly behind",
            Standing::Even => "even",
            Standing::SlightlyAhead => "slightly ahead",
            Standing::Ahead => "ahead",
            Standing::FarAhead => "far ahead",
            Standing::Unclear => "unclear",
        }
    }

    /// Its CSS class: `standing-far-behind`.
    pub fn class(self) -> String {
        format!("standing-{}", self.word().replace(' ', "-"))
    }

    /// How far ahead, from -3 to 3. An unclear game is nowhere on that line.
    pub fn level(self) -> Option<i8> {
        Some(match self {
            Standing::FarBehind => -3,
            Standing::Behind => -2,
            Standing::SlightlyBehind => -1,
            Standing::Even => 0,
            Standing::SlightlyAhead => 1,
            Standing::Ahead => 2,
            Standing::FarAhead => 3,
            Standing::Unclear => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub seat: u8,
    pub agent: String,
    pub kind: NoteKind,
    pub text: String,
    /// A read's judgement of the game.
    pub standing: Option<Standing>,
    /// The move it came with, as the agent's harness named it: "Buy Smithy ($4)".
    pub action: String,
    /// The first log entry the move it came with made.
    pub seq: usize,
    /// It is what the model wrote before the move, not a note given with it.
    pub prose: bool,
}

/// The most of what a model wrote before a move that stands in for its `why`.
const PROSE_CHARS: usize = 1200;

/// What a move said, until the move's first log line places it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Said {
    why: Option<String>,
    plan: Option<String>,
    read: Option<String>,
    standing: Option<Standing>,
    prose: Option<String>,
    action: String,
}

impl Said {
    fn is_empty(&self) -> bool {
        *self == Said::default()
    }

    /// Its notes, the move's first log entry being `seq`.
    fn notes(self, seat: u8, agent: &str, seq: usize) -> Vec<Note> {
        let note = |kind, text, standing, prose| Note {
            seat,
            agent: agent.to_string(),
            kind,
            text,
            standing,
            action: self.action.clone(),
            seq,
            prose,
        };
        let mut notes = vec![];
        if let Some(plan) = self.plan {
            notes.push(note(NoteKind::Plan, plan, None, false));
        }
        if self.read.is_some() || self.standing.is_some() {
            let text = self.read.unwrap_or_default();
            notes.push(note(NoteKind::Read, text, self.standing, false));
        }
        match (self.why, self.prose) {
            (Some(why), _) => notes.push(note(NoteKind::Why, why, None, false)),
            (None, Some(prose)) => notes.push(note(NoteKind::Why, prose, None, true)),
            (None, None) => {}
        }
        notes
    }
}

/// One seat's transcript, as far as it has been read.
#[derive(Clone, Debug, Default)]
struct Seat {
    /// What the model has written since its last move, by block.
    messages: Vec<(String, String)>,
    /// The full reply before the first move, even when that move has its own why.
    opening: Option<String>,
    first_move: Option<usize>,
    /// The notes of the move being made.
    saying: Said,
    /// The last move's, waiting for a log line.
    moved: Option<Said>,
    /// The last log entry its transcript has.
    seen: Option<usize>,
    /// The last move's notes until that log line comes, where it will be: the entry
    /// after the last the seat was shown. A seat hears of its turn's last move only
    /// once it is asked again, a turn of every other player's later.
    waiting: Vec<Note>,
}

impl Seat {
    fn opening_move(&self) -> bool {
        self.first_move.is_none() && self.moved.is_none()
    }

    fn written(&self) -> Option<String> {
        let blocks: Vec<_> = self
            .messages
            .iter()
            .map(|(_, text)| text.trim())
            .filter(|text| !text.is_empty())
            .collect();
        (!blocks.is_empty()).then(|| blocks.join("\n\n"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnalystReport {
    pub seat: u8,
    pub player: String,
    pub analyst: Option<String>,
    pub attempt: String,
    pub turn: Option<u64>,
    pub text: String,
    pub duration_ms: Option<u64>,
    time: u64,
    arrived: usize,
    initial: EvaluationStatus,
    changed: Option<(usize, EvaluationStatus)>,
}

impl AnalystReport {
    pub fn delivery(&self) -> EvaluationStatus {
        self.changed.map_or(self.initial, |(_, delivery)| delivery)
    }
}

/// A compact note embedded in a player tool result from an older runner.
fn legacy_report(text: &str) -> Option<(Option<u64>, &str)> {
    let mut text = text
        .split_once("Initial view and card reference:\n")
        .map_or(text, |(_, view)| view);
    while text.starts_with("Created At: ") || text.starts_with("Completed At: ") {
        text = text.split_once('\n')?.1;
    }
    let (turn, rest) = if let Some(body) = text.strip_prefix("Opening analyst (initial kingdom): ")
    {
        (None, body)
    } else {
        let (turn, body) = text
            .strip_prefix("Strategy analyst (turn ")?
            .split_once("): ")?;
        (Some(turn.parse().ok()?), body)
    };
    let body = rest
        .split_once("\n\n")
        .map_or(rest, |(before, _)| before)
        .trim();
    (!body.is_empty()).then_some((turn, body))
}

#[derive(Clone, Debug, Default)]
pub struct Notes {
    pub notes: Vec<Note>,
    pub evaluations: Vec<AnalystReport>,
    pub next: u64,
    seats: BTreeMap<u8, Seat>,
    /// Indices into `notes`, grouped by log `seq` for O(log N) range queries.
    by_seq: BTreeMap<usize, Vec<usize>>,
}

fn put(text: &mut Option<String>, more: &str, append: bool) {
    match text {
        Some(text) if append => text.push_str(more),
        _ => *text = Some(more.to_string()),
    }
}

fn shortened(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(PROSE_CHARS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// Lookups and automatic treasure plays can come in the middle of a player's opening.
pub fn preliminary(action: &str, has_notes: bool) -> bool {
    action.starts_with("Look up ")
        || (!has_notes && matches!(action, "Play Treasures" | "Autoplay Treasures"))
}

impl Notes {
    /// Read the notes out of a full transcript without copying prompts and tool output.
    pub fn merge_transcript(&mut self, page: &TranscriptPage) {
        for entry in &page.entries {
            let a = &entry.activity;
            if entry.sequence > self.next
                && (Kind::FOR_NOTES.contains(&a.kind)
                    || (matches!(a.kind, Kind::Result | Kind::Observation)
                        && legacy_report(&a.text).is_some()))
            {
                self.read(entry.clone());
            }
        }
        self.next = self.next.max(page.next);
    }

    /// Reads on: `page` follows what was merged before, and what was is skipped.
    pub fn merge(&mut self, page: TranscriptPage) {
        for entry in page.entries {
            if entry.sequence > self.next {
                self.next = entry.sequence;
                self.read(entry);
            }
        }
        self.next = self.next.max(page.next);
    }

    fn read(&mut self, entry: TranscriptEntry) {
        let TranscriptEntry {
            seat: at,
            agent,
            activity: a,
            ..
        } = entry;
        let seat = self.seats.entry(at).or_default();
        match a.kind {
            Kind::Evaluation => {
                let Some(e) = a.evaluation else { return };
                let end = e.log_end.unwrap_or(usize::MAX);
                let existing = self
                    .evaluations
                    .iter_mut()
                    .find(|n| n.seat == at && n.attempt == a.attempt && n.turn == e.turn);
                if a.append {
                    if let Some(n) = existing {
                        n.text.push_str(&a.text);
                        if !a.text.is_empty() {
                            n.arrived = n.arrived.max(end);
                        }
                        if n.delivery() != e.delivery {
                            n.changed = Some((end, e.delivery));
                        }
                    }
                } else {
                    let report = AnalystReport {
                        seat: at,
                        player: agent,
                        analyst: Some(e.analyst),
                        attempt: a.attempt,
                        turn: e.turn,
                        text: a.text,
                        duration_ms: existing
                            .as_ref()
                            .filter(|n| n.initial == EvaluationStatus::Writing)
                            .map(|n| a.time.saturating_sub(n.time)),
                        time: a.time,
                        arrived: end,
                        initial: e.delivery,
                        changed: None,
                    };
                    if let Some(n) = existing {
                        *n = report;
                    } else {
                        self.evaluations.push(report);
                    }
                }
            }
            Kind::Result | Kind::Observation => {
                if let Some((turn, body)) = legacy_report(&a.text)
                    && !self
                        .evaluations
                        .iter()
                        .any(|n| n.seat == at && n.attempt == a.attempt && n.turn == turn)
                {
                    self.evaluations.push(AnalystReport {
                        seat: at,
                        player: agent,
                        analyst: None,
                        attempt: a.attempt,
                        turn,
                        text: body.to_string(),
                        duration_ms: None,
                        time: a.time,
                        arrived: seat.seen.map_or(0, |s| s + 1),
                        initial: EvaluationStatus::Delivered,
                        changed: None,
                    });
                }
            }
            Kind::Message => match seat.messages.iter_mut().find(|(b, _)| *b == a.block) {
                Some((_, text)) if a.append => text.push_str(&a.text),
                Some((_, text)) => *text = a.text,
                None => seat.messages.push((a.block, a.text)),
            },
            Kind::Why => put(&mut seat.saying.why, &a.text, a.append),
            Kind::Plan => put(&mut seat.saying.plan, &a.text, a.append),
            Kind::Read => put(&mut seat.saying.read, &a.text, a.append),
            Kind::Standing => seat.saying.standing = Standing::parse(&a.text),
            Kind::Action => {
                // Looking a card up is no move, and what was written before the
                // Treasures were played is about the buy after them.
                if preliminary(&a.text, !seat.saying.is_empty()) {
                    return;
                }
                let mut said = std::mem::take(&mut seat.saying);
                let first = seat.opening_move();
                if (first || said.why.is_none())
                    && let Some(text) = seat.written()
                {
                    if said.why.is_none() {
                        said.prose = Some(shortened(&text));
                    }
                    if first {
                        seat.opening = Some(text);
                    }
                }
                seat.messages.clear();
                // A move refused made no log line: what it said of the plan and the
                // position stands, unless the move made instead says it again.
                if let Some(refused) = seat.moved.take() {
                    said.plan = said.plan.or(refused.plan);
                    said.read = said.read.or(refused.read);
                    said.standing = said.standing.or(refused.standing);
                }
                said.action = a.text;
                let next = seat.seen.map_or(0, |seen| seen + 1);
                seat.waiting = said.clone().notes(at, &agent, next);
                seat.moved = Some(said);
            }
            Kind::Game => {
                let Some(seq) = a.block.strip_prefix("game/").and_then(|s| s.parse().ok()) else {
                    return;
                };
                seat.seen = seat.seen.max(Some(seq));
                if let Some(said) = seat.moved.take() {
                    seat.first_move.get_or_insert(seq);
                    seat.waiting.clear();
                    let start = self.notes.len();
                    self.notes.extend(said.notes(at, &agent, seq));
                    self.by_seq
                        .entry(seq)
                        .or_default()
                        .extend(start..self.notes.len());
                }
            }
            _ => {}
        }
    }

    /// The player's opening remarks, including a reply still being written live.
    pub fn opening_reply(&self, seat: u8) -> Option<Cow<'_, str>> {
        let seat = self.seats.get(&seat)?;
        if seat.opening_move() {
            seat.written().map(Cow::Owned)
        } else {
            seat.opening.as_deref().map(Cow::Borrowed)
        }
    }

    /// The seats with notes, each with its agent's name.
    pub fn agents(&self) -> BTreeMap<u8, String> {
        self.all()
            .map(|n| (n.seat, n.agent.clone()))
            .chain(self.evaluations.iter().map(|n| (n.seat, n.player.clone())))
            .collect()
    }

    /// Every note: those placed, then each seat's still waiting for its log line.
    fn all(&self) -> impl DoubleEndedIterator<Item = &Note> {
        (self.notes.iter()).chain(self.seats.values().flat_map(|seat| &seat.waiting))
    }

    /// A seat's notes of one kind, oldest first.
    pub fn of(&self, seat: u8, kind: NoteKind) -> impl DoubleEndedIterator<Item = &Note> {
        self.all().filter(move |n| n.seat == seat && n.kind == kind)
    }

    /// Each seat's judgements of its game as a line: its assessments that place it
    /// (`Standing::level`: an unclear one is no point), each with where it falls across
    /// the game's turns (`Turns::across`). Of two made in one turn the later is.
    pub fn standings(&self, turns: &Turns) -> Vec<(u8, Vec<(f64, &Note)>)> {
        let line = |seat| {
            let mut points: Vec<(f64, &Note)> = vec![];
            let placed = |n: &&Note| n.standing.and_then(Standing::level).is_some();
            for note in self.of(seat, NoteKind::Read).filter(placed) {
                let across = turns.across(note.seq);
                if points.last().is_some_and(|last| last.0 == across) {
                    points.pop();
                }
                points.push((across, note));
            }
            points
        };
        (self.agents().into_keys())
            .map(|seat| (seat, line(seat)))
            .filter(|(_, points)| !points.is_empty())
            .collect()
    }

    /// The notes as they stood when the log ended before entry `end`: those placed in
    /// it, and a seat's last move's once it holds every entry that seat saw.
    pub fn before(&self, end: usize) -> Notes {
        let mut notes = self.clone();
        notes.notes.retain(|n| n.seq < end);
        notes.by_seq.clear();
        for (idx, n) in notes.notes.iter().enumerate() {
            notes.by_seq.entry(n.seq).or_default().push(idx);
        }
        notes
            .evaluations
            .retain(|n| n.arrived <= end && n.initial != EvaluationStatus::Writing);
        for n in &mut notes.evaluations {
            n.changed = n.changed.filter(|(at, _)| *at <= end);
        }
        for seat in notes.seats.values_mut() {
            seat.messages.clear();
            seat.waiting.retain(|n| n.seq <= end);
            if seat
                .first_move
                .map_or(seat.waiting.is_empty(), |seq| seq >= end)
            {
                seat.opening = None;
            }
        }
        notes
    }

    /// The notes placed at log entries `from..until`.
    pub fn within(&self, from: usize, until: usize) -> Vec<Note> {
        if from >= until {
            return vec![];
        }
        let mut indices: Vec<usize> = self
            .by_seq
            .range(from..until)
            .flat_map(|(_, ids)| ids.iter().copied())
            .collect();
        if indices.len() > 1 {
            indices.sort_unstable();
        }
        let mut out: Vec<Note> = indices.into_iter().map(|i| self.notes[i].clone()).collect();
        for seat in self.seats.values() {
            for note in &seat.waiting {
                if (from..until).contains(&note.seq) {
                    out.push(note.clone());
                }
            }
        }
        out
    }
}

/// A turn as the log starts it: its first entry, whose it is and that player's count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Turn {
    seq: usize,
    player: Option<u8>,
    number: u32,
}

/// A game's turns so far, read from its log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Turns(Vec<Turn>);

impl Turns {
    pub fn of(log: &[LogEntry]) -> Turns {
        let turn = |e: &LogEntry| {
            Some(Turn {
                seq: e.seq,
                player: e.player,
                number: e.turn_number()?,
            })
        };
        Turns(log.iter().filter_map(turn).collect())
    }

    fn index(&self, seq: usize) -> Option<usize> {
        self.0.partition_point(|t| t.seq <= seq).checked_sub(1)
    }

    /// The turn a log entry was made in, as "turn 5" or, in another player's, "P2's turn 5".
    pub fn name(&self, seq: usize, seat: u8) -> Option<String> {
        let turn = self.0[self.index(seq)?];
        Some(match turn.player {
            Some(p) if p != seat => format!("P{}'s turn {}", p + 1, turn.number),
            _ => format!("turn {}", turn.number),
        })
    }

    /// How many turns `seat` has started since log entry `seq`.
    pub fn since(&self, seq: usize, seat: u8) -> usize {
        let start = self.0.partition_point(|t| t.seq <= seq);
        self.0[start..]
            .iter()
            .filter(|t| t.player == Some(seat))
            .count()
    }

    /// Where a log entry falls across the game so far, from 0 to 1: the middle of its
    /// turn, every turn as wide as the others.
    pub fn across(&self, seq: usize) -> f64 {
        match self.index(seq) {
            Some(i) => (i as f64 + 0.5) / self.0.len() as f64,
            None => 0.0,
        }
    }

    /// Each turn number with where its first turn starts, as `across` measures.
    pub fn rounds(&self) -> Vec<(f64, u32)> {
        let mut rounds: Vec<(f64, u32)> = vec![];
        for (i, turn) in self.0.iter().enumerate() {
            if rounds.last().is_none_or(|last| turn.number > last.1) {
                rounds.push((i as f64 / self.0.len() as f64, turn.number));
            }
        }
        rounds
    }
}

/// A game's notes, read and then followed while `game` names its transcript. A game
/// without one, or one the viewer may not read, has none.
pub fn use_notes(game: Memo<Option<String>>) -> Signal<Notes> {
    let mut notes = use_signal(Notes::default);
    let mut cursor = use_signal(|| 0);
    let mut loaded = use_signal(|| None::<String>);
    let account = crate::account::use_account();
    use_resource(move || {
        let _ = account.name();
        let game = game();
        async move {
            if loaded.peek().as_ref() != game.as_ref() {
                cursor.set(0);
                notes.set(Notes::default());
                loaded.set(game.clone());
            }
            let Some(game) = game else { return };
            let token = crate::session::seats(&game)
                .first()
                .map(|s| s.token.clone());
            let refresh = |game: String, token: Option<String>| async move {
                loop {
                    let after = *cursor.peek();
                    let page = api::transcript_notes(&game, token.as_deref(), after).await?;
                    let more = page.more;
                    cursor.set(page.next);
                    if !page.entries.is_empty() {
                        notes.write().merge(page);
                    }
                    if !more {
                        return api::Result::Ok(());
                    }
                }
            };
            if refresh(game.clone(), token.clone()).await.is_err() {
                return;
            }
            let (send, mut receive) = futures_channel::mpsc::unbounded();
            let changed = async {
                while receive.next().await.is_some() {
                    // A transcript grows a line at a time while a model writes, and
                    // a note waits on its move's log line anyway: read on once it rests.
                    crate::platform::sleep(1500).await;
                    while receive.try_recv().is_ok() {}
                    let _ = refresh(game.clone(), token.clone()).await;
                }
            };
            let feed = api::watch_transcript(&game, token.as_deref(), move |_| {
                let _ = send.unbounded_send(());
            });
            futures_util::future::join(feed, changed).await;
        }
    });
    notes
}

#[cfg(test)]
mod tests {
    use super::*;
    use dominion_protocol::transcript::TranscriptInput;

    fn page(entries: &[(u8, Kind, &str, &str, bool)]) -> TranscriptPage {
        let entries: Vec<_> = (1..)
            .zip(entries)
            .map(
                |(sequence, &(seat, kind, block, text, append))| TranscriptEntry {
                    sequence,
                    seat,
                    agent: format!("Agent {seat}"),
                    activity: TranscriptInput {
                        usage: Default::default(),
                        evaluation: None,
                        batch: None,
                        attempt: "attempt".into(),
                        offset: sequence,
                        time: sequence,
                        kind,
                        block: block.into(),
                        text: text.into(),
                        append,
                    },
                },
            )
            .collect();
        TranscriptPage {
            next: entries.len() as u64,
            entries,
            more: false,
        }
    }

    fn placed(notes: &Notes) -> Vec<(u8, NoteKind, &str, usize, bool)> {
        (notes.notes.iter())
            .map(|n| (n.seat, n.kind, n.text.as_str(), n.seq, n.prose))
            .collect()
    }

    #[test]
    fn analyst_reports_arrive_and_change_delivery_at_distinct_replay_positions() {
        use dominion_protocol::transcript::Evaluation;
        let mut page = page(&[
            (1, Kind::Evaluation, "analyst/turn-5", "", false),
            (
                1,
                Kind::Evaluation,
                "analyst/turn-5",
                "Long report.\n\n",
                false,
            ),
            (
                1,
                Kind::Evaluation,
                "analyst/turn-5",
                "Compact advice.",
                true,
            ),
            (1, Kind::Evaluation, "analyst/turn-5", "", true),
            (
                1,
                Kind::Result,
                "tool",
                "Created At: now\nCompleted At: now\nStrategy analyst (turn 5): Compact advice.\n\nDECISION",
                false,
            ),
            (
                0,
                Kind::Result,
                "tool",
                "Opening analyst (initial kingdom): Old opening.\n\nDECISION",
                false,
            ),
        ]);
        for (e, (delivery, end)) in page.entries.iter_mut().zip([
            (EvaluationStatus::Writing, 5),
            (EvaluationStatus::NotSent, 9),
            (EvaluationStatus::NotSent, 10),
            (EvaluationStatus::Delivered, 13),
        ]) {
            e.activity.evaluation = Some(Evaluation {
                analyst: "Research".into(),
                turn: Some(5),
                delivery,
                log_end: Some(end),
            });
        }
        let mut notes = Notes::default();
        notes.merge(page.clone());
        notes.merge(page);
        assert_eq!(notes.evaluations.len(), 2);
        assert_eq!(notes.agents().len(), 2);
        let report = &notes.evaluations[0];
        assert_eq!(report.text, "Long report.\n\nCompact advice.");
        assert_eq!(report.analyst.as_deref(), Some("Research"));
        assert_eq!(report.duration_ms, Some(1));
        assert_eq!(notes.before(9).evaluations.len(), 1);
        assert_eq!(
            notes.before(10).evaluations[0].delivery(),
            EvaluationStatus::NotSent
        );
        assert_eq!(
            notes.before(13).evaluations[0].delivery(),
            EvaluationStatus::Delivered
        );
        assert_eq!(notes.evaluations[1].text, "Old opening.");
        assert!(notes.notes.is_empty());
    }

    #[test]
    fn a_moves_notes_are_placed_at_the_first_log_line_it_made() {
        let all = page(&[
            (0, Kind::Game, "game/1", "Ada starts turn 1", false),
            (0, Kind::Plan, "plan-2", "Smithy money", false),
            (0, Kind::Standing, "standing-3", "far ahead", false),
            (0, Kind::Read, "read-4", "no draw yet", false),
            (0, Kind::Why, "why-5", "first draw card", false),
            (0, Kind::Action, "action-6", "Buy Smithy ($4)", false),
            // The other seat hears of the buy first, and its lines are its own.
            (1, Kind::Game, "game/1", "Ada starts turn 1", false),
            (1, Kind::Game, "game/2", "Ada buys a Smithy", false),
            (1, Kind::Action, "action-9", "Buy Silver ($3)", false),
            (0, Kind::Game, "game/2", "Ada buys a Smithy", false),
            (0, Kind::Game, "game/3", "Bo buys a Silver", false),
            (1, Kind::Game, "game/3", "Bo buys a Silver", false),
        ]);
        let mut notes = Notes::default();
        notes.merge(all.clone());
        notes.merge(all);
        assert_eq!(
            placed(&notes),
            [
                (0, NoteKind::Plan, "Smithy money", 2, false),
                (0, NoteKind::Read, "no draw yet", 2, false),
                (0, NoteKind::Why, "first draw card", 2, false),
            ]
        );
        assert_eq!(notes.notes[1].standing, Some(Standing::FarAhead));
        assert_eq!(Standing::FarAhead.class(), "standing-far-ahead");
        assert_eq!(notes.within(2, 3).len(), 3);
        assert!(notes.within(3, 9).is_empty());
    }

    #[test]
    fn a_moves_notes_show_before_its_log_line_comes() {
        let all = page(&[
            (0, Kind::Game, "game/7", "Ada starts turn 3", false),
            (0, Kind::Standing, "s", "ahead", false),
            (0, Kind::Why, "w", "nothing better at $2", false),
            (0, Kind::Action, "a", "End Buys", false),
            (0, Kind::Game, "game/8", "Ada draws 5 cards", false),
        ]);
        let mut moved = all.clone();
        moved.entries.truncate(4);
        moved.next = 4;
        let mut notes = Notes::default();
        notes.merge(moved);
        let said = |notes: &Notes| -> Vec<(NoteKind, usize)> {
            let kinds = [NoteKind::Read, NoteKind::Why];
            (kinds.into_iter())
                .flat_map(|kind| notes.of(0, kind).map(move |n| (kind, n.seq)))
                .collect()
        };
        assert_eq!(said(&notes), [(NoteKind::Read, 8), (NoteKind::Why, 8)]);
        assert_eq!(notes.within(8, 9).len(), 2);
        assert!(notes.notes.is_empty());
        notes.merge(all);
        assert_eq!(said(&notes), [(NoteKind::Read, 8), (NoteKind::Why, 8)]);
        assert_eq!(notes.notes.len(), 2);
    }

    #[test]
    fn a_game_looked_back_at_has_the_notes_made_by_then() {
        let mut notes = Notes::default();
        notes.merge(page(&[
            (0, Kind::Game, "game/0", "Ada starts turn 1", false),
            (0, Kind::Standing, "s1", "even", false),
            (0, Kind::Action, "a1", "Buy Silver ($3)", false),
            (0, Kind::Game, "game/1", "Ada buys a Silver", false),
            (0, Kind::Game, "game/2", "Ada starts turn 2", false),
            (0, Kind::Standing, "s2", "ahead", false),
            (0, Kind::Action, "a2", "Buy Province ($8)", false),
            (0, Kind::Game, "game/3", "Ada buys a Province", false),
            (0, Kind::Standing, "s3", "far ahead", false),
            (0, Kind::Action, "a3", "End Buys", false),
        ]));
        let read = |end| -> Vec<Option<Standing>> {
            let notes = notes.before(end);
            notes.of(0, NoteKind::Read).map(|n| n.standing).collect()
        };
        assert!(read(1).is_empty());
        assert_eq!(read(2), [Some(Standing::Even)]);
        assert_eq!(read(3), [Some(Standing::Even)]);
        // The last move's line never came: its note is there once the log is whole.
        assert_eq!(read(4).len(), 3);
    }

    fn entry(seq: usize, kind: &str, player: u8, text: &str) -> LogEntry {
        LogEntry {
            seq,
            kind: kind.into(),
            player: Some(player),
            card: None,
            text: text.into(),
        }
    }

    #[test]
    fn standings_are_lines_across_the_turns_without_the_unclear_ones() {
        let mut notes = Notes::default();
        notes.merge(page(&[
            (0, Kind::Standing, "s1", "slightly behind", false),
            (0, Kind::Action, "a1", "Buy Silver ($3)", false),
            (0, Kind::Game, "game/10", "Ada buys a Silver", false),
            (1, Kind::Standing, "s2", "unclear", false),
            (1, Kind::Action, "a2", "Buy Silver ($3)", false),
            (1, Kind::Game, "game/20", "Bo buys a Silver", false),
            (0, Kind::Standing, "s3", "ahead", false),
            (0, Kind::Action, "a3", "Buy Gold ($6)", false),
            (0, Kind::Game, "game/30", "Ada buys a Gold", false),
            (0, Kind::Standing, "s4", "far ahead", false),
            (0, Kind::Action, "a4", "Buy Gold ($6)", false),
            (0, Kind::Game, "game/31", "Ada buys a Gold", false),
            (1, Kind::Standing, "s5", "slightly ahead", false),
            (1, Kind::Action, "a5", "Buy Gold ($6)", false),
            (1, Kind::Game, "game/50", "Bo buys a Gold", false),
        ]));
        let turns = Turns::of(&[
            entry(9, "turn-start", 0, "Ada starts turn 1"),
            entry(19, "turn-start", 1, "Bo starts turn 1"),
            entry(29, "turn-start", 0, "Ada starts turn 2"),
            entry(49, "turn-start", 1, "Bo starts turn 2"),
        ]);
        let lines = notes.standings(&turns);
        let line = |i: usize| -> Vec<(f64, Option<Standing>, &str)> {
            let points = lines[i].1.iter();
            points
                .map(|(x, n)| (*x, n.standing, n.action.as_str()))
                .collect()
        };
        assert_eq!(lines.iter().map(|l| l.0).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(
            line(0),
            [
                (0.125, Some(Standing::SlightlyBehind), "Buy Silver ($3)"),
                (0.625, Some(Standing::FarAhead), "Buy Gold ($6)"),
            ]
        );
        assert_eq!(
            line(1),
            [(0.875, Some(Standing::SlightlyAhead), "Buy Gold ($6)")]
        );
        assert!(Notes::default().standings(&turns).is_empty());
    }

    #[test]
    fn opening_replies_survive_explicit_move_notes_and_respect_the_replay_cursor() {
        let long = "A".repeat(PROSE_CHARS + 1);
        let all = page(&[
            (0, Kind::Message, "m1", "draft", true),
            (0, Kind::Message, "m1", "Open ", false),
            (0, Kind::Message, "m1", "Silver.", true),
            (0, Kind::Action, "lookup", "Look up Smithy", false),
            (0, Kind::Action, "treasures", "Play Treasures", false),
            (0, Kind::Game, "game/1", "Ada plays 3 Coppers", false),
            (0, Kind::Message, "m2", &long, false),
            (0, Kind::Why, "why", "For payload.", false),
            (0, Kind::Action, "a1", "Buy Silver ($3)", false),
            (0, Kind::Game, "game/2", "Ada buys a Silver", false),
            (1, Kind::Action, "a2", "Buy Silver ($3)", false),
            (1, Kind::Game, "game/3", "Bo buys a Silver", false),
            (1, Kind::Message, "m3", "Later reply", false),
            (1, Kind::Action, "a3", "Buy Gold ($6)", false),
            (0, Kind::Message, "m4", "Changed my mind", false),
            (0, Kind::Action, "a4", "Buy Gold ($6)", false),
        ]);
        let mut notes = Notes::default();
        let mut start = all.clone();
        start.entries.truncate(7);
        start.next = 7;
        notes.merge(start);
        let expected = format!("Open Silver.\n\n{long}");
        assert_eq!(notes.opening_reply(0).as_deref(), Some(expected.as_str()));
        assert_eq!(notes.before(2).opening_reply(0), None);
        notes.merge(all);
        assert_eq!(
            notes.of(0, NoteKind::Why).next().unwrap().text,
            "For payload."
        );
        assert_eq!(notes.before(2).opening_reply(0), None);
        assert_eq!(
            notes.before(3).opening_reply(0).as_deref(),
            Some(expected.as_str())
        );
        assert_eq!(notes.opening_reply(1), None);
    }

    #[test]
    fn what_was_written_before_a_move_stands_in_for_its_why() {
        let mut notes = Notes::default();
        notes.merge(page(&[
            (0, Kind::Message, "m1", "Buy/gain: short of ", true),
            (0, Kind::Message, "m1", "draw", true),
            (0, Kind::Action, "a1", "Look up Smithy", false),
            (0, Kind::Action, "a2", "Play Treasures", false),
            (0, Kind::Game, "game/4", "Ada plays 4 Coppers", false),
            (0, Kind::Action, "a3", "Buy Smithy ($4)", false),
            (0, Kind::Game, "game/5", "Ada buys a Smithy", false),
            (0, Kind::Message, "m2", "ignored once a why is given", false),
            (0, Kind::Why, "w", "second Smithy", false),
            (0, Kind::Action, "a4", "Buy Smithy ($4)", false),
            (0, Kind::Game, "game/9", "Ada buys a Smithy", false),
        ]));
        assert_eq!(
            placed(&notes),
            [
                (0, NoteKind::Why, "Buy/gain: short of draw", 5, true),
                (0, NoteKind::Why, "second Smithy", 9, false),
            ]
        );
    }

    #[test]
    fn a_refused_move_keeps_its_plan_for_the_move_made_instead() {
        let mut notes = Notes::default();
        notes.merge(page(&[
            (0, Kind::Plan, "p", "Smithy money", false),
            (0, Kind::Why, "w1", "Gold for payload", false),
            (0, Kind::Action, "a1", "Buy Gold ($6)", false),
            (0, Kind::Action, "a2", "Buy Silver ($3)", false),
            (0, Kind::Game, "game/7", "Ada buys a Silver", false),
        ]));
        assert_eq!(
            placed(&notes),
            [(0, NoteKind::Plan, "Smithy money", 7, false)]
        );
    }

    #[test]
    fn a_note_says_the_turn_it_was_written_in_and_how_long_ago_that_is() {
        let turns = Turns::of(&[
            entry(1, "turn-start", 0, "Ada starts turn 4"),
            entry(2, "bought", 0, "Ada buys a Smithy"),
            entry(3, "turn-start", 1, "Bo starts turn 4"),
            entry(4, "discarded", 0, "Ada discards a Copper"),
            entry(5, "turn-start", 0, "Ada starts turn 5"),
        ]);
        assert_eq!(turns.name(2, 0).as_deref(), Some("turn 4"));
        assert_eq!(turns.name(4, 0).as_deref(), Some("P2's turn 4"));
        assert_eq!(turns.name(0, 0), None);
        assert_eq!((turns.since(2, 0), turns.since(2, 1)), (1, 1));
        assert_eq!((turns.since(5, 0), turns.since(4, 1)), (0, 0));
        assert_eq!(turns.rounds(), [(0.0, 4), (2.0 / 3.0, 5)]);
    }
}
