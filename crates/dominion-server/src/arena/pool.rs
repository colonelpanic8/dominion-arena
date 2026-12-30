//! Which card pool a game is in, and so the leaderboard it counts on: the smallest that has
//! every card it could be dealt, if its players play enough of that pool.

use super::db::Standing;
use crate::hub;
use dominion_engine::{Card, Set};
use dominion_protocol::lobby::{CardCount, Pool, PoolCatalog, PoolEdit, TableSpec};
use std::collections::{BTreeSet, HashMap};

/// An account's standings by pool (its slug).
pub(super) type Standings = HashMap<String, Standing>;

pub(super) fn standing(standings: &Standings, pool: Pool) -> Standing {
    standings.get(&pool.slug()).copied().unwrap_or_default()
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

/// Compiled once when the server loads or an admin saves the catalog.
#[derive(Debug)]
pub(super) struct Pools {
    pub catalog: PoolCatalog,
    pub active: Vec<(Pool, BTreeSet<Set>)>,
}

impl Default for Pools {
    fn default() -> Self {
        Self::compile(PoolCatalog::default()).expect("built-in pools")
    }
}

impl Pools {
    pub fn load(settings: &super::Settings) -> std::io::Result<Self> {
        let saved = settings
            .pools_file
            .as_deref()
            .map(super::files::load)
            .transpose()?
            .flatten();
        Self::compile(saved.unwrap_or_default()).map_err(std::io::Error::other)
    }

    fn compile(mut catalog: PoolCatalog) -> super::Result<Self> {
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut active = Vec::new();
        for p in &mut catalog.pools {
            p.name = p.name.trim().to_string();
            if p.name.is_empty()
                || p.name.chars().count() > 48
                || p.name.chars().any(char::is_control)
            {
                return super::bad("use a leaderboard name of 1 to 48 characters on one line");
            }
            if !ids.insert(p.id) || !names.insert(p.name.to_lowercase()) {
                return super::bad("leaderboard names and IDs must be unique");
            }
            let sets: BTreeSet<Set> = if p.id == Pool::Wide {
                if p.retired || !p.sets.is_empty() || p.may_miss >= expansions().count() {
                    return super::bad(
                        "Wide must stay active, include all sets and require at least one expansion",
                    );
                }
                hub::dealable_sets().into_iter().collect()
            } else {
                if p.sets.is_empty() || p.may_miss != 0 {
                    return super::bad("choose at least one expansion for an exact pool");
                }
                let selected = p
                    .sets
                    .iter()
                    .map(|s| hub::set(s))
                    .collect::<Result<BTreeSet<_>, _>>()?;
                if selected.iter().flat_map(|&s| piles(s)).count() < dominion_engine::KINGDOM_PILES
                {
                    return super::bad("a pool needs at least ten Kingdom piles");
                }
                p.sets = selected.iter().map(|s| s.name().to_string()).collect();
                selected
            };
            if !p.retired {
                if active.iter().any(|(_, other)| *other == sets) {
                    return super::bad("another active leaderboard already uses these expansions");
                }
                active.push((p.id, sets));
            }
        }
        if !Pool::ALL.iter().all(|p| ids.contains(p)) {
            return super::bad("keep all built-in IDs, marking unused pools retired");
        }
        active.sort_by_key(|(id, sets)| (std::cmp::Reverse(sets.len()), *id));
        catalog.pools.sort_by_key(|p| {
            (
                p.retired,
                p.id != Pool::Wide,
                std::cmp::Reverse(p.sets.len()),
                p.id,
            )
        });
        Ok(Self { catalog, active })
    }

    fn missing_wide(&self, sets: &[Set], out: &BTreeSet<String>) -> Vec<Set> {
        expansions()
            .filter(|s| !(sets.is_empty() || sets.contains(s)) || !plays(*s, out))
            .collect()
    }

    fn covers(
        &self,
        pool: Pool,
        required: &BTreeSet<Set>,
        sets: &[Set],
        out: &BTreeSet<String>,
    ) -> bool {
        if pool == Pool::Wide {
            return self.missing_wide(sets, out).len() <= self.catalog.get(pool).unwrap().may_miss;
        }
        required.iter().all(|&s| {
            (sets.is_empty() || sets.contains(&s))
                && (out.is_empty() || count(s, out) == count(s, &BTreeSet::new()))
        })
    }

    pub fn open_to(&self, pool: Pool, out: &BTreeSet<String>) -> bool {
        self.active
            .iter()
            .any(|(id, sets)| *id == pool && self.covers(pool, sets, &[], out))
    }

    /// A random deal counts for the pool it was drawn from, even if the ten piles
    /// happen to come from a smaller one.
    pub fn of(&self, cards: &[Card], sets: Option<&[Set]>, out: &BTreeSet<String>) -> Option<Pool> {
        let mut from: BTreeSet<Set> = cards.iter().map(|c| c.set()).collect();
        if let Some(sets) = sets {
            from.extend(Set::ALL.iter().filter(|s| {
                (sets.is_empty() || sets.contains(s))
                    && Card::in_set(**s).any(|c| {
                        (c.def().kingdom || c.kind().is_landscape())
                            && !c.def().unimplemented
                            && !c.def().removed
                            && !out.contains(c.name())
                    })
            }));
        }
        self.active.iter().rev().find_map(|(id, required)| {
            (from.is_subset(required) && self.covers(*id, required, sets.unwrap_or_default(), out))
                .then_some(*id)
        })
    }

    fn selected(&self, sets: &[Set]) -> Option<Pool> {
        let selected: BTreeSet<_> = sets.iter().copied().collect();
        self.active
            .iter()
            .find(|(_, s)| *s == selected)
            .map(|(id, _)| *id)
    }

    pub fn random_pool(&self, sets: &[Set], out: &BTreeSet<String>) -> Option<Pool> {
        if sets.is_empty() {
            return self.of(&[], Some(&[]), out);
        }
        self.selected(sets).filter(|&id| self.open_to(id, out))
    }

    /// Resolve the actual deal before validating it. An explicit board cannot be
    /// narrowed with a second list of sets or silently reassigned to another board.
    fn resolve(&self, pool: Pool, sets: &mut Vec<String>) -> super::Result<()> {
        let Some(def) = self.catalog.active().find(|p| p.id == pool) else {
            return super::bad("choose an active leaderboard pool");
        };
        if !sets.is_empty() {
            let parsed = sets
                .iter()
                .map(|s| hub::set(s))
                .collect::<Result<Vec<_>, _>>()?;
            if self.selected(&parsed) != Some(pool) {
                return super::bad("the sets must match the selected leaderboard pool");
            }
        }
        sets.clone_from(&def.sets);
        Ok(())
    }

    fn check_cards<'a>(
        &self,
        id: Pool,
        names: impl Iterator<Item = &'a String>,
        featured: Option<&dominion_protocol::lobby::FeaturedPool>,
        from: &[String],
    ) -> super::Result<()> {
        let Some((_, sets)) = self.active.iter().find(|(p, _)| *p == id) else {
            return super::bad("choose an active leaderboard pool");
        };
        let featured = featured.map(hub::featured_pool).transpose()?;
        let cards = names
            .filter_map(|n| Card::from_name(n))
            .chain(featured.iter().flat_map(|p| p.cards.iter().copied()));
        for card in cards {
            if !sets.contains(&card.set()) || card.def().removed {
                return super::bad(format!(
                    "{} is outside the selected leaderboard pool",
                    card.name()
                ));
            }
        }
        for name in from {
            if !sets.contains(&hub::set(name)?) {
                return super::bad(format!("{name} is outside the selected leaderboard pool"));
            }
        }
        Ok(())
    }

    pub fn prepare_table(&self, spec: &mut TableSpec, admin: bool) -> super::Result<()> {
        if spec.rated && !admin && !Self::random_table(spec) {
            return Err(custom_rated());
        }
        if let Some(id) = spec.pool {
            self.resolve(id, &mut spec.sets)?;
            self.check_cards(
                id,
                spec.kingdom.iter().chain(&spec.landscapes),
                spec.featured.as_ref(),
                &spec.from_sets,
            )?;
            if !spec.removed_from.is_empty() {
                return super::bad("removed cards are outside the selected leaderboard pool");
            }
        } else if spec.rated && !admin && !spec.sets.is_empty() {
            let sets = spec
                .sets
                .iter()
                .map(|s| hub::set(s))
                .collect::<Result<Vec<_>, _>>()?;
            if self.selected(&sets).is_none() {
                return super::bad("choose a leaderboard pool or play unrated");
            }
        }
        Ok(())
    }

    pub fn prepare_game(&self, req: &mut hub::NewGame, admin: bool) -> super::Result<Vec<Set>> {
        if req.rated == Some(true) && !admin && !Self::random_game(req) {
            return Err(custom_rated());
        }
        if let Some(id) = req.pool {
            self.resolve(id, &mut req.sets)?;
            self.check_cards(
                id,
                req.kingdom.iter().chain(&req.landscapes),
                req.featured.as_ref(),
                &[],
            )?;
        }
        let sets = req
            .sets
            .iter()
            .map(|s| hub::set(s))
            .collect::<Result<Vec<_>, _>>()?;
        if req.rated == Some(true) && !admin && !sets.is_empty() && self.selected(&sets).is_none() {
            return super::bad("choose a leaderboard pool or play unrated");
        }
        Ok(sets)
    }

    fn random_game(req: &hub::NewGame) -> bool {
        req.seed.is_none()
            && req.kingdom.is_empty()
            && req.landscapes.is_empty()
            && req.featured.is_none()
            && req.setup.is_empty()
            && req.opening.is_none()
            && req.colonies.is_none()
            && req.shelters.is_none()
    }

    fn random_table(spec: &TableSpec) -> bool {
        spec.kingdom.is_empty()
            && spec.from_sets.is_empty()
            && spec.removed_from.is_empty()
            && spec.landscapes.is_empty()
            && spec.featured.is_none()
            && spec.colonies.is_none()
            && spec.shelters.is_none()
            && spec.slots.as_ref().is_none_or(|slots| {
                slots
                    .iter()
                    .map(|s| hub::landscape_slot(s).ok())
                    .eq(dominion_engine::DEFAULT_SLOTS.map(Some))
            })
    }

    /// The pool of the game a table's rules deal to players who are never dealt `out`, or the
    /// expansions that keep it out of the widest.
    pub(super) fn of_table(
        &self,
        spec: &TableSpec,
        out: &BTreeSet<String>,
        admin: bool,
    ) -> Result<Pool, Vec<String>> {
        let sets = |names: &[String]| -> Vec<Set> {
            names.iter().filter_map(|s| hub::set(s).ok()).collect()
        };
        let from = sets(&spec.sets);
        let missing = || {
            self.missing_wide(&from, out)
                .iter()
                .map(|s| s.name().to_string())
                .collect()
        };
        if !admin && !Self::random_table(spec) {
            return Err(vec![]);
        }
        if let Some(id) = spec.pool {
            return self
                .catalog
                .active()
                .find(|p| p.id == id && p.sets == spec.sets)
                .filter(|_| self.open_to(id, out))
                .map(|_| id)
                .ok_or_else(missing);
        }
        if Self::random_table(spec) {
            return self.random_pool(&from, out).ok_or_else(missing);
        }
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
        let pool = self.of(&cards, (!whole).then_some(&from), out);
        pool.ok_or_else(missing)
    }
}

fn custom_rated() -> super::Error {
    super::Error::Forbidden("only admins can choose cards or setup for rated games. Choose a random deal from a leaderboard pool or play unrated".into())
}

impl super::Arena {
    pub fn card_pools(&self) -> PoolCatalog {
        hub::lock(&self.state).pools.catalog.clone()
    }

    pub fn edit_pool(&self, ident: &super::Ident, change: PoolEdit) -> super::Result<PoolCatalog> {
        if ident.agent || !self.is_admin(&self.user(&ident.user)?) {
            return Err(super::Error::Forbidden(
                "only admins can manage card pools".into(),
            ));
        }
        let mut state = hub::lock(&self.state);
        if change.previous != state.pools.catalog {
            return super::conflict("the pools changed. Reload the editor and try again");
        }
        let mut next = change.previous;
        let id = change.pool.id;
        if let Some(existing) = next.pools.iter_mut().find(|p| p.id == id) {
            *existing = change.pool;
        } else if id == next.next_id() && !change.pool.retired {
            next.pools.push(change.pool);
        } else {
            return super::bad("invalid ID for a new pool");
        }
        let next = std::sync::Arc::new(Pools::compile(next)?);
        if let Some(path) = &self.settings.pools_file {
            super::files::save(path, &next.catalog)
                .map_err(|e| super::Error::Storage(format!("saving card pools: {e}")))?;
        }
        if next.active != state.pools.active
            || next.catalog.get(Pool::Wide).unwrap().may_miss
                != state.pools.catalog.get(Pool::Wide).unwrap().may_miss
        {
            state.update_searches(id, &next);
            for table in state.tables.values_mut() {
                table.pool_changed(id);
            }
        }
        let catalog = next.catalog.clone();
        state.pools = next;
        drop(state);
        self.bump();
        Ok(catalog)
    }
}

/// The pool of a game already dealt, by its cards alone.
pub(super) fn of_dealt(kingdom: &[String], landscapes: &[String]) -> Pool {
    let names = kingdom.iter().chain(landscapes);
    let cards: Vec<Card> = names.filter_map(|n| Card::from_name(n)).collect();
    match cards.is_empty() {
        true => Pool::Wide,
        false => Pools::default()
            .of(&cards, None, &BTreeSet::new())
            .unwrap_or_default(),
    }
}

/// Legacy migration fingerprint. Live edits never reclassify finished games.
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
        Pool::BasePlusFive
            .sets()
            .iter()
            .map(|s| hub::set(s).unwrap())
            .collect()
    }

    #[test]
    fn a_random_deal_is_in_the_smallest_pool_it_covers() {
        let none = BTreeSet::new();
        let expansions: Vec<Set> = expansions().collect();
        let deal = |sets: &[Set]| Pools::default().of(&[], Some(sets), &none);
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
        let with = |sets: &[Set]| Pools::default().of(&[], Some(&[]), &all_but(sets));
        assert_eq!(with(&six()), Some(Pool::BasePlusFive));
        assert_eq!(with(&[Set::Base]), Some(Pool::Base));
        assert_eq!(with(&[Set::Base, Set::Prosperity]), None);
        assert!(Pools::default().open_to(Pool::Base, &all_but(&six())));
        assert!(!Pools::default().open_to(Pool::Wide, &all_but(&six())));
    }

    #[test]
    fn a_set_is_played_with_three_quarters_of_its_piles() {
        let base: Vec<Card> = piles(Set::Base).collect();
        let without = |n: usize| base[..n].iter().map(|c| c.name().to_string()).collect();
        let most = base.len() / 4;
        assert!(plays(Set::Base, &without(most)));
        assert!(!plays(Set::Base, &without(most + 1)));
        assert!(!Pools::default().open_to(Pool::Base, &without(1)));
        assert!(!Pools::default().open_to(Pool::Base, &without(most + 1)));
    }

    #[test]
    fn chosen_cards_are_in_the_smallest_pool_that_has_them_all() {
        let none = BTreeSet::new();
        let of = |names: &[&str]| Pools::default().of(&cards(names), None, &none);
        assert_eq!(of(&["Cellar", "Witch"]), Some(Pool::Base));
        assert_eq!(of(&["Bank", "City"]), Some(Pool::BasePlusFive));
        assert_eq!(of(&["Cellar", "Fleet"]), Some(Pool::BasePlusFive));
        assert_eq!(
            of(&["Cellar", "Witch", "Way of the Mouse"]),
            Some(Pool::Wide)
        );
        let base_only = all_but(&[Set::Base]);
        let wharf = Pools::default().of(&cards(&["Cellar", "Wharf"]), None, &base_only);
        assert_eq!(wharf, None);
    }
}
