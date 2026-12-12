//! A seat's log by turn: each turn summed up as what each player played, bought,
//! gained, trashed, ... in it, by card with counts.

use crate::{AgentView, LogEntry};
use serde::Serialize;

/// A turn's run of log entries: from its start up to the next turn's.
#[derive(Clone, Copy, Debug)]
pub struct TurnSpan<'a> {
    pub player: u8,
    /// The player's own turn count, extra turns included.
    pub number: u32,
    pub entries: &'a [LogEntry],
}

impl<'a> TurnSpan<'a> {
    /// The same turn, keeping only its entries `keep` accepts (a contiguous range).
    pub fn within(self, keep: impl Fn(&LogEntry) -> bool) -> Option<TurnSpan<'a>> {
        let start = self.entries.iter().position(&keep)?;
        let len = self.entries[start..]
            .iter()
            .position(|e| !keep(e))
            .unwrap_or(self.entries.len() - start);
        Some(TurnSpan {
            entries: &self.entries[start..start + len],
            ..self
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSummary {
    pub player: u8,
    pub turn: u32,
    pub first_seq: usize,
    pub last_seq: usize,
    pub summary: String,
}

/// Splits a log, oldest first, at each turn start. Entries before the first turn are
/// left out.
pub fn split(log: &[LogEntry]) -> Vec<TurnSpan<'_>> {
    let starts: Vec<usize> = (0..log.len())
        .filter(|&i| log[i].kind == "turn-start")
        .collect();
    starts
        .iter()
        .enumerate()
        .filter_map(|(k, &i)| {
            let start = &log[i];
            Some(TurnSpan {
                player: start.player?,
                number: start.turn_number()?,
                entries: &log[i..starts.get(k + 1).copied().unwrap_or(log.len())],
            })
        })
        .collect()
}

/// Players' names by seat.
pub fn names(view: &AgentView) -> Vec<String> {
    let mut players: Vec<_> = view.you.iter().chain(&view.opponents).collect();
    players.sort_by_key(|p| p.index);
    players.into_iter().map(|p| p.name.clone()).collect()
}

const VERBS: &[(&str, &str)] = &[
    // Engine log kinds.
    ("played", "played"),
    ("used-way", "used"),
    ("bought", "bought"),
    ("bought-landscape", "bought"),
    ("gained", "gained"),
    ("exchanged", "exchanged"),
    ("trashed", "trashed"),
    ("discarded", "discarded"),
    ("top-decked", "put onto their deck"),
    ("set-aside", "set aside"),
    ("revealed", "revealed"),
    ("received", "received"),
    ("returned", "returned"),
    ("called", "called"),
    ("unaffected", "was unaffected thanks to"),
    // dominion.games (official-*) log kinds.
    ("official-play", "played"),
    ("official-play-again", "played"),
    ("official-play-third", "played"),
    ("official-play-with", "played"),
    ("official-play-again-with", "played"),
    ("official-play-third-with", "played"),
    ("official-play-treasures-for", "played"),
    ("official-play-treasures-again-for", "played"),
    ("official-play-treasures-third-for", "played"),
    ("official-play-using-way", "played"),
    ("official-play-nullified", "played"),
    ("official-play-enlightened", "played"),
    ("official-uses-way", "used"),
    ("official-buy", "bought"),
    ("official-buy-and-gain", "bought"),
    ("official-gain", "gained"),
    ("official-gain-with", "gained"),
    ("official-gain-on-drawpile", "gained"),
    ("official-gain-from-trash", "gained"),
    ("official-gain-to-hand", "gained"),
    ("official-gain-setting-aside", "gained"),
    ("official-gain-another-experiment", "gained"),
    ("official-trash", "trashed"),
    ("official-trash-with", "trashed"),
    ("official-discard", "discarded"),
    ("official-discard-with", "discarded"),
    ("official-discard-revealed", "discarded"),
    ("official-discard-from-exile", "discarded"),
    ("official-discard-receivable", "discarded"),
    ("official-topdeck", "put onto their deck"),
    ("official-topdeck-with", "put onto their deck"),
    ("official-back-on-deck", "put onto their deck"),
    ("official-set-aside", "set aside"),
    ("official-set-aside-with", "set aside"),
    ("official-reveal", "revealed"),
    ("official-reveal-searching", "revealed"),
    ("official-reveal-finding", "revealed"),
    ("official-reveal-searching-and-finding", "revealed"),
    ("official-reveal-hand", "revealed"),
    ("official-reveal-discard", "revealed"),
    ("official-receives", "received"),
    ("official-exchange-receive", "received"),
    ("official-take", "received"),
    ("official-return", "returned"),
    ("official-return-to", "returned"),
    ("official-exchange-return", "returned"),
    ("official-call", "called"),
    ("official-blocks-with", "was unaffected thanks to"),
    ("official-reacts-with", "reacted with"),
    ("official-reacts-playing", "reacted with"),
    ("official-exile", "exiled"),
];

/// Entries whose text is kept as it is: tokens and counters.
const NOTED: &[&str] = &[
    // Engine log kinds.
    "counter",
    "token-moved",
    "marker",
    "card-counter",
    // dominion.games VP notes.
    "official-player-gets-vp",
    "official-player-gets-vp-from",
    "official-take-vp-from",
    "official-adds-vp-to",
    "official-move-vp-from-to",
    // dominion.games Debt notes.
    "official-takes-debt",
    "official-repays-debt",
    "official-repays-some-debt",
    "official-tax-add-debt",
    "official-tax-take-debt",
    // dominion.games Coffers notes.
    "official-gets-coffer",
    "official-gets-coffers",
    "official-gets-coffer-from",
    "official-gets-coffers-from",
    "official-uses-coffer",
    "official-uses-coffers",
    "official-coffers-from-patron",
    // dominion.games Villagers notes.
    "official-gets-villager",
    "official-gets-villagers",
    "official-gets-villager-from",
    "official-gets-villagers-from",
    "official-uses-villager",
    "official-uses-villagers",
    // dominion.games Favors notes.
    "official-gets-favor",
    "official-gets-favors",
    "official-gets-favor-from",
    "official-gets-favors-from",
    "official-spends-favor",
    "official-spends-favors",
    "official-player-adds-favor-token-to",
    // dominion.games token notes.
    "official-player-moves-token-to",
    "official-player-flips-token-down",
    "official-player-flips-token-up",
    "official-returns-token",
    "official-returns-minus-coin-token",
    "official-garrison-adds-token",
];

fn is_gain_kind(kind: &str) -> bool {
    matches!(
        kind,
        "gained"
            | "official-gain"
            | "official-gain-with"
            | "official-gain-on-drawpile"
            | "official-gain-from-trash"
            | "official-gain-to-hand"
            | "official-gain-setting-aside"
    )
}

fn normalize_card(name: &str) -> String {
    let name = name
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim();
    if name.eq_ignore_ascii_case("card") || name.eq_ignore_ascii_case("cards") {
        "a card".into()
    } else {
        name.to_string()
    }
}

fn strip_trailing_note(s: &str) -> &str {
    let mut s = s.trim().trim_end_matches('.');
    while s.ends_with(')') {
        let Some((head, _)) = s.rsplit_once(" (") else {
            break;
        };
        s = head.trim_end().trim_end_matches('.');
    }
    s.trim()
}

fn after_verb<'a>(text: &'a str, player_name: Option<&str>, verb: &str) -> Option<&'a str> {
    if let Some(name) = player_name
        && let Some(rest) = text.strip_prefix(name).and_then(|s| s.strip_prefix(' '))
    {
        return rest.strip_prefix(verb);
    }
    let needle = format!(" {verb}");
    let at = text.find(&needle)?;
    Some(&text[at + needle.len()..])
}

fn parse_card_list(s: &str) -> Vec<(String, u32)> {
    let mut out = Vec::new();
    for raw in s.split(',') {
        let part = raw.trim().trim_end_matches('.');
        if part.is_empty() {
            continue;
        }
        let digits = part.bytes().take_while(u8::is_ascii_digit).count();
        let (name, count) = if digits > 0
            && let Some(rest) = part[digits..].strip_prefix(' ')
            && let Ok(n) = part[..digits].parse::<u32>()
        {
            if n == 0 {
                continue;
            }
            (rest, n)
        } else {
            (part, 1)
        };
        let card = normalize_card(name);
        if card.is_empty() || card.eq_ignore_ascii_case("nothing") {
            continue;
        }
        out.push((card, count));
    }
    out
}

fn parse_official_cards(
    kind: &str,
    text: &str,
    player_name: Option<&str>,
) -> Option<Vec<(String, u32)>> {
    if kind == "official-gain-another-experiment" {
        return Some(vec![("Experiment".into(), 1)]);
    }
    let cards_slice = match kind {
        "official-play"
        | "official-play-with"
        | "official-play-treasures-for"
        | "official-play-nullified" => {
            strip_trailing_note(after_verb(text, player_name, "plays ")?)
        }
        "official-play-again"
        | "official-play-again-with"
        | "official-play-treasures-again-for" => {
            let s = strip_trailing_note(after_verb(text, player_name, "plays ")?);
            s.strip_suffix(" again").unwrap_or(s)
        }
        "official-play-third"
        | "official-play-third-with"
        | "official-play-treasures-third-for" => {
            let s = strip_trailing_note(after_verb(text, player_name, "plays ")?);
            s.strip_suffix(" a third time").unwrap_or(s)
        }
        "official-play-enlightened" => {
            let s = strip_trailing_note(after_verb(text, player_name, "plays ")?);
            s.strip_suffix(" for +1 Card +1 Action").unwrap_or(s)
        }
        "official-play-using-way" => {
            let s = strip_trailing_note(after_verb(text, player_name, "plays ")?);
            s.split_once(" using ")?.0
        }
        "official-uses-way" => strip_trailing_note(after_verb(text, player_name, "uses ")?),
        "official-buy" => strip_trailing_note(after_verb(text, player_name, "buys ")?),
        "official-buy-and-gain" => {
            strip_trailing_note(after_verb(text, player_name, "buys and gains ")?)
        }
        "official-gain" | "official-gain-with" => {
            strip_trailing_note(after_verb(text, player_name, "gains ")?)
        }
        "official-gain-on-drawpile" => {
            let s = strip_trailing_note(after_verb(text, player_name, "gains ")?);
            s.strip_suffix(" onto their drawpile")?
        }
        "official-gain-from-trash" => {
            let s = strip_trailing_note(after_verb(text, player_name, "gains ")?);
            s.strip_suffix(" from trash")?
        }
        "official-gain-to-hand" => {
            let s = strip_trailing_note(after_verb(text, player_name, "gains ")?);
            s.strip_suffix(" to their hand")?
        }
        "official-gain-setting-aside" => {
            let s = strip_trailing_note(after_verb(text, player_name, "gains ")?);
            s.strip_suffix(" setting it aside")?
        }
        "official-trash" | "official-trash-with" => {
            strip_trailing_note(after_verb(text, player_name, "trashes ")?)
        }
        "official-discard" | "official-discard-with" | "official-discard-receivable" => {
            strip_trailing_note(after_verb(text, player_name, "discards ")?)
        }
        "official-discard-revealed" => {
            strip_trailing_note(after_verb(text, player_name, "discards and reveals ")?)
        }
        "official-discard-from-exile" => {
            let s = strip_trailing_note(after_verb(text, player_name, "discards ")?);
            s.strip_suffix(" from Exile")?
        }
        "official-topdeck" => strip_trailing_note(after_verb(text, player_name, "topdecks ")?),
        "official-topdeck-with" => {
            let s = strip_trailing_note(after_verb(text, player_name, "topdecks ")?);
            s.split_once(" with ")?.0
        }
        "official-back-on-deck" => {
            let s = strip_trailing_note(after_verb(text, player_name, "puts ")?);
            s.strip_suffix(" back onto their deck")?
        }
        "official-set-aside" => {
            let s = strip_trailing_note(after_verb(text, player_name, "sets ")?);
            s.strip_suffix(" aside")?
        }
        "official-set-aside-with" => {
            let s = strip_trailing_note(after_verb(text, player_name, "sets ")?);
            s.split_once(" aside with ")
                .map(|(head, _)| head)
                .or_else(|| s.strip_suffix(" aside"))?
        }
        "official-reveal" | "official-reveal-searching" | "official-reveal-finding" => {
            strip_trailing_note(after_verb(text, player_name, "reveals ")?)
        }
        "official-reveal-searching-and-finding" => {
            let s = strip_trailing_note(after_verb(text, player_name, "reveals ")?);
            let (first, found) = s.split_once(" and finally ")?;
            let mut out = parse_card_list(first);
            out.extend(parse_card_list(found));
            return Some(out);
        }
        "official-reveal-hand" => {
            strip_trailing_note(after_verb(text, player_name, "reveals their hand: ")?)
        }
        "official-reveal-discard" => {
            strip_trailing_note(after_verb(text, player_name, "reveals their discard: ")?)
        }
        "official-receives" | "official-exchange-receive" => {
            strip_trailing_note(after_verb(text, player_name, "receives ")?)
        }
        "official-take" => strip_trailing_note(after_verb(text, player_name, "takes ")?),
        "official-return" | "official-exchange-return" => {
            strip_trailing_note(after_verb(text, player_name, "returns ")?)
        }
        "official-return-to" => {
            let s = strip_trailing_note(after_verb(text, player_name, "returns ")?);
            s.split_once(" to ")?.0
        }
        "official-call" => strip_trailing_note(after_verb(text, player_name, "calls ")?),
        "official-blocks-with" => {
            strip_trailing_note(after_verb(text, player_name, "blocks with ")?)
        }
        "official-reacts-with" => {
            strip_trailing_note(after_verb(text, player_name, "reacts with ")?)
        }
        "official-reacts-playing" => {
            let s = strip_trailing_note(after_verb(text, player_name, "reacts with ")?);
            s.strip_suffix(", playing it").unwrap_or(s)
        }
        "official-exile" => strip_trailing_note(after_verb(text, player_name, "exiles ")?),
        _ => return None,
    };
    Some(parse_card_list(cards_slice))
}

fn parse_official_way(text: &str, player_name: Option<&str>) -> Option<Vec<(String, u32)>> {
    let s = strip_trailing_note(after_verb(text, player_name, "plays ")?);
    let (_, way) = s.split_once(" using ")?;
    let cards = parse_card_list(way);
    (!cards.is_empty()).then_some(cards)
}

/// Cards (with counts) extracted from a log entry.
///
/// For `official-*` entries, parses multi-card / multi-copy lists from `text` (since
/// `dominion-online` leaves `card` empty whenever there are multiple cards or copies),
/// falling back to `card` when `text` does not match an official template.
pub fn entry_cards(
    kind: &str,
    card: Option<&str>,
    text: &str,
    player_name: Option<&str>,
) -> Vec<(String, u32)> {
    if kind.starts_with("official-")
        && let Some(parsed) = parse_official_cards(kind, text, player_name)
    {
        return parsed;
    }
    card.map(|c| vec![(normalize_card(c), 1)])
        .unwrap_or_default()
}

#[derive(Default)]
struct Doings {
    player: u8,
    verbs: Vec<(&'static str, Vec<(String, u32)>)>,
    notes: Vec<String>,
}

impl Doings {
    fn add_many(&mut self, verb: &'static str, card: String, count: u32) {
        if count == 0 {
            return;
        }
        let at = match self.verbs.iter().position(|(v, _)| *v == verb) {
            Some(at) => at,
            None => {
                self.verbs.push((verb, vec![]));
                self.verbs.len() - 1
            }
        };
        let cards = &mut self.verbs[at].1;
        match cards.iter_mut().find(|(c, _)| *c == card) {
            Some((_, n)) => *n += count,
            None => cards.push((card, count)),
        }
    }

    fn text(&self) -> String {
        let mut parts: Vec<String> = self
            .verbs
            .iter()
            .map(|(verb, cards)| {
                let cards: Vec<String> = cards
                    .iter()
                    .map(|(c, n)| match n {
                        1 => c.clone(),
                        n => format!("{c} x{n}"),
                    })
                    .collect();
                format!("{verb} {}", cards.join(", "))
            })
            .collect();
        parts.extend(self.notes.iter().cloned());
        parts.join("; ")
    }
}

/// One line for a turn: the turn's player first, then anyone else something happened to.
/// A turn `ongoing` says so.
pub fn summarize(span: TurnSpan<'_>, names: &[String], ongoing: bool) -> TurnSummary {
    let name = |p: u8| {
        names
            .get(p as usize)
            .cloned()
            .unwrap_or_else(|| format!("P{}", p + 1))
    };
    let mut doings = vec![Doings {
        player: span.player,
        ..Doings::default()
    }];
    // A bought card's gain says nothing more.
    let mut bought: Vec<(u8, String)> = vec![];
    for e in span.entries {
        let Some(p) = e.player else { continue };
        let player_name = names.get(p as usize).map(String::as_str);
        let verb = VERBS.iter().find(|(k, _)| *k == e.kind).map(|(_, v)| *v);
        let noted = NOTED.contains(&e.kind.as_str());
        if verb.is_none() && !noted {
            continue;
        }
        let mut cards = if verb.is_some() {
            if e.kind.starts_with("official-") {
                match parse_official_cards(&e.kind, &e.text, player_name) {
                    Some(parsed) => parsed,
                    None => vec![(
                        e.card
                            .as_deref()
                            .map(normalize_card)
                            .unwrap_or_else(|| "a card".into()),
                        1,
                    )],
                }
            } else {
                vec![(e.card.clone().unwrap_or_else(|| "a card".into()), 1)]
            }
        } else {
            vec![]
        };
        if matches!(e.kind.as_str(), "bought" | "official-buy") {
            for (card, n) in &cards {
                for _ in 0..*n {
                    bought.push((p, card.clone()));
                }
            }
        } else if is_gain_kind(&e.kind) {
            cards.retain_mut(|(card, n)| {
                while *n > 0 {
                    if let Some(at) = bought.iter().position(|(bp, bc)| *bp == p && bc == card) {
                        bought.remove(at);
                        *n -= 1;
                    } else {
                        break;
                    }
                }
                *n > 0
            });
            if cards.is_empty() {
                continue;
            }
        }
        let at = match doings.iter().position(|d| d.player == p) {
            Some(at) => at,
            None => {
                doings.push(Doings {
                    player: p,
                    ..Doings::default()
                });
                doings.len() - 1
            }
        };
        match verb {
            Some(verb) => {
                for (card, n) in cards {
                    doings[at].add_many(verb, card, n);
                }
                if e.kind == "official-play-using-way"
                    && let Some(ways) = parse_official_way(&e.text, player_name)
                {
                    for (way, n) in ways {
                        doings[at].add_many("used", way, n);
                    }
                }
            }
            None => {
                let prefix = format!("{} ", name(p));
                let text = e.text.strip_prefix(&prefix).unwrap_or(&e.text);
                let text = text.trim_end_matches('.');
                doings[at].notes.push(text.to_string());
            }
        }
    }
    let mut lines = vec![];
    for d in &doings {
        let text = d.text();
        if d.player == span.player {
            let text = match (text.is_empty(), ongoing) {
                (true, true) => "nothing yet".into(),
                (true, false) => "played and gained nothing".into(),
                (false, true) => format!("{text} (so far)"),
                (false, false) => text,
            };
            lines.push(format!("{} T{}: {text}", name(d.player), span.number));
        } else if !text.is_empty() {
            lines.push(format!("{}: {text}", name(d.player)));
        }
    }
    let first_seq = span.entries.first().map_or(0, |e| e.seq);
    TurnSummary {
        player: span.player,
        turn: span.number,
        first_seq,
        last_seq: span.entries.last().map_or(first_seq, |e| e.seq),
        summary: lines.join(". "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        seq: usize,
        kind: &str,
        player: Option<u8>,
        card: Option<&str>,
        text: &str,
    ) -> LogEntry {
        LogEntry {
            seq,
            kind: kind.into(),
            player,
            card: card.map(Into::into),
            text: text.into(),
        }
    }

    #[test]
    fn legacy_turn_headers_and_extra_turns_share_the_same_numbering() {
        let mut log = vec![
            entry(1, "turn-start", Some(0), None, "Ada starts turn 1."),
            entry(
                2,
                "turn-start",
                Some(0),
                Some("Outpost"),
                "Ada starts turn 2",
            ),
            entry(3, "played", Some(0), None, "Ada starts turn 3"),
        ];
        assert_eq!(log[2].turn_number(), None);
        assert_eq!(
            split(&log).iter().map(|t| t.number).collect::<Vec<_>>(),
            [1, 2]
        );
        log[0].text = "Ada starts turn 1 starts turn 17".into();
        assert_eq!(log[0].turn_number(), Some(17));
    }

    #[test]
    fn a_turn_sums_up_its_players_doings_in_order() {
        let log = vec![
            entry(0, "noted", None, None, "Setup"),
            entry(1, "turn-start", Some(0), None, "Ann starts turn 3"),
            entry(2, "played", Some(0), Some("Witch"), "Ann plays Witch"),
            entry(3, "drew", Some(0), None, "Ann draws 2 cards"),
            entry(4, "gained", Some(1), Some("Curse"), "Ben gains Curse"),
            entry(5, "played", Some(0), Some("Copper"), "Ann plays Copper"),
            entry(6, "played", Some(0), Some("Copper"), "Ann plays Copper"),
            entry(7, "counter", Some(0), None, "Ann takes 2 Coffers"),
            entry(8, "bought", Some(0), Some("Gold"), "Ann buys Gold"),
            entry(9, "gained", Some(0), Some("Gold"), "Ann gains Gold"),
            entry(10, "turn-start", Some(1), None, "Ben starts turn 3"),
            entry(11, "drew", Some(1), None, "Ben draws 5 cards"),
        ];
        let names = ["Ann".to_string(), "Ben".to_string()];
        let turns: Vec<_> = split(&log)
            .into_iter()
            .map(|t| summarize(t, &names, t.number == 3 && t.player == 1))
            .collect();
        assert_eq!(
            turns,
            vec![
                TurnSummary {
                    player: 0,
                    turn: 3,
                    first_seq: 1,
                    last_seq: 9,
                    summary: "Ann T3: played Witch, Copper x2; bought Gold; takes 2 Coffers. \
                              Ben: gained Curse"
                        .into(),
                },
                TurnSummary {
                    player: 1,
                    turn: 3,
                    first_seq: 10,
                    last_seq: 11,
                    summary: "Ben T3: nothing yet".into(),
                },
            ]
        );
    }

    #[test]
    fn official_turns_summarize_verbs_multi_card_lists_and_notes() {
        let log = vec![
            entry(1, "turn-start", Some(0), None, "YoSniper starts turn 8"),
            entry(
                2,
                "official-play",
                Some(0),
                Some("Grotto"),
                "YoSniper plays 1 Grotto.",
            ),
            entry(
                3,
                "official-set-aside-with",
                Some(0),
                None,
                "YoSniper sets 2 card aside with Grotto.",
            ),
            entry(
                4,
                "official-play-treasures-for",
                Some(0),
                None,
                "YoSniper plays 3 Copper, 1 Silver, 1 Gold. (+$8)",
            ),
            entry(
                5,
                "official-buy-and-gain",
                Some(0),
                None,
                "YoSniper buys and gains 2 Encampment.",
            ),
            entry(
                6,
                "official-player-gets-vp",
                Some(0),
                None,
                "YoSniper gets 1 VP.",
            ),
            entry(7, "turn-start", Some(1), None, "SolDominion starts turn 8"),
            entry(
                8,
                "official-set-aside-with",
                Some(1),
                None,
                "SolDominion sets 2 Province, 1 Copper, 1 Estate aside with Grotto.",
            ),
            entry(
                9,
                "official-play-treasures-for",
                Some(1),
                None,
                "SolDominion plays 3 Copper, 1 Silver, 1 Gold. (+$8)",
            ),
            entry(
                10,
                "official-buy",
                Some(1),
                Some("Amass"),
                "SolDominion buys 1 Amass.",
            ),
            entry(
                11,
                "official-gain",
                Some(1),
                Some("Catacombs"),
                "SolDominion gains 1 Catacombs.",
            ),
            entry(
                12,
                "official-takes-debt",
                Some(1),
                None,
                "SolDominion takes 6 debt.",
            ),
            entry(
                13,
                "official-repays-debt",
                Some(1),
                None,
                "SolDominion repays 5 debt.",
            ),
        ];
        let names = ["YoSniper".to_string(), "SolDominion".to_string()];
        let turns: Vec<_> = split(&log)
            .into_iter()
            .map(|t| summarize(t, &names, false))
            .collect();
        assert_eq!(
            turns,
            vec![
                TurnSummary {
                    player: 0,
                    turn: 8,
                    first_seq: 1,
                    last_seq: 6,
                    summary: "YoSniper T8: played Grotto, Copper x3, Silver, Gold; \
                              set aside a card x2; bought Encampment x2; gets 1 VP"
                        .into(),
                },
                TurnSummary {
                    player: 1,
                    turn: 8,
                    first_seq: 7,
                    last_seq: 13,
                    summary: "SolDominion T8: set aside Province x2, Copper, Estate; \
                              played Copper x3, Silver, Gold; bought Amass; gained Catacombs; \
                              takes 6 debt; repays 5 debt"
                        .into(),
                },
            ]
        );
    }

    #[test]
    fn official_buy_deduplicates_matching_gain_and_handles_ways_and_experiment() {
        let log = vec![
            entry(1, "turn-start", Some(0), None, "Ann starts turn 4"),
            entry(
                2,
                "official-play-using-way",
                Some(0),
                None,
                "Ann plays 1 Copper using Way of the Otter.",
            ),
            entry(
                3,
                "official-uses-way",
                Some(0),
                Some("Way of the Pig"),
                "Ann uses Way of the Pig.",
            ),
            entry(
                4,
                "official-buy",
                Some(0),
                Some("Silver"),
                "Ann buys 1 Silver.",
            ),
            entry(
                5,
                "official-gain",
                Some(0),
                Some("Silver"),
                "Ann gains 1 Silver.",
            ),
            entry(
                6,
                "official-buy-and-gain",
                Some(0),
                Some("Experiment"),
                "Ann buys and gains 1 Experiment.",
            ),
            entry(
                7,
                "official-gain-another-experiment",
                Some(0),
                None,
                "Ann gains another [Experiment]",
            ),
            entry(
                8,
                "official-reveal-hand",
                Some(0),
                None,
                "Ann reveals their hand: 1 Fool, 1 Copper, 1 Silver, 1 Gold.",
            ),
        ];
        let names = ["Ann".to_string(), "Ben".to_string()];
        let turns = split(&log);
        let summary = summarize(turns[0], &names, false);
        assert_eq!(
            summary.summary,
            "Ann T4: played Copper; used Way of the Otter, Way of the Pig; \
             bought Silver, Experiment; gained Experiment; \
             revealed Fool, Copper, Silver, Gold"
        );
    }

    #[test]
    fn official_extended_verbs_and_counter_notes() {
        let log = vec![
            entry(1, "turn-start", Some(0), None, "Ann starts turn 5"),
            entry(
                2,
                "official-play-again",
                Some(0),
                Some("Village"),
                "Ann plays 1 Village again.",
            ),
            entry(
                3,
                "official-play-third",
                Some(0),
                Some("Village"),
                "Ann plays 1 Village a third time.",
            ),
            entry(
                4,
                "official-play-with",
                Some(0),
                None,
                "Ann plays 1 Smithy. (Throne Room)",
            ),
            entry(
                5,
                "official-play-treasures-again-for",
                Some(0),
                None,
                "Ann plays 2 Gold again. (+$6)",
            ),
            entry(
                6,
                "official-play-nullified",
                Some(0),
                Some("Copper"),
                "Ann plays 1 Copper (nullified by [Highwayman]).",
            ),
            entry(
                7,
                "official-play-enlightened",
                Some(0),
                Some("Copper"),
                "Ann plays 1 Copper for +1 Card +1 Action",
            ),
            entry(
                8,
                "official-gain-on-drawpile",
                Some(0),
                Some("Silver"),
                "Ann gains 1 Silver onto their drawpile.",
            ),
            entry(
                9,
                "official-gain-from-trash",
                Some(0),
                Some("Gold"),
                "Ann gains 1 Gold from trash.",
            ),
            entry(
                10,
                "official-gain-to-hand",
                Some(0),
                Some("Copper"),
                "Ann gains 1 Copper to their hand.",
            ),
            entry(
                11,
                "official-gain-setting-aside",
                Some(0),
                Some("Estate"),
                "Ann gains 1 Estate setting it aside.",
            ),
            entry(
                12,
                "official-trash-with",
                Some(0),
                None,
                "Ann trashes 2 Copper. (Chapel)",
            ),
            entry(
                13,
                "official-discard-with",
                Some(0),
                None,
                "Ann discards 1 card, 1 Estate. (Cellar)",
            ),
            entry(
                14,
                "official-discard-from-exile",
                Some(0),
                None,
                "Ann discards 2 Duchy from Exile.",
            ),
            entry(
                15,
                "official-discard-revealed",
                Some(0),
                Some("Gold"),
                "Ann discards and reveals 1 Gold.",
            ),
            entry(
                16,
                "official-topdeck-with",
                Some(0),
                None,
                "Ann topdecks 1 Province with Courtyard.",
            ),
            entry(
                17,
                "official-back-on-deck",
                Some(0),
                None,
                "Ann puts 2 cards back onto their deck.",
            ),
            entry(
                18,
                "official-reveal-searching-and-finding",
                Some(0),
                None,
                "Ann reveals 1 Copper, 1 Estate and finally 1 Village.",
            ),
            entry(
                19,
                "official-reveal-hand",
                Some(0),
                None,
                "Ann reveals their hand: .",
            ),
            entry(
                20,
                "official-receives",
                Some(0),
                Some("The Sun's Gift"),
                "Ann receives The Sun's Gift.",
            ),
            entry(
                21,
                "official-return-to",
                Some(0),
                None,
                "Ann returns 1 Horse to Horse.",
            ),
            entry(
                22,
                "official-call",
                Some(0),
                Some("Coin of the Realm"),
                "Ann calls 1 Coin of the Realm.",
            ),
            entry(
                23,
                "official-exile",
                Some(0),
                Some("Duchy"),
                "Ann exiles 1 Duchy.",
            ),
            entry(
                24,
                "official-blocks-with",
                Some(1),
                Some("Moat"),
                "Ben blocks with Moat.",
            ),
            entry(
                25,
                "official-reacts-with",
                Some(1),
                Some("Diplomat"),
                "Ben reacts with 1 Diplomat.",
            ),
            entry(
                26,
                "official-reacts-playing",
                Some(1),
                Some("Sheepdog"),
                "Ben reacts with 1 Sheepdog, playing it.",
            ),
            entry(
                27,
                "official-gets-coffers",
                Some(0),
                None,
                "Ann gets +2 Coffers.",
            ),
            entry(
                28,
                "official-uses-coffers",
                Some(0),
                None,
                "Ann uses 2 Coffers. (+$2)",
            ),
            entry(
                29,
                "official-gets-villagers",
                Some(0),
                None,
                "Ann gets +2 Villagers.",
            ),
            entry(
                30,
                "official-spends-favors",
                Some(0),
                None,
                "Ann spends 2 Favors.",
            ),
            entry(
                31,
                "official-player-moves-token-to",
                Some(0),
                None,
                "Ann moves +1 Card token to Village.",
            ),
            entry(
                32,
                "official-player-flips-token-down",
                Some(0),
                None,
                "Ann flips Journey token face down.",
            ),
            entry(
                33,
                "official-returns-minus-coin-token",
                Some(0),
                None,
                "Ann returns -$1 token set by Bridge Troll. (-$1)",
            ),
            entry(
                34,
                "official-repays-some-debt",
                Some(0),
                None,
                "Ann repays 2 debt (4 remaining).",
            ),
        ];
        let names = ["Ann".to_string(), "Ben".to_string()];
        let summary = summarize(split(&log)[0], &names, false);
        assert_eq!(
            summary.summary,
            "Ann T5: played Village x2, Smithy, Gold x2, Copper x2; \
             gained Silver, Gold, Copper, Estate; \
             trashed Copper x2; \
             discarded a card, Estate, Duchy x2, Gold; \
             put onto their deck Province, a card x2; \
             revealed Copper, Estate, Village; \
             received The Sun's Gift; \
             returned Horse; \
             called Coin of the Realm; \
             exiled Duchy; \
             gets +2 Coffers; \
             uses 2 Coffers. (+$2); \
             gets +2 Villagers; \
             spends 2 Favors; \
             moves +1 Card token to Village; \
             flips Journey token face down; \
             returns -$1 token set by Bridge Troll. (-$1); \
             repays 2 debt (4 remaining). \
             Ben: was unaffected thanks to Moat; reacted with Diplomat, Sheepdog"
        );
    }

    #[test]
    fn entry_cards_extracts_multi_copy_official_buys_and_falls_back_to_card() {
        assert_eq!(
            entry_cards(
                "official-buy-and-gain",
                None,
                "YoSniper buys and gains 2 Encampment.",
                None,
            ),
            vec![("Encampment".into(), 2)]
        );
        assert_eq!(
            entry_cards("official-buy-and-gain", Some("Search"), "unused", None),
            vec![("Search".into(), 1)]
        );
        assert_eq!(
            entry_cards("bought", Some("Riverboat"), "Ben buys Riverboat", None),
            vec![("Riverboat".into(), 1)]
        );
    }
}
