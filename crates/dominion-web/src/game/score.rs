//! Where a player's VP come from: a line per card that scores, per Landmark, State or
//! the like, and one for VP tokens. The server's own reckoning where it gives one
//! (`PlayerTable::score`); else estimated from visible game information, with any
//! remainder assigned only when there is a single possible source. The VP window of the
//! player bars and the score screen both draw it.

use super::board::{LandscapeEntry, PlayerEntry};
use crate::cards::CardDb;
use dominion_protocol::api::ScorePart;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// Copies of a card, or with no copies something that scores by itself (a Landmark).
    Card(String),
    Tokens,
    Unattributed,
}

pub const UNATTRIBUTED: &str = "Unattributed VP";
pub const ESTIMATE: &str = "Estimated from visible game information.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub source: Source,
    pub count: u32,
    pub vp: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Breakdown {
    /// Most VP first.
    pub lines: Vec<Line>,
    /// The server's reckoning, not one worked out here.
    pub exact: bool,
}

impl Breakdown {
    pub fn line(&self, source: &Source) -> Option<&Line> {
        self.lines.iter().find(|l| l.source == *source)
    }
}

/// `p`'s VP tokens.
fn tokens(p: &PlayerEntry) -> i32 {
    (p.badges.iter())
        .find(|b| b.kind == "vp")
        .and_then(|b| b.count)
        .unwrap_or(0)
}

/// Where `p`'s `total` VP come from.
pub fn breakdown(
    p: &PlayerEntry,
    total: i32,
    cards: &CardDb,
    landscapes: &[LandscapeEntry],
) -> Breakdown {
    let tokens = tokens(p);
    match &p.score {
        Some(parts) => exact(parts, tokens),
        None => estimate(p, tokens, total, cards, landscapes),
    }
}

fn exact(parts: &[ScorePart], tokens: i32) -> Breakdown {
    let mut lines: Vec<Line> = (parts.iter())
        .map(|s| Line {
            source: Source::Card(s.card.clone()),
            count: s.count,
            vp: s.vp,
        })
        .collect();
    lines.extend(token_line(tokens));
    sort(&mut lines);
    Breakdown { lines, exact: true }
}

fn token_line(tokens: i32) -> Option<Line> {
    (tokens != 0).then_some(Line {
        source: Source::Tokens,
        count: tokens.unsigned_abs(),
        vp: tokens,
    })
}

fn sort(lines: &mut [Line]) {
    lines.sort_by(|a, b| b.vp.cmp(&a.vp).then_with(|| a.source.cmp(&b.source)));
}

fn estimate(
    p: &PlayerEntry,
    tokens: i32,
    total: i32,
    cards: &CardDb,
    landscapes: &[LandscapeEntry],
) -> Breakdown {
    let mut lines = vec![];
    let mut fixed = tokens;
    let mut varying = vec![];
    let mut complete = p.owned.unknown == 0;
    for s in &p.owned.known {
        let Some(c) = cards.get(&s.card) else {
            complete = false;
            continue;
        };
        if c.vp != 0 {
            let vp = c.vp * s.count as i32;
            fixed += vp;
            lines.push(Line {
                source: Source::Card(s.card.clone()),
                count: s.count,
                vp,
            });
        } else if c.types.iter().any(|t| t == "Victory") {
            varying.push((&s.card, s.count));
        }
    }
    for l in landscapes.iter().filter(|l| {
        matches!(l.kind.as_str(), "landmark" | "ally")
            || (l.kind == "project" && p.projects.contains(&l.card))
    }) {
        match cards.get(&l.card) {
            // These landscapes score directly rather than giving VP tokens during play.
            Some(card) if card.text.starts_with("When scoring,") => varying.push((&l.card, 0)),
            Some(_) => {}
            None => complete = false,
        }
    }
    varying.extend(p.states.iter().filter_map(|state| {
        matches!(state.as_str(), "Miserable" | "Twice Miserable").then_some((state, 0))
    }));
    lines.extend(token_line(tokens));
    let rest = total - fixed;
    if let (true, [(card, count)]) = (complete, varying.as_slice()) {
        if rest != 0 || *count != 0 {
            lines.push(Line {
                source: Source::Card((*card).clone()),
                count: *count,
                vp: rest,
            });
        }
    } else if rest != 0 {
        lines.push(Line {
            source: Source::Unattributed,
            count: 0,
            vp: rest,
        });
    }
    sort(&mut lines);
    Breakdown {
        lines,
        exact: false,
    }
}

/// The sources any of `players` scores from, in the order of whoever scores most from
/// each: the rows of the players compared.
pub fn sources(players: &[Breakdown]) -> Vec<Source> {
    let mut all: Vec<(i32, Source)> = vec![];
    for line in players.iter().flat_map(|b| &b.lines) {
        match all.iter_mut().find(|(_, s)| *s == line.source) {
            Some((most, _)) => *most = (*most).max(line.vp),
            None => all.push((line.vp, line.source.clone())),
        }
    }
    all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    all.into_iter().map(|(_, s)| s).collect()
}
