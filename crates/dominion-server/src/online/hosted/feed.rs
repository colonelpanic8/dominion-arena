//! What one connection to an account's `events` is sent of its game's log: after the
//! whole log once, only where each change leaves it different.

use dominion_protocol::LogEntry;
use dominion_protocol::api::{LogTail, OnlineObservation};

/// The game as the connection's last change gave it.
#[derive(Default)]
pub(super) struct Sent(Option<Game>);

struct Game {
    id: Option<String>,
    undos: u64,
    version: u64,
    log: Vec<LogEntry>,
}

impl Sent {
    /// Leaves `change` only the part of the log that the change before it didn't give,
    /// where it goes on from that one's game.
    pub fn cut(&mut self, change: &mut OnlineObservation) {
        let Some(sv) = &mut change.game else {
            self.0 = None;
            return;
        };
        let log = std::mem::take(&mut sv.view.since_last_decision);
        match &self.0 {
            Some(sent)
                if sent.id == sv.view.game.id
                    && sent.undos == sv.undos
                    && sent.version <= sv.version =>
            {
                let (tail, entries) = LogTail::cut(&sent.log, sent.version, &log);
                sv.view.since_last_decision = entries;
                change.log_tail = Some(tail);
            }
            _ => sv.view.since_last_decision.clone_from(&log),
        }
        self.0 = Some(Game {
            id: sv.view.game.id.clone(),
            undos: sv.undos,
            version: sv.version,
            log,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dominion_agent::Table;
    use dominion_engine::{GameConfig, PlayerId};
    use dominion_protocol::api::SeatView;

    fn change(game: &str, undos: u64, version: u64, log: &[(usize, &str)]) -> OnlineObservation {
        let table = Table::new(game, GameConfig::new(2, vec![], 7), vec![]).unwrap();
        let mut view = table.view(PlayerId(0));
        view.since_last_decision = (log.iter())
            .map(|&(seq, text)| LogEntry {
                seq,
                kind: "event".into(),
                player: None,
                card: None,
                text: text.into(),
            })
            .collect();
        OnlineObservation {
            game: Some(SeatView {
                view,
                version,
                deciding: None,
                table: Default::default(),
                undos,
                can_undo: false,
                undo: Default::default(),
                meta: Default::default(),
                replay: None,
            }),
            ..Default::default()
        }
    }

    /// A client of the feed: the log it holds after each change.
    fn held(held: &mut Vec<LogEntry>, change: &OnlineObservation) -> Vec<String> {
        let entries = change
            .game
            .as_ref()
            .unwrap()
            .view
            .since_last_decision
            .clone();
        match change.log_tail {
            Some(tail) => tail.join(held, entries),
            None => *held = entries,
        }
        held.iter().map(|e| e.text.clone()).collect()
    }

    #[test]
    fn each_change_gives_the_log_only_where_it_differs_from_the_one_before() {
        // (the game, its snapshots counted, its version, its log, entries the change gives)
        type Step = (
            &'static str,
            u64,
            u64,
            &'static [(usize, &'static str)],
            usize,
        );
        let steps: [Step; 9] = [
            ("1", 0, 1, &[(0, "a"), (1, "b")], 2),
            ("1", 0, 2, &[(0, "a"), (1, "b"), (2, "c")], 1),
            // Nothing new in the log.
            ("1", 0, 3, &[(0, "a"), (1, "b"), (2, "c")], 0),
            // dominion.games rewrote its last two lines as one.
            ("1", 0, 4, &[(0, "a"), (1, "b and c")], 1),
            // An entry the server couldn't read is left out.
            ("1", 0, 5, &[(0, "a"), (1, "b and c"), (3, "e")], 1),
            ("1", 0, 6, &[(0, "a")], 0),
            // Another snapshot, another game, counters that went back: the whole log.
            ("1", 1, 7, &[(0, "a"), (1, "f")], 2),
            ("2", 1, 8, &[(0, "a"), (1, "f")], 2),
            ("2", 1, 1, &[(0, "a"), (1, "f")], 2),
        ];
        let (mut sent, mut log, mut before) = (Sent::default(), vec![], None);
        for (game, undos, version, entries, given) in steps {
            let mut change = change(game, undos, version, entries);
            sent.cut(&mut change);
            let sv = change.game.as_ref().unwrap();
            assert_eq!(
                sv.view.since_last_decision.len(),
                given,
                "version {version}"
            );
            let whole = [1, 7, 8].contains(&version) || (game, version) == ("2", 1);
            assert_eq!(change.log_tail.is_none(), whole, "version {version}");
            assert_eq!(change.log_tail.map(|t| t.since), before.filter(|_| !whole));
            let texts: Vec<&str> = entries.iter().map(|e| e.1).collect();
            assert_eq!(held(&mut log, &change), texts, "version {version}");
            before = Some(version);
        }
        // Without a game nothing is held to go on from.
        sent.cut(&mut OnlineObservation::default());
        let mut again = change("2", 1, 2, &[(0, "a")]);
        sent.cut(&mut again);
        assert_eq!(again.log_tail, None);
    }
}
