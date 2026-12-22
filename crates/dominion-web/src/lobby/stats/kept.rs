//! Stats already fetched while the page is open, shown at once when their filters or
//! player come back and replaced by the answer to the new request.

use dominion_protocol::stats::{CardStat, GlobalStats, PlayerStats, StatsQuery};
use std::cell::RefCell;
use std::rc::Rc;

const LIMIT: usize = 16;

thread_local! {
    pub(super) static SUMMARIES: Kept<StatsQuery, GlobalStats> = const { Kept::new() };
    pub(super) static CARDS: Kept<StatsQuery, Vec<CardStat>> = const { Kept::new() };
    pub(super) static PLAYERS: Kept<(String, StatsQuery), PlayerStats> = const { Kept::new() };
}

/// The answers fetched last, newest first.
pub(super) struct Kept<K, V>(RefCell<Vec<(K, Rc<V>)>>);

impl<K: PartialEq, V> Kept<K, V> {
    const fn new() -> Self {
        Kept(RefCell::new(Vec::new()))
    }

    pub(super) fn get(&self, key: &K) -> Option<Rc<V>> {
        let kept = self.0.borrow();
        (kept.iter())
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    pub(super) fn put(&self, key: K, value: V) -> Rc<V> {
        let value = Rc::new(value);
        let mut kept = self.0.borrow_mut();
        kept.retain(|(k, _)| *k != key);
        kept.insert(0, (key, value.clone()));
        kept.truncate(LIMIT);
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_answers_replace_the_oldest() {
        let kept = Kept::new();
        for i in 0..LIMIT {
            kept.put(i, "first");
        }
        kept.put(0, "second");
        kept.put(LIMIT, "first");
        assert_eq!(kept.get(&0).as_deref(), Some(&"second"));
        assert_eq!(kept.get(&1), None);
        assert_eq!(kept.0.borrow().len(), LIMIT);
    }
}
