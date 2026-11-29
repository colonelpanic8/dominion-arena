//! What the agents said of their moves, their plans and how their games stood, placed in
//! the game: each note at the first log line the move it came with made. Worked out
//! from the agents' transcripts (`Notes`, pure), read for a game as its notes page and
//! followed (`use_notes`).

use crate::api;
use dioxus::prelude::*;
use dominion_protocol::LogEntry;
use dominion_protocol::transcript::{TranscriptEntry, TranscriptKind as Kind, TranscriptPage};
use futures_util::StreamExt;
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
            NoteKind::Read => "Read",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    FarBehind,
    Behind,
    Even,
    Ahead,
    FarAhead,
    Unclear,
}

impl Standing {
    fn parse(word: &str) -> Option<Standing> {
        Some(match word.trim() {
            "far behind" => Standing::FarBehind,
            "behind" => Standing::Behind,
            "even" => Standing::Even,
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
            Standing::Even => "even",
            Standing::Ahead => "ahead",
            Standing::FarAhead => "far ahead",
            Standing::Unclear => "unclear",
        }
    }

    /// Its CSS class: `standing-far-behind`.
    pub fn class(self) -> String {
        format!("standing-{}", self.word().replace(' ', "-"))
    }

    /// How far ahead, from -2 to 2. An unclear game is nowhere on that line.
    pub fn level(self) -> Option<i8> {
        Some(match self {
            Standing::FarBehind => -2,
            Standing::Behind => -1,
            Standing::Even => 0,
            Standing::Ahead => 1,
            Standing::FarAhead => 2,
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
}

impl Said {
    fn is_empty(&self) -> bool {
        *self == Said::default()
    }
}

/// One seat's transcript, as far as it has been read.
#[derive(Clone, Debug, Default)]
struct Seat {
    /// What the model has written since its last move, by block.
    messages: Vec<(String, String)>,
    /// The notes of the move being made.
    saying: Said,
    /// The last move's, waiting for a log line.
    moved: Option<Said>,
}

#[derive(Clone, Debug, Default)]
pub struct Notes {
    pub notes: Vec<Note>,
    pub next: u64,
    seats: BTreeMap<u8, Seat>,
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

impl Notes {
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
                let passing = a.text.starts_with("Look up ")
                    || (a.text == "Play Treasures" && seat.saying.is_empty());
                if passing {
                    return;
                }
                let mut said = std::mem::take(&mut seat.saying);
                let written: Vec<&str> = (seat.messages.iter())
                    .map(|(_, text)| text.trim())
                    .filter(|text| !text.is_empty())
                    .collect();
                if said.why.is_none() && !written.is_empty() {
                    said.prose = Some(shortened(&written.join("\n\n")));
                }
                seat.messages.clear();
                // A move refused made no log line: what it said of the plan and the
                // position stands, unless the move made instead says it again.
                if let Some(refused) = seat.moved.take() {
                    said.plan = said.plan.or(refused.plan);
                    said.read = said.read.or(refused.read);
                    said.standing = said.standing.or(refused.standing);
                }
                seat.moved = Some(said);
            }
            Kind::Game => {
                let seq = a.block.strip_prefix("game/").and_then(|s| s.parse().ok());
                let (Some(seq), Some(said)) = (seq, seat.moved.take()) else {
                    return;
                };
                let mut note = |kind, text: String, standing, prose| {
                    self.notes.push(Note {
                        seat: at,
                        agent: agent.clone(),
                        kind,
                        text,
                        standing,
                        seq,
                        prose,
                    });
                };
                if let Some(plan) = said.plan {
                    note(NoteKind::Plan, plan, None, false);
                }
                if said.read.is_some() || said.standing.is_some() {
                    let text = said.read.unwrap_or_default();
                    note(NoteKind::Read, text, said.standing, false);
                }
                match (said.why, said.prose) {
                    (Some(why), _) => note(NoteKind::Why, why, None, false),
                    (None, Some(prose)) => note(NoteKind::Why, prose, None, true),
                    (None, None) => {}
                }
            }
            _ => {}
        }
    }

    /// The seats with notes, each with its agent's name.
    pub fn agents(&self) -> BTreeMap<u8, String> {
        (self.notes.iter())
            .map(|n| (n.seat, n.agent.clone()))
            .collect()
    }

    /// A seat's notes of one kind, oldest first.
    pub fn of(&self, seat: u8, kind: NoteKind) -> impl DoubleEndedIterator<Item = &Note> {
        (self.notes.iter()).filter(move |n| n.seat == seat && n.kind == kind)
    }

    /// Each seat's judgements of its game as a line: where its reads fall across the
    /// game (0 at the first read anyone gave, 1 at the last) and how far ahead it
    /// judged itself (`Standing::level`). Unclear reads are no point of it.
    pub fn standings(&self) -> Vec<(u8, Vec<(f64, i8)>)> {
        let points = |seat| {
            (self.of(seat, NoteKind::Read))
                .filter_map(|n| Some((n.seq, n.standing?.level()?)))
                .collect::<Vec<_>>()
        };
        let lines: Vec<(u8, Vec<(usize, i8)>)> = (self.agents().into_keys())
            .map(|seat| (seat, points(seat)))
            .filter(|(_, points)| !points.is_empty())
            .collect();
        let seqs = || lines.iter().flat_map(|(_, points)| points).map(|p| p.0);
        let (first, last) = (seqs().min().unwrap_or(0), seqs().max().unwrap_or(0));
        let across = |seq: usize| match last - first {
            0 => 0.5,
            span => (seq - first) as f64 / span as f64,
        };
        (lines.iter())
            .map(|(seat, points)| {
                let points = points.iter().map(|&(seq, level)| (across(seq), level));
                (*seat, points.collect())
            })
            .collect()
    }

    /// The notes placed at log entries `from..until`.
    pub fn within(&self, from: usize, until: usize) -> Vec<Note> {
        (self.notes.iter())
            .filter(|n| (from..until).contains(&n.seq))
            .cloned()
            .collect()
    }
}

/// The turn a log entry was made in, as "turn 5" or, in another player's, "P2's turn 5".
pub fn turn_of(log: &[LogEntry], seq: usize, seat: u8) -> Option<String> {
    let start = (log.iter().rev()).find(|e| e.seq <= seq && e.kind == "turn-start")?;
    let number = (start.text.rsplit(' ').next())
        .and_then(|n| n.trim_end_matches('.').parse::<u32>().ok())?;
    Some(match start.player {
        Some(p) if p != seat => format!("P{}'s turn {number}", p + 1),
        _ => format!("turn {number}"),
    })
}

/// A game's notes, read and then followed while `game` names its transcript. A game
/// without one, or one the viewer may not read, has none.
pub fn use_notes(game: Memo<Option<String>>) -> Signal<Notes> {
    let mut notes = use_signal(Notes::default);
    let mut loaded = use_signal(|| None::<String>);
    let account = crate::account::use_account();
    use_resource(move || {
        let _ = account.name();
        let game = game();
        async move {
            if loaded.peek().as_ref() != game.as_ref() {
                notes.set(Notes::default());
                loaded.set(game.clone());
            }
            let Some(game) = game else { return };
            let token = crate::session::seats(&game)
                .first()
                .map(|s| s.token.clone());
            let refresh = |game: String, token: Option<String>| async move {
                loop {
                    let after = notes.peek().next;
                    let page = api::transcript_notes(&game, token.as_deref(), after).await?;
                    let more = page.more;
                    if !page.entries.is_empty() || page.next > after {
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
    fn standings_are_lines_across_the_game_without_the_unclear_reads() {
        let mut notes = Notes::default();
        notes.merge(page(&[
            (0, Kind::Standing, "s1", "behind", false),
            (0, Kind::Action, "a1", "Buy Silver ($3)", false),
            (0, Kind::Game, "game/10", "Ada buys a Silver", false),
            (1, Kind::Standing, "s2", "unclear", false),
            (1, Kind::Action, "a2", "Buy Silver ($3)", false),
            (1, Kind::Game, "game/20", "Bo buys a Silver", false),
            (0, Kind::Standing, "s3", "far ahead", false),
            (0, Kind::Action, "a3", "Buy Gold ($6)", false),
            (0, Kind::Game, "game/30", "Ada buys a Gold", false),
            (1, Kind::Standing, "s4", "even", false),
            (1, Kind::Action, "a4", "Buy Gold ($6)", false),
            (1, Kind::Game, "game/50", "Bo buys a Gold", false),
        ]));
        assert_eq!(
            notes.standings(),
            [(0, vec![(0.0, -1), (0.5, 2)]), (1, vec![(1.0, 0)])]
        );
        assert!(Notes::default().standings().is_empty());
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
    fn a_note_says_the_turn_it_was_written_in() {
        let entry = |seq, kind: &str, player, text: &str| LogEntry {
            seq,
            kind: kind.into(),
            player: Some(player),
            card: None,
            text: text.into(),
        };
        let log = [
            entry(1, "turn-start", 0, "Ada starts turn 4"),
            entry(2, "bought", 0, "Ada buys a Smithy"),
            entry(3, "turn-start", 1, "Bo starts turn 4"),
            entry(4, "discarded", 0, "Ada discards a Copper"),
        ];
        assert_eq!(turn_of(&log, 2, 0).as_deref(), Some("turn 4"));
        assert_eq!(turn_of(&log, 4, 0).as_deref(), Some("P2's turn 4"));
        assert_eq!(turn_of(&log, 0, 0), None);
    }
}
