//! What every producer of a view holds to beyond its JSON Schema: the names zones,
//! phases and landscape kinds go by, how piles out of the Supply and face-down ones are
//! given, counts that add up (a zone's `order` too), decisions whose groups can be told
//! apart (and whose `phase` and `alternatives` are consistent with the turn and groups),
//! notes that count only tokens, and table extras that say no more than the view. The
//! table and the agents read a view by these, whoever made it: the engine's projection
//! and the dominion.games reducer both test theirs against [`violations`].

use crate::api::TableExtras;
use crate::{AgentDecision, AgentView, CardCount, PileKind, PlayerView, SetupRole};
use std::collections::BTreeSet;

/// The zones a player's `otherZones` holds: set-aside cards, cards taken off a deck
/// to look at or reveal, and the mats.
pub const OTHER_ZONES: [&str; 6] = [
    "setAside",
    "looking",
    "tavern",
    "island",
    "nativeVillage",
    "exile",
];

/// The zones every view has, by the names an option's card or an uncertain group is
/// placed with.
pub const COMMON_ZONES: [&str; 6] = ["hand", "deck", "discard", "inPlay", "pile", "trash"];

/// Only an Event or a Project, which are bought, has a `cost`.
pub const LANDSCAPE_KINDS: [&str; 9] = [
    "event", "landmark", "project", "way", "ally", "trait", "prophecy", "study", "other",
];

/// Valid turn and decision phase names (`#/$defs/phase` in the schema).
///
/// Every producer sets `decision.phase` on phase-level turn decisions (`action`, `buy`,
/// `night`, `cleanup`) and leaves it `None` on card-sourced or mid-effect decisions;
/// whenever `decision.phase` is `Some(p)`, `turn.phase` must also be `Some(p)`.
pub const PHASES: [&str; 6] = ["start", "action", "buy", "night", "cleanup", "end"];

fn is_zone(name: &str) -> bool {
    COMMON_ZONES.contains(&name) || OTHER_ZONES.contains(&name)
}

fn kebab(s: &str) -> bool {
    let ok = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    !s.is_empty() && s.chars().all(ok) && !s.starts_with('-') && !s.ends_with('-')
}

/// Whether a zone's `order` names every card in it, each as known.
fn in_order(z: &crate::ZoneView) -> bool {
    let mut named = crate::CardCount::new();
    for card in &z.order {
        *named.entry(card.clone()).or_default() += 1;
    }
    z.unknown == 0 && named == z.known
}

/// What a decision gets wrong, in words. An agent tells a decision's groups apart only
/// by their prompts, so no two are the same, every option is in one of its groups,
/// `phase` (when present) is a valid phase on a non-card-sourced decision, and
/// `alternatives` (when present) lists at least two non-empty combinations of existing
/// groups.
pub fn decision_violations(d: &AgentDecision) -> Vec<String> {
    let mut out = vec![];
    let mut prompts = BTreeSet::new();
    for g in &d.groups {
        if !prompts.insert(g.prompt.as_str()) {
            out.push(format!("two groups are asked {:?}", g.prompt));
        }
    }
    for o in &d.options {
        if !d.groups.is_empty() && d.groups.iter().all(|g| g.group != o.group) {
            out.push(format!("option {} is in no group", o.index));
        }
    }
    if let Some(phase) = d.phase.as_deref() {
        if !PHASES.contains(&phase) {
            out.push(format!("decision has unknown phase {phase:?}"));
        }
        if d.source.is_some() {
            out.push(format!(
                "decision has phase {phase:?} and card source {:?}",
                d.source
            ));
        }
    } else if d.kind == "turn" {
        out.push("turn decision has no phase".into());
    }
    if !d.alternatives.is_empty() {
        if d.alternatives.len() < 2 {
            out.push("decision lists fewer than two alternatives".into());
        }
        for alt in &d.alternatives {
            if alt.is_empty() {
                out.push("decision has an empty alternative".into());
            }
            for &g in alt {
                if d.groups.iter().all(|dg| dg.group != g) {
                    out.push(format!("decision alternative names unknown group {g}"));
                }
            }
        }
    }
    out
}

/// Everything `view`, and the `table` extras sent with it, get wrong, in words.
pub fn violations(view: &AgentView, table: Option<&TableExtras>) -> Vec<String> {
    let mut out = vec![];
    let mut zone = |what: String, count: u32, known: &CardCount, unknown: u32| {
        if known.values().sum::<u32>() + unknown != count {
            out.push(format!(
                "{what} holds {count} cards but accounts for another number"
            ));
        }
        if known.values().any(|&n| n == 0) {
            out.push(format!("{what} lists a card it has none of"));
        }
    };
    let players: Vec<&PlayerView> = view.you.iter().chain(&view.opponents).collect();
    zone(
        "the trash".into(),
        view.trash.count,
        &view.trash.known,
        view.trash.unknown,
    );
    for p in &players {
        let who = &p.name;
        zone(
            format!("{who}'s hand"),
            p.hand.count,
            &p.hand.known,
            p.hand.unknown,
        );
        zone(
            format!("{who}'s cards in play"),
            p.in_play.count,
            &p.in_play.known,
            p.in_play.unknown,
        );
        zone(
            format!("{who}'s deck"),
            p.deck.count,
            &p.deck.known,
            p.deck.unknown,
        );
        zone(
            format!("{who}'s discard pile"),
            p.discard.count,
            &p.discard.known,
            p.discard.unknown,
        );
        for (key, z) in &p.other_zones {
            zone(format!("{who}'s {key}"), z.count, &z.known, z.unknown);
        }
    }
    for p in &players {
        for (key, z) in &p.other_zones {
            if !OTHER_ZONES.contains(&key.as_str()) {
                out.push(format!("{}'s zone {key:?} has no such name", p.name));
            }
            if z.count == 0 {
                out.push(format!("{}'s zone {key:?} is listed empty", p.name));
            }
            if !z.order.is_empty() && !in_order(z) {
                out.push(format!(
                    "{}'s zone {key:?} gives an order of other cards than it holds",
                    p.name
                ));
            }
        }
        for u in &p.uncertain {
            for z in u.zones.iter().filter(|z| !is_zone(z)) {
                out.push(format!("{}'s uncertain cards are in {z:?}", p.name));
            }
        }
    }
    let seats: BTreeSet<u8> = players.iter().map(|p| p.index).collect();
    if seats.len() != players.len() {
        out.push("two players have one seat".into());
    }
    if let (Some(seat), Some(you)) = (view.seat, &view.you)
        && you.index != seat
    {
        out.push(format!(
            "the view is seat {seat}'s but `you` is seat {}",
            you.index
        ));
    }
    for u in &view.uncertain {
        for z in u.zones.iter().filter(|z| !is_zone(&z.zone)) {
            out.push(format!("uncertain cards are in {:?}", z.zone));
        }
    }
    // A Kingdom pile is in the Supply, and the Ruins are none, though the table draws
    // every Supply pile but the basic cards' with them. A face-down pile shows no card
    // and is named for its own (the Black Market deck: "Black Market"). The Boons' and
    // the Hexes' decks are `boons` and `hexes`, never piles.
    for p in &view.non_supply {
        if p.kingdom {
            out.push(format!("{} is a Kingdom pile out of the Supply", p.card));
        }
    }
    for p in view.supply.iter().filter(|p| p.kingdom) {
        if p.types.iter().any(|t| t == "Ruins") {
            out.push(format!(
                "{} is a pile of Ruins called a Kingdom pile",
                p.card
            ));
        }
    }
    for p in view.supply.iter().chain(&view.non_supply) {
        if p.hidden && (p.top.is_some() || p.cost.is_some()) {
            out.push(format!("{} is face down with a card to show", p.card));
        }
        if p.types.iter().any(|t| t == "Boon" || t == "Hex") {
            out.push(format!("{} is a pile of Boons or Hexes", p.card));
        }
    }
    for l in &view.landscapes {
        if !LANDSCAPE_KINDS.contains(&l.kind.as_str()) {
            out.push(format!("{} is a landscape of kind {:?}", l.card, l.kind));
        }
        if l.cost.is_some() && !matches!(l.kind.as_str(), "event" | "project" | "other") {
            out.push(format!("{} is a {} with a cost", l.card, l.kind));
        }
    }
    // A note's count is tokens or VP, which the table draws: a pile's role has none.
    for n in &view.notes {
        let marks = matches!(
            n.setup,
            Some(SetupRole::Bane | SetupRole::ExtraPile | SetupRole::ChosenPile)
        );
        if marks && n.count != 0 {
            out.push(format!(
                "{}'s note of a pile's role counts {}",
                n.source, n.count
            ));
        }
    }
    for e in &view.since_last_decision {
        if !kebab(&e.kind) {
            out.push(format!("log entry {} has type {:?}", e.seq, e.kind));
        }
    }
    for o in view.decision.iter().flat_map(|d| &d.options) {
        if let Some(z) = o.zone.as_deref().filter(|z| !is_zone(z)) {
            out.push(format!("option {} is in {z:?}", o.index));
        }
    }
    if let Some(phase) = view.turn.phase.as_deref()
        && !PHASES.contains(&phase)
    {
        out.push(format!("turn has unknown phase {phase:?}"));
    }
    if let Some(d) = &view.decision {
        out.extend(decision_violations(d));
        if let Some(phase) = d.phase.as_deref()
            && view.turn.phase.as_deref() != Some(phase)
        {
            out.push(format!(
                "decision has phase {phase:?} but turn has phase {:?}",
                view.turn.phase
            ));
        }
    }
    let Some(table) = table else { return out };
    if table.players.len() != players.len() {
        out.push("the table extras are not one per player".into());
    }
    for t in &table.players {
        let Some(p) = players.iter().find(|p| p.index == t.seat) else {
            out.push(format!("the table extras name seat {}", t.seat));
            continue;
        };
        let mut named = CardCount::new();
        for c in &t.in_play {
            *named.entry(c.card.clone()).or_default() += 1;
        }
        for (card, n) in &named {
            if p.in_play.known.get(card).copied().unwrap_or(0) < *n {
                out.push(format!(
                    "the table extras put {n} {card} in play for {}, more than the view knows",
                    p.name
                ));
            }
        }
        let aside = p.other_zones.get("setAside");
        let held: u32 = t.set_aside.iter().map(|s| s.count).sum();
        if held > aside.map_or(0, |z| z.count) {
            out.push(format!(
                "the table extras hold {held} of {}'s set-aside cards, more than there are",
                p.name
            ));
        }
        let mut seen = CardCount::new();
        for s in &t.set_aside {
            if s.known.values().sum::<u32>() > s.count {
                out.push(format!(
                    "{}'s cards set aside for {} name more than it holds",
                    p.name, s.card
                ));
            }
            for (card, n) in &s.known {
                *seen.entry(card.clone()).or_default() += n;
            }
        }
        for (card, n) in &seen {
            if aside.and_then(|z| z.known.get(card)).copied().unwrap_or(0) < *n {
                out.push(format!(
                    "the table extras set aside {n} {card} for {}, more than the view knows",
                    p.name
                ));
            }
        }
        let discarded = [&view.boons, &view.hexes]
            .into_iter()
            .flatten()
            .flat_map(|d| &d.discard)
            .collect::<Vec<_>>();
        for card in &t.fates {
            if view.boons.is_none() && view.hexes.is_none() {
                out.push(format!(
                    "{} has {card} out in a game without Boons or Hexes",
                    p.name
                ));
            } else if discarded.contains(&card) {
                out.push(format!(
                    "{} has {card} out, which lies in its discard pile",
                    p.name
                ));
            } else if p.boons.contains(card) {
                out.push(format!("{} has {card} out and keeps it too", p.name));
            }
        }
        if t.discard_top.is_some() && p.discard.count == 0 {
            out.push(format!("{}'s empty discard pile has a top card", p.name));
        }
        if let Some(parts) = &t.score {
            let total = parts.iter().map(|s| s.vp).sum::<i32>() + p.tokens.vp_tokens;
            if p.vp != Some(total) {
                out.push(format!(
                    "{}'s score parts and VP tokens come to {total}, their VP to {:?}",
                    p.name, p.vp
                ));
            }
            for s in parts {
                let known = p.owned.known.get(&s.card).copied().unwrap_or(0);
                if s.count > known + p.owned.unknown {
                    out.push(format!(
                        "the table extras score {} {} for {}, more than the view lets them own",
                        s.count, s.card, p.name
                    ));
                }
            }
        }
    }
    for name in &table.shadowed {
        let Some(p) = view.supply.iter().find(|p| &p.card == name) else {
            out.push(format!(
                "the table extras shadow {name}, which is no Supply pile"
            ));
            continue;
        };
        let alike = (p.structure.as_ref())
            .is_some_and(|s| s.kind == PileKind::Shuffled || s.cards.len() < 2);
        if p.hidden || p.count < 2 || alike {
            out.push(format!(
                "the table extras shadow {name}, whose cards the view can't know to differ"
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgentOption, DecisionGroup};

    fn base_decision() -> AgentDecision {
        AgentDecision {
            id: "d1".into(),
            player: Some(0),
            prompt: "Buy".into(),
            kind: "choose".into(),
            purpose: "either".into(),
            source: None,
            phase: Some("buy".into()),
            ordered: false,
            name_any: false,
            min: None,
            max: None,
            groups: vec![
                DecisionGroup {
                    group: 0,
                    kind: "cards".into(),
                    prompt: "Buy".into(),
                    min: 0,
                    max: 1,
                },
                DecisionGroup {
                    group: 1,
                    kind: "cards".into(),
                    prompt: "Play Treasures".into(),
                    min: 0,
                    max: 1,
                },
            ],
            alternatives: vec![vec![0], vec![1]],
            options: vec![AgentOption {
                index: 0,
                group: 0,
                action: "buy".into(),
                label: "Buy Silver".into(),
                card: Some("Silver".into()),
                zone: None,
                cost: None,
                value: None,
                player: None,
            }],
        }
    }

    #[test]
    fn decision_contract_enforces_phase_and_alternatives() {
        let ok = base_decision();
        assert!(decision_violations(&ok).is_empty());

        let mut bad_phase = ok.clone();
        bad_phase.phase = Some("bogus".into());
        assert!(!decision_violations(&bad_phase).is_empty());

        let mut sourced_phase = ok.clone();
        sourced_phase.source = Some("Cellar".into());
        assert!(!decision_violations(&sourced_phase).is_empty());

        let mut turn_without_phase = ok.clone();
        turn_without_phase.kind = "turn".into();
        turn_without_phase.phase = None;
        assert!(!decision_violations(&turn_without_phase).is_empty());

        let mut bad_alt = ok.clone();
        bad_alt.alternatives = vec![vec![0], vec![99]];
        assert!(!decision_violations(&bad_alt).is_empty());

        let mut single_alt = ok;
        single_alt.alternatives = vec![vec![0]];
        assert!(!decision_violations(&single_alt).is_empty());
    }
}
