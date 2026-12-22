//! Featured pools offered by name (`featured: {preset: ...}`, `GET /api/presets`).

use dominion_engine::{Card, FeaturedPool, Set};
use dominion_protocol::lobby::FeaturedPreset;

/// A named featured pool.
pub struct Preset {
    pub name: &'static str,
    pub about: &'static str,
    /// Sets whose implemented Kingdom piles and landscapes the pool holds.
    pub sets: &'static [Set],
    pub kingdom: u8,
    pub landscapes: u8,
}

pub const PRESETS: &[Preset] = &[Preset {
    name: "Arcana Preview",
    about: "3 Kingdom cards and a Project from Arcana's previewed cards, as dominion.games' \
            preview games deal them",
    sets: &[Set::Arcana],
    kingdom: 3,
    landscapes: 1,
}];

impl Preset {
    /// The preset named `name`, ignoring case.
    pub fn find(name: &str) -> Option<&'static Preset> {
        PRESETS
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
    }

    /// Its cards, as this build implements them.
    pub fn cards(&self) -> Vec<Card> {
        self.sets
            .iter()
            .flat_map(|&set| FeaturedPool::of_set(set))
            .collect()
    }

    pub fn info(&self) -> FeaturedPreset {
        FeaturedPreset {
            name: self.name.to_string(),
            about: self.about.to_string(),
            cards: self.cards().iter().map(|c| c.name().to_string()).collect(),
            kingdom: self.kingdom,
            landscapes: self.landscapes,
        }
    }
}

/// Every preset, for the client.
pub fn presets() -> Vec<FeaturedPreset> {
    PRESETS.iter().map(Preset::info).collect()
}
