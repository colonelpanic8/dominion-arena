//! Where a player's VP come from: a line per card that scores, per Landmark, State or
//! the like, and one for VP tokens. The server's own reckoning where it gives one
//! (`PlayerTable::score`); else worked out from the cards known to be owned, with what
//! that leaves unexplained put on the cards whose worth varies. The VP window of the
//! player bars and the score screen both draw it.

use super::board::{PlayerEntry, Stack};
use crate::cards::CardDb;
use dominion_protocol::api::ScorePart;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// Copies of a card, or with no copies something that scores by itself (a Landmark).
    Card(String),
    Tokens,
    /// VP the cards known to be owned don't explain.
    Other,
}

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
pub fn breakdown(p: &PlayerEntry, total: i32, cards: &CardDb) -> Breakdown {
    let tokens = tokens(p);
    match &p.score {
        Some(parts) => exact(parts, tokens),
        None => estimate(&p.owned.known, tokens, total, cards),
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

/// The cards worth a fixed amount, VP tokens, and the rest of `total` put on the one
/// card whose worth varies, or left as a line of its own.
pub fn estimate(owned: &[Stack], tokens: i32, total: i32, cards: &CardDb) -> Breakdown {
    let mut lines = vec![];
    let mut fixed = 0;
    let mut varying: Vec<&Stack> = vec![];
    for s in owned {
        let Some(c) = cards.get(&s.card) else {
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
            varying.push(s);
        }
    }
    fixed += tokens;
    lines.extend(token_line(tokens));
    let rest = total - fixed;
    let line = |s: &Stack, vp| Line {
        source: Source::Card(s.card.clone()),
        count: s.count,
        vp,
    };
    match varying.as_slice() {
        [one] => lines.push(line(one, rest)),
        _ => {
            lines.extend(varying.into_iter().map(|s| line(s, 0)));
            if rest != 0 {
                lines.push(Line {
                    source: Source::Other,
                    count: 0,
                    vp: rest,
                });
            }
        }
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
