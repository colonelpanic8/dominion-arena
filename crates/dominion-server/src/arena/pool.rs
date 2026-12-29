//! Which card pool a game is in, and so the leaderboard it counts on: the smallest that has
//! every card it could be dealt, if its players play enough of that pool.

use super::db::Standing;
use crate::hub;
use dominion_engine::{Card, Set};
use dominion_protocol::lobby::{CardCount, Pool, TableSpec};
use std::collections::{BTreeSet, HashMap};

/// An account's standings by pool (its slug).
pub(super) type Standings = HashMap<String, Standing>;

pub(super) fn standing(standings: &Standings, pool: Pool) -> Standing {
    standings.get(pool.slug()).copied().unwrap_or_default()
}

/// Promos are no expansion, and Arcana isn't out yet.
pub(super) fn counted(set: Set) -> bool {
    !matches!(set, Set::Promos | Set::Arcana)
}

fn piles(set: Set) -> impl Iterator<Item = Card> {
    Card::in_set(set).filter(|c| {
        let def = c.def();
        def.kingdom && !def.removed && !def.unimplemented
    })
}

fn sets_of(pool: Pool) -> BTreeSet<Set> {
    match pool.sets() {
        [] => Set::ALL.iter().copied().collect(),
        sets => sets.iter().map(|s| hub::set(s).expect("a set")).collect(),
    }
}

/// The expansions the pools count, then the other sets that can be dealt.
pub(super) fn covered() -> impl Iterator<Item = Set> {
    expansions().chain([Set::Arcana, Set::Promos])
}

/// The expansions the pools count.
fn expansions() -> impl Iterator<Item = Set> {
    Set::ALL.iter().copied().filter(|&s| counted(s))
}

/// How much of `set` is left without `out`.
pub(super) fn count(set: Set, out: &BTreeSet<String>) -> CardCount {
    let left = |c: &Card| !out.contains(c.name());
    let landscapes = Card::in_set(set)
        .filter(|c| c.kind().is_landscape() && !c.def().removed && !c.def().unimplemented);
    CardCount {
        piles: piles(set).filter(left).count() as u32,
        landscapes: landscapes.filter(left).count() as u32,
    }
}

/// Whether three quarters of `set`'s Kingdom piles are left without `out`.
fn plays(set: Set, out: &BTreeSet<String>) -> bool {
    count(set, out).is_enough_of(count(set, &BTreeSet::new()))
}

/// The expansions of `pool` that a deal from `sets` (empty: every one) without `out`
/// leaves out.
pub(super) fn missing(pool: Pool, sets: &[Set], out: &BTreeSet<String>) -> Vec<Set> {
    (sets_of(pool).into_iter())
        .filter(|s| counted(*s))
        .filter(|s| !(sets.is_empty() || sets.contains(s)) || !plays(*s, out))
        .collect()
}

/// Whether players who are never dealt `out` can be rated in `pool`.
pub(super) fn open_to(pool: Pool, out: &BTreeSet<String>) -> bool {
    missing(pool, &[], out).len() <= pool.may_miss()
}

/// The pool of a game with `cards` for certain and the rest dealt from `sets` (none: there
/// is no rest; empty: every set) without `out`.
pub(super) fn of(cards: &[Card], sets: Option<&[Set]>, out: &BTreeSet<String>) -> Option<Pool> {
    let mut from: BTreeSet<Set> = cards.iter().map(|c| c.set()).collect();
    if let Some(sets) = sets {
        from.extend(Set::ALL.iter().filter(|s| {
            (sets.is_empty() || sets.contains(s))
                && Card::in_set(**s).any(|c| {
                    (c.def().kingdom || c.kind().is_landscape())
                        && !c.def().unimplemented
                        && !out.contains(c.name())
                })
        }));
    }
    (Pool::ALL.into_iter().rev()).find(|&pool| {
        from.is_subset(&sets_of(pool))
            && missing(pool, sets.unwrap_or_default(), out).len() <= pool.may_miss()
    })
}

/// The pool of a game already dealt, by its cards alone.
pub(super) fn of_dealt(kingdom: &[String], landscapes: &[String]) -> Pool {
    let names = kingdom.iter().chain(landscapes);
    let cards: Vec<Card> = names.filter_map(|n| Card::from_name(n)).collect();
    match cards.is_empty() {
        true => Pool::Wide,
        false => of(&cards, None, &BTreeSet::new()).unwrap_or_default(),
    }
}

/// The pool of the game a table's rules deal to players who are never dealt `out`, or the
/// expansions that keep it out of the widest.
pub(super) fn of_table(spec: &TableSpec, out: &BTreeSet<String>) -> Result<Pool, Vec<String>> {
    let sets =
        |names: &[String]| -> Vec<Set> { names.iter().filter_map(|s| hub::set(s).ok()).collect() };
    let mut cards: Vec<Card> = (spec.kingdom.iter().chain(&spec.landscapes))
        .filter_map(|n| Card::from_name(n))
        .collect();
    if let Some(Ok(featured)) = spec.featured.as_ref().map(hub::featured_pool) {
        cards.extend(featured.cards);
    }
    // One pile of each stands for the set.
    cards.extend(
        sets(&spec.from_sets)
            .into_iter()
            .flat_map(|s| piles(s).take(1)),
    );
    let whole = spec.kingdom.len() >= dominion_engine::KINGDOM_PILES
        && (spec.slots.as_ref()).is_some_and(|slots| slots.len() <= spec.landscapes.len());
    let from = sets(&spec.sets);
    of(&cards, (!whole).then_some(&from), out).ok_or_else(|| {
        (missing(Pool::Wide, &from, out).iter())
            .map(|s| s.name().to_string())
            .collect()
    })
}

/// The pools as they are now: games are sorted again when this changes.
pub(super) fn definition() -> String {
    let pools = Pool::ALL.map(|p| format!("{p}={}-{}", p.sets().join("+"), p.may_miss()));
    pools.join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What someone who plays only `sets` is never dealt.
    fn all_but(sets: &[Set]) -> BTreeSet<String> {
        (Card::ALL.iter())
            .filter(|c| !sets.contains(&c.set()))
            .map(|c| c.name().to_string())
            .collect()
    }

    fn cards(names: &[&str]) -> Vec<Card> {
        names.iter().map(|n| Card::from_name(n).unwrap()).collect()
    }

    fn six() -> Vec<Set> {
        sets_of(Pool::BasePlusFive).into_iter().collect()
    }

    #[test]
    fn a_random_deal_is_in_the_smallest_pool_it_covers() {
        let none = BTreeSet::new();
        let expansions: Vec<Set> = expansions().collect();
        let deal = |sets: &[Set]| of(&[], Some(sets), &none);
        assert_eq!(deal(&[]), Some(Pool::Wide));
        assert_eq!(deal(&expansions[3..]), Some(Pool::Wide));
        assert_eq!(deal(&expansions[4..]), None);
        assert_eq!(deal(&six()), Some(Pool::BasePlusFive));
        assert_eq!(deal(&six()[1..]), None);
        assert_eq!(deal(&[Set::Base]), Some(Pool::Base));
        assert_eq!(deal(&[Set::Base, Set::Promos]), None);
    }

    #[test]
    fn players_lists_decide_the_pool_as_the_sets_do() {
        let with = |sets: &[Set]| of(&[], Some(&[]), &all_but(sets));
        assert_eq!(with(&six()), Some(Pool::BasePlusFive));
        assert_eq!(with(&[Set::Base]), Some(Pool::Base));
        assert_eq!(with(&[Set::Base, Set::Prosperity]), None);
        assert!(open_to(Pool::Base, &all_but(&six())));
        assert!(!open_to(Pool::Wide, &all_but(&six())));
    }

    #[test]
    fn a_set_is_played_with_three_quarters_of_its_piles() {
        let base: Vec<Card> = piles(Set::Base).collect();
        let without = |n: usize| base[..n].iter().map(|c| c.name().to_string()).collect();
        let most = base.len() / 4;
        assert!(open_to(Pool::Base, &without(most)));
        assert!(!open_to(Pool::Base, &without(most + 1)));
    }

    #[test]
    fn chosen_cards_are_in_the_smallest_pool_that_has_them_all() {
        let none = BTreeSet::new();
        let of = |names: &[&str]| super::of(&cards(names), None, &none);
        assert_eq!(of(&["Cellar", "Witch"]), Some(Pool::Base));
        assert_eq!(of(&["Bank", "City"]), Some(Pool::BasePlusFive));
        assert_eq!(of(&["Cellar", "Fleet"]), Some(Pool::BasePlusFive));
        assert_eq!(
            of(&["Cellar", "Witch", "Way of the Mouse"]),
            Some(Pool::Wide)
        );
        let base_only = all_but(&[Set::Base]);
        let wharf = super::of(&cards(&["Cellar", "Wharf"]), None, &base_only);
        assert_eq!(wharf, None);
    }
}
