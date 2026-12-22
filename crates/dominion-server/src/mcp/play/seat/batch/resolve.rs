//! Match only the next single decision. Never search ahead or reuse a prior index.
use super::{AgentDecision, AgentOption, FollowUp, hand_play};
use FollowUp::*;

type Match<T> = Result<T, &'static str>;

fn card_is(o: &AgentOption, name: &str) -> bool {
    o.card
        .as_deref()
        .is_some_and(|c| c.eq_ignore_ascii_case(name))
}

fn select<'a>(
    d: &'a AgentDecision,
    used: &[u32],
    matches: impl Fn(&AgentOption) -> bool,
) -> Match<&'a AgentOption> {
    let mut options = d
        .options
        .iter()
        .filter(|o| !used.contains(&o.index) && matches(o));
    let first = options.next().ok_or("requested option is not offered")?;
    // Only interchangeable copies of the same visible card may tie.
    if options.any(|other| {
        first.card.is_none()
            || first.zone.as_deref() != Some("hand")
            || *other
                != (AgentOption {
                    index: other.index,
                    ..first.clone()
                })
    }) {
        return Err("ambiguous options");
    }
    Ok(first)
}

pub(super) fn offered<'a>(d: &'a AgentDecision, name: &str) -> Match<&'a AgentOption> {
    select(d, &[], |o| hand_play(o).is_some() && card_is(o, name))
}

fn many(d: &AgentDecision, names: &[String], by_card: bool) -> Match<Vec<u32>> {
    let mut indices = vec![];
    for name in names {
        let option = select(d, &indices, |o| {
            if by_card {
                card_is(o, name)
            } else {
                o.label == *name
            }
        })?;
        indices.push(option.index);
    }
    Ok(indices)
}

impl FollowUp {
    pub(super) fn validate(&self) -> Match<()> {
        let valid = match self {
            Play { card }
            | Treasure { card }
            | Buy { card }
            | BuyLandscape { card }
            | Gain { card } => !card.trim().is_empty(),
            SpendCoffers { value } | PayDebt { value } => (1..=i32::MAX as u32).contains(value),
            SpendVillager {} => true,
            EndPhase { phase } => matches!(phase.as_str(), "action" | "buy" | "night"),
            Discard { cards } | Trash { cards } | Topdeck { cards } => {
                cards.iter().all(|s| !s.trim().is_empty())
            }
            Mode { labels } => labels.iter().all(|s| !s.trim().is_empty()),
            Choose { prompt, labels } => {
                !prompt.trim().is_empty() && labels.iter().all(|s| !s.trim().is_empty())
            }
        };
        valid
            .then_some(())
            .ok_or("invalid phase, amount, name or label")
    }

    pub(super) fn phase(&self) -> Option<&str> {
        match self {
            Play { .. } | SpendVillager {} => Some("action"),
            Treasure { .. }
            | Buy { .. }
            | BuyLandscape { .. }
            | SpendCoffers { .. }
            | PayDebt { .. } => Some("buy"),
            EndPhase { phase } => Some(phase),
            _ => None,
        }
    }

    pub(super) fn resolve(&self, d: &AgentDecision, source: Option<&str>) -> Match<Vec<u32>> {
        let indices = if self.phase().is_some() {
            let choice = match self {
                Play { card } | Treasure { card } => offered(d, card)?,
                _ => select(d, &[], |o| match self {
                    Buy { card } => o.action == "buy" && card_is(o, card),
                    BuyLandscape { card } => o.action == "buy-landscape" && card_is(o, card),
                    SpendVillager {} => o.action == "spend-villager",
                    SpendCoffers { value } => {
                        o.action == "spend-coffers" && o.value == Some(*value as i32)
                    }
                    PayDebt { value } => o.action == "pay-debt" && o.value == Some(*value as i32),
                    EndPhase { .. } => o.action == "end-phase",
                    _ => false,
                })?,
            };
            vec![choice.index]
        } else {
            if source.is_none() || d.source.as_deref() != source {
                return Err("unexpected card effect");
            }
            match (self, d.purpose.as_str(), d.kind.as_str()) {
                (Discard { cards }, "discard", "cards")
                | (Trash { cards }, "trash", "cards")
                | (Topdeck { cards }, "top-deck", "cards")
                    if d.options.iter().all(|o| {
                        o.action == "select"
                            && o.zone.as_deref() == Some("hand")
                            && o.card.is_some()
                    }) =>
                {
                    many(d, cards, true)?
                }
                (Gain { card }, "gain", "pile") => {
                    vec![select(d, &[], |o| o.action == "pile" && card_is(o, card))?.index]
                }
                (Mode { labels }, "mode", "choose")
                    if d.options.iter().all(|o| o.action == "mode") =>
                {
                    many(d, labels, false)?
                }
                (Choose { prompt, labels }, purpose, _)
                    if *prompt == d.prompt
                        && !matches!(purpose, "turn" | "trigger" | "reaction" | "mode")
                        && d.options
                            .iter()
                            .all(|o| o.action != "select" || o.card.is_some()) =>
                {
                    many(d, labels, false)?
                }
                _ => return Err("unexpected decision or prompt"),
            }
        };
        let count = indices.len() as u32;
        if !matches!((d.min, d.max), (Some(min), Some(max)) if min <= count && count <= max) {
            return Err("wrong number of selections");
        }
        Ok(indices)
    }
}
