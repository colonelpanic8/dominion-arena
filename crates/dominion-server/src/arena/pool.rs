//! Which ladder (leaderboard) a game counts on, decided from the cards it could have been dealt
//! when it is made and kept with it: General when they cover all but a few expansions,
//! else Limited.

use dominion_engine::{Card, KINGDOM_PILES, Set};
use dominion_protocol::lobby::{GamePool, Ladder};
use std::collections::{BTreeSet, HashMap};

/// The most expansions a game on the General ladder may leave out.
pub(super) const MAY_MISS: usize = 3;
/// A kingdom of no more sets than this is Limited however it came about: ten piles dealt
/// from every set practically never are.
const NARROW: usize = 3;
/// How many games show what an account without a kept pool was dealt from.
const TELLING: usize = 10;

/// Promos are no expansion, and Arcana isn't out yet.
fn counted(set: Set) -> bool {
    !matches!(set, Set::Promos | Set::Arcana)
}

fn piles(set: Set) -> impl Iterator<Item = Card> {
    Card::in_set(set).filter(|c| {
        let def = c.def();
        def.kingdom && !def.removed && !def.unimplemented
    })
}

fn sets_of(kingdom: &[Card]) -> BTreeSet<Set> {
    kingdom.iter().map(|c| c.set()).collect()
}

fn narrow(kingdom: &[Card]) -> bool {
    !kingdom.is_empty() && sets_of(kingdom).len() <= NARROW
}

/// The pool of a game with `kingdom`, `named` of whose piles were asked for, the rest dealt
/// from `sets` (empty: every set) but `out`, which its players don't play or have banned.
/// An expansion is in it when three quarters of its Kingdom piles are.
pub(super) fn of(sets: &[Set], out: &BTreeSet<String>, named: usize, kingdom: &[Card]) -> GamePool {
    let dealt = |set: Set| sets.is_empty() || named >= KINGDOM_PILES || sets.contains(&set);
    let plays = |set: Set| {
        let (mut all, mut left) = (0, 0);
        for c in piles(set) {
            all += 1;
            left += usize::from(!out.contains(c.name()));
        }
        4 * left >= 3 * all
    };
    let missing: Vec<Set> = (Set::ALL.iter().copied())
        .filter(|&s| counted(s) && !(dealt(s) && plays(s)))
        .collect();
    let limited = missing.len() > MAY_MISS || narrow(kingdom);
    GamePool {
        ladder: if limited {
            Ladder::Limited
        } else {
            Ladder::General
        },
        missing: missing.iter().map(|s| s.name().to_string()).collect(),
    }
}

/// The ladders of games that kept no pool, each given as its kingdom and the accounts that
/// played it. Their kingdoms are all there is to tell by: a narrow one is Limited, and so
/// are an account's others when enough of them together never left a limited pool.
pub(super) fn of_past(games: &[(Vec<Card>, &[String])]) -> Vec<Ladder> {
    let mut seen: HashMap<&str, (usize, BTreeSet<Set>)> = HashMap::new();
    for (kingdom, users) in games.iter().filter(|(k, _)| !narrow(k)) {
        for user in *users {
            let (n, sets) = seen.entry(user).or_default();
            *n += 1;
            sets.extend(sets_of(kingdom).into_iter().filter(|&s| counted(s)));
        }
    }
    let expansions = Set::ALL.iter().filter(|&&s| counted(s)).count();
    let limited = |user: &String| {
        (seen.get(user.as_str()))
            .is_some_and(|(n, sets)| *n >= TELLING && sets.len() + MAY_MISS < expansions)
    };
    (games.iter())
        .map(
            |(kingdom, users)| match narrow(kingdom) || users.iter().any(limited) {
                true => Ladder::Limited,
                false => Ladder::General,
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_but(n: usize) -> Vec<Set> {
        let left: Vec<Set> = (Set::ALL.iter().copied())
            .filter(|&s| counted(s))
            .take(n)
            .collect();
        (Set::ALL.iter().copied())
            .filter(|s| !left.contains(s))
            .collect()
    }

    fn cards(names: &[&str]) -> Vec<Card> {
        names.iter().map(|n| Card::from_name(n).unwrap()).collect()
    }

    /// Ten piles, each of another set.
    fn wide() -> Vec<Card> {
        (Set::ALL.iter().filter(|&&s| counted(s)).take(10))
            .map(|&s| piles(s).next().unwrap())
            .collect()
    }

    #[test]
    fn a_general_game_leaves_out_at_most_three_expansions() {
        let ladder = |sets: &[Set]| of(sets, &BTreeSet::new(), 0, &wide()).ladder;
        assert_eq!(ladder(&[]), Ladder::General);
        assert_eq!(ladder(&all_but(3)), Ladder::General);
        assert_eq!(ladder(&all_but(4)), Ladder::Limited);
        assert_eq!(ladder(&[Set::Base]), Ladder::Limited);
        let no_previews: Vec<Set> = all_but(3).into_iter().filter(|&s| counted(s)).collect();
        assert_eq!(
            ladder(&no_previews),
            Ladder::General,
            "promos and Arcana don't count"
        );
    }

    #[test]
    fn a_card_list_leaves_out_an_expansion_it_has_under_three_quarters_of() {
        let out = |keep: fn(usize) -> usize| -> BTreeSet<String> {
            (Set::ALL.iter().filter(|&&s| counted(s)).take(4))
                .flat_map(|&s| {
                    let all: Vec<Card> = piles(s).collect();
                    all[keep(all.len())..].to_vec()
                })
                .map(|c| c.name().to_string())
                .collect()
        };
        let enough = of(&[], &out(|n| (3 * n).div_ceil(4)), 0, &wide());
        assert_eq!((enough.ladder, enough.missing.len()), (Ladder::General, 0));
        let less = of(&[], &out(|n| (3 * n).div_ceil(4) - 1), 0, &wide());
        assert_eq!((less.ladder, less.missing.len()), (Ladder::Limited, 4));
    }

    #[test]
    fn a_named_kingdom_is_limited_when_narrow_or_when_a_player_is() {
        let none = BTreeSet::new();
        assert_eq!(of(&[Set::Base], &none, 10, &wide()).ladder, Ladder::General);
        let base = cards(&[
            "Cellar", "Chapel", "Moat", "Village", "Smithy", "Market", "Witch", "Mine", "Militia",
            "Library",
        ]);
        assert_eq!(of(&[], &none, 10, &base).ladder, Ladder::Limited);
        let out = (Set::ALL.iter().filter(|&&s| s != Set::Base))
            .flat_map(|&s| piles(s))
            .map(|c| c.name().to_string())
            .collect();
        assert_eq!(of(&[], &out, 10, &wide()).ladder, Ladder::Limited);
    }

    #[test]
    fn past_games_are_told_by_their_kingdoms() {
        let of_sets = |sets: &[Set], n: usize| -> Vec<Card> {
            (0..10)
                .map(|i| piles(sets[(i + n) % sets.len()]).nth(n).unwrap())
                .collect()
        };
        let every: Vec<Set> = Set::ALL.iter().copied().filter(|&s| counted(s)).collect();
        let few = &every[..6];
        let (small, both, big) = (["s".to_string()], ["s".into(), "b".into()], ["b".into()]);
        let mut games: Vec<(Vec<Card>, &[String])> = vec![];
        for n in 0..9 {
            games.push((of_sets(few, n), &small));
            games.push((of_sets(&every, n), &big));
        }
        games.push((of_sets(&[Set::Base], 0), &big));
        let ladders = of_past(&games);
        assert_eq!(ladders.last(), Some(&Ladder::Limited));
        assert!(
            ladders[..18].iter().all(|b| *b == Ladder::General),
            "too few to tell"
        );
        games.push((of_sets(few, 9), &both));
        let ladders = of_past(&games);
        assert!((0..18).all(|i| (ladders[i] == Ladder::Limited) == (i % 2 == 0)));
        assert_eq!(ladders.last(), Some(&Ladder::Limited));
    }
}
