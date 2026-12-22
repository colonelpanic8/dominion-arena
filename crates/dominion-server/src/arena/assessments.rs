//! How the models in running games judge their own games, read on from their transcripts
//! for the lobby's Tables.

use super::{Arena, Result, lock};
use dominion_protocol::lobby::official_game_id;
use dominion_protocol::transcript::{
    Assessment, Assessments, SeatAssessments, TranscriptEntry, TranscriptKind,
};
use dominion_protocol::view::turn_started;
use std::collections::{BTreeMap, HashMap};

/// A game's assessments, as far as its transcript has been read.
#[derive(Default)]
pub(super) struct Reader {
    next: u64,
    seats: BTreeMap<u8, Seat>,
}

#[derive(Default)]
struct Seat {
    /// The last turn its transcript has seen start.
    turn: u32,
    said: SeatAssessments,
    /// Its last note was a standing: a read that follows belongs to it.
    judging: bool,
}

impl Reader {
    fn read(&mut self, entry: &TranscriptEntry) {
        let a = &entry.activity;
        let seat = self.seats.entry(entry.seat).or_default();
        match a.kind {
            TranscriptKind::Game => {
                if let Some(turn) = turn_started(&a.text) {
                    seat.turn = turn;
                }
            }
            TranscriptKind::Standing => {
                // Later ones too: the game was taken back to before them.
                seat.said.history.retain(|h| h.turn < seat.turn);
                seat.said.history.push(Assessment {
                    turn: seat.turn,
                    standing: a.text.trim().to_string(),
                });
                seat.said.read.clear();
                seat.judging = true;
            }
            TranscriptKind::Read if seat.judging => {
                if !a.append {
                    seat.said.read.clear();
                }
                seat.said.read.push_str(&a.text);
            }
            TranscriptKind::Action => seat.judging = false,
            _ => {}
        }
    }

    fn said(&self) -> Vec<SeatAssessments> {
        (self.seats.iter())
            .filter(|(_, s)| !s.said.history.is_empty())
            .map(|(&seat, s)| SeatAssessments {
                seat,
                ..s.said.clone()
            })
            .collect()
    }
}

impl Arena {
    /// How the models judge their games, in every running game whose transcript anyone
    /// may read. Games whose models have said nothing are left out.
    pub fn assessments(&self) -> Result<Assessments> {
        let mut games = self.hub.running_watchable();
        games.extend(
            (lock(&self.state).official.values())
                .filter_map(|o| o.info.game.as_ref())
                .filter(|g| g.running)
                .map(|g| official_game_id(&g.id)),
        );
        let mut readers = lock(&self.assessments);
        let mut read: HashMap<String, Reader> = HashMap::new();
        for game in games {
            let mut reader = readers.remove(&game).unwrap_or_default();
            loop {
                let page = self.db.transcript(&game, reader.next, true)?;
                page.entries.iter().for_each(|e| reader.read(e));
                reader.next = page.next;
                if !page.more {
                    break;
                }
            }
            read.insert(game, reader);
        }
        *readers = read;
        Ok((readers.iter())
            .map(|(game, reader)| (game.clone(), reader.said()))
            .filter(|(_, seats)| !seats.is_empty())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dominion_protocol::transcript::TranscriptInput;

    #[test]
    fn assessments_take_their_turn_from_the_log_and_the_last_of_a_turn_stands() {
        let mut reader = Reader::default();
        let mut say = |lines: &[(TranscriptKind, &str)]| {
            for (kind, text) in lines {
                reader.read(&TranscriptEntry {
                    sequence: 0,
                    seat: 1,
                    agent: "Astra".into(),
                    activity: TranscriptInput {
                        attempt: "a".into(),
                        offset: 0,
                        time: 0,
                        kind: *kind,
                        block: String::new(),
                        append: false,
                        text: text.to_string(),
                        evaluation: None,
                        usage: Default::default(),
                        batch: None,
                    },
                });
            }
            let said = reader.said();
            let Some(said) = said.first() else {
                return (vec![], String::new());
            };
            let history = (said.history.iter())
                .map(|h| format!("{} {}", h.turn, h.standing))
                .collect();
            (history, said.read.clone())
        };
        use TranscriptKind::{Action, Game, Read, Standing};
        assert_eq!(
            say(&[(Game, "Rival starts turn 1"), (Read, "No standing.")]),
            (vec![], String::new())
        );
        let (history, read) = say(&[
            (Game, "Astra starts turn 3"),
            (Standing, "even"),
            (Read, "Refused."),
            (Action, "Buy Gold"),
            (Standing, "behind"),
            (Read, "Too much junk."),
            (Action, "Buy Silver"),
            (Read, "A read alone."),
            (Game, "Rival starts turn 4"),
            (Game, "Astra starts turn 4."),
            (Standing, "ahead"),
        ]);
        assert_eq!(history, ["3 behind", "4 ahead"]);
        assert_eq!(read, "", "the last standing came without one");
        // An undo back into turn 3.
        let (history, read) = say(&[
            (Game, "Astra starts turn 3"),
            (Standing, "even"),
            (Read, "Again."),
        ]);
        assert_eq!(history, ["3 even"]);
        assert_eq!(read, "Again.");
    }
}
