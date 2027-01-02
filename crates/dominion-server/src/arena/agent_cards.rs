//! The cards the server's agents don't play. An admin sets them, by card or by set, and
//! they are kept in `agent_cards_file`; the games an agent is seated in leave them out.

use super::accounts::{listable, unlisted};
use super::{Arena, Error, Ident, Login, Result, Settings, User, conflict};
use crate::hub::lock;
use dominion_engine::{Card, GameConfig, Kind, Types};
use dominion_protocol::lobby::AgentCards;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

/// What `agent_cards_file` holds.
#[derive(Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Excluded {
    /// By the agent's name, the cards and sets it doesn't play.
    #[serde(default)]
    excluded: BTreeMap<String, Vec<String>>,
}

impl Excluded {
    pub(super) fn load(settings: &Settings) -> std::io::Result<Self> {
        let kept = match &settings.agent_cards_file {
            Some(path) => super::files::load(path)?,
            None => None,
        };
        let kept = kept.unwrap_or_else(|| Self {
            excluded: settings.agent_excluded_cards.clone(),
        });
        for (agent, names) in &kept.excluded {
            for name in names {
                named(name).map_err(|e| {
                    std::io::Error::other(format!("the cards {agent} doesn't play: {e}"))
                })?;
            }
        }
        Ok(kept)
    }

    fn of(&self, agent: &str) -> &[String] {
        let key = agent.trim().to_lowercase();
        (self.excluded.iter())
            .find(|(name, _)| name.trim().to_lowercase() == key)
            .map_or(&[], |(_, names)| names)
    }
}

/// Kingdom piles that bring a landscape into the game, whichever the lists allow.
struct Bringers {
    piles: Vec<Card>,
    landscapes: Vec<Card>,
    /// The landscape, with its article.
    a: &'static str,
}

/// An Omen's pile brings a Prophecy, and a Liaison's an Ally.
static BRINGERS: LazyLock<[Bringers; 2]> = LazyLock::new(|| {
    let bringers = |types: Types, kind: Kind, a| Bringers {
        piles: Card::kingdom_cards()
            .filter(|&k| {
                let mut all = Card::ALL.iter();
                all.any(|c| (*c == k || c.def().pile == Some(k)) && c.is(types))
            })
            .collect(),
        landscapes: (Card::ALL.iter().copied())
            .filter(|c| c.kind() == kind)
            .collect(),
        a,
    };
    [
        bringers(Types::OMEN, Kind::Prophecy, "a Prophecy"),
        bringers(Types::LIAISON, Kind::Ally, "an Ally"),
    ]
});

/// `out`, what a deal leaves out, with the Omens when it has every Prophecy, and the
/// Liaisons when it has every Ally: the game would get one that is left out.
pub(super) fn with_bringers(mut out: BTreeSet<String>) -> BTreeSet<String> {
    for b in BRINGERS.iter() {
        if b.landscapes.iter().all(|c| out.contains(c.name())) {
            out.extend(b.piles.iter().map(|c| c.name().to_string()));
        }
    }
    out
}

/// Keeps `cards`, which the deal left out for the game's players, from being added to it at
/// random later: by setup (the Bane, the Black Market deck, the Ally or Prophecy, ...) or
/// by Divine Wind.
pub(super) fn leave_out(config: &mut GameConfig, cards: &BTreeSet<String>) {
    let mut excluded: BTreeSet<Card> = std::mem::take(&mut config.excluded).into_iter().collect();
    excluded.extend(cards.iter().filter_map(|name| Card::from_name(name)));
    config.excluded = excluded.into_iter().collect();
}

/// The card or set called `name`, as it is printed, and the cards that stands for.
fn named(name: &str) -> Result<(&'static str, Vec<Card>)> {
    if let Some(card) = Card::from_name(name).filter(listable) {
        return Ok((card.name(), vec![card]));
    }
    let set = crate::hub::set(name).map_err(|_| {
        Error::BadRequest(format!("{name:?} is not a Kingdom pile, landscape or set"))
    })?;
    Ok((set.name(), Card::in_set(set).filter(listable).collect()))
}

impl Arena {
    /// The cards and sets the server's agent `name` doesn't play.
    pub(super) fn agent_excluded(&self, name: &str) -> Vec<String> {
        lock(&self.agent_cards).of(name).to_vec()
    }

    /// The Kingdom piles and landscapes `user` doesn't play, if it is one of the server's
    /// agents.
    pub(super) fn agent_excluded_cards(&self, user: &User) -> Vec<Card> {
        if !matches!(user.login, Login::House) {
            return vec![];
        }
        (self.agent_excluded(&user.name).iter())
            .filter_map(|name| named(name).ok())
            .flat_map(|(_, cards)| cards)
            .collect()
    }

    /// Every Kingdom pile and landscape `user` can't play: those a server's agent excludes,
    /// and those an Allowed list leaves out.
    pub(super) fn unplayable(&self, user: &User) -> BTreeSet<String> {
        let mut out = unlisted(user);
        let excluded = self.agent_excluded_cards(user);
        out.extend(excluded.iter().map(|c| c.name().to_string()));
        out
    }

    /// Refuses a game with cards `players` (the server's agents and connected bots) can't
    /// play, or that would get one, and keeps those from being added to it later. `config`
    /// excludes what the other players' lists leave out already.
    pub(super) fn hold_to_players<'a>(
        &self,
        players: impl IntoIterator<Item = &'a str>,
        config: &mut GameConfig,
    ) -> Result<()> {
        let mut all: BTreeSet<String> = BTreeSet::new();
        for id in players {
            let user = self.user(id)?;
            let unplayable = self.unplayable(&user);
            if unplayable.is_empty() {
                continue;
            }
            let out = |c: &Card| {
                let home = c.def().pile.unwrap_or(*c);
                unplayable.contains(c.name()) || unplayable.contains(home.name())
            };
            let outside: Vec<&str> = (config.kingdom.iter())
                .chain(&config.landscapes)
                .chain(config.setup_choices.values().flatten())
                .filter(|c| out(c))
                .map(|c| c.name())
                .collect();
            if !outside.is_empty() {
                return conflict(format!("{} doesn't play {}", user.name, outside.join(", ")));
            }
            if let Some(featured) = &config.featured
                && !featured.cards.is_empty()
                && featured.cards.iter().all(out)
            {
                return conflict(format!(
                    "{} plays none of the cards the kingdom features",
                    user.name
                ));
            }
            leave_out(config, &unplayable);
            all.extend(unplayable);
        }
        for b in BRINGERS.iter() {
            let bringer = (config.kingdom.iter())
                .chain(config.setup_choices.values().flatten())
                .find(|c| b.piles.contains(c));
            if let Some(bringer) = bringer
                && !config.landscapes.iter().any(|c| b.landscapes.contains(c))
                && b.landscapes.iter().any(|c| all.contains(c.name()))
                && b.landscapes.iter().all(|c| config.excluded.contains(c))
            {
                return conflict(format!(
                    "{} needs {}, and the cards the players play include none",
                    bringer.name(),
                    b.a
                ));
            }
        }
        Ok(())
    }

    /// Replaces the cards one of the server's agents doesn't play. The list as kept.
    pub fn set_agent_cards(&self, ident: &Ident, change: &AgentCards) -> Result<AgentCards> {
        if ident.agent || !self.is_admin(&self.user(&ident.user)?) {
            return Err(Error::Forbidden(
                "only admins can change the cards an agent plays".into(),
            ));
        }
        let agent = self.house_agent_name(&change.agent)?;
        let mut excluded: Vec<String> = vec![];
        for name in &change.excluded {
            let (name, _) = named(name)?;
            if !excluded.iter().any(|n| n == name) {
                excluded.push(name.into());
            }
        }
        {
            let mut current = lock(&self.agent_cards);
            let mut next = current.clone();
            let key = agent.to_lowercase();
            (next.excluded).retain(|name, _| name.trim().to_lowercase() != key);
            if !excluded.is_empty() {
                next.excluded.insert(agent.clone(), excluded.clone());
            }
            if let Some(path) = &self.settings.agent_cards_file {
                super::files::save(path, &next)
                    .map_err(|e| Error::Storage(format!("saving agents' cards: {e}")))?;
            }
            *current = next;
        }
        self.bump();
        Ok(AgentCards { agent, excluded })
    }
}
