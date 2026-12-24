//! The kingdoms coaches choose: checked against the series' settings by setting a game up
//! with them, and shown to both sides as they will be played.

use crate::hub::{self, NewGame, engine};
use dominion_agent::Table;
use dominion_engine::{Card, GameConfig, Kind, Set};
use dominion_protocol::api::DealRequest;
use dominion_protocol::series::{Pick, SeriesSettings};
use dominion_protocol::view::{AgentView, SetupRole};
use std::collections::BTreeMap;
use std::fmt::Write;

/// Landscapes a kingdom may have, an Ally or a Prophecy aside.
const MAX_LANDSCAPES: usize = 2;
/// The longest brief a coach gives its player, in bytes.
pub(super) const MAX_BRIEF: usize = 16 * 1024;
const MAX_REASON: usize = 2000;

/// The sets the series' kingdoms are chosen from.
pub(super) fn sets(settings: &SeriesSettings) -> Result<Vec<Set>, String> {
    if settings.sets.is_empty() {
        return Ok(hub::dealable_sets());
    }
    (settings.sets.iter())
        .map(|name| hub::set(name).map_err(|e| e.to_string()))
        .collect()
}

/// Whether coaches may choose `card` as a pile or a landscape.
pub(super) fn offered(card: Card, sets: &[Set]) -> bool {
    let def = card.def();
    let kind = matches!(
        card.kind(),
        Kind::Event
            | Kind::Landmark
            | Kind::Project
            | Kind::Way
            | Kind::Trait
            | Kind::Ally
            | Kind::Prophecy
    );
    (def.kingdom || kind) && !def.removed && !def.unimplemented && sets.contains(&def.set)
}

fn has_type(kingdom: &[Card], name: &str) -> bool {
    let typed = |c: &Card| c.def().printed_types.contains(&name);
    (kingdom.iter()).any(|c| typed(c) || c.pile_members().iter().any(typed))
}

pub(super) fn check_words(brief: &str, reason: &str) -> Result<(), String> {
    if brief.len() > MAX_BRIEF {
        return Err(format!(
            "the brief is {} bytes; at most {MAX_BRIEF}",
            brief.len()
        ));
    }
    if reason.len() > MAX_REASON {
        return Err(format!(
            "the reason is {} bytes; at most {MAX_REASON}",
            reason.len()
        ));
    }
    Ok(())
}

/// The game `pick` makes with `seed`, everything it left out decided, or what is wrong
/// with it. The players don't play the `excluded` cards.
pub(super) fn check(
    pick: &Pick,
    settings: &SeriesSettings,
    excluded: &[Card],
    seed: u64,
) -> Result<GameConfig, String> {
    check_words(&pick.brief, &pick.reason)?;
    if pick.kingdom.len() != dominion_engine::KINGDOM_PILES {
        return Err(format!(
            "a kingdom has exactly 10 Kingdom piles; you gave {}",
            pick.kingdom.len()
        ));
    }
    if pick.opening.is_some() && !settings.choose_opening {
        return Err("openings aren't chosen in this series: leave `opening` out".into());
    }
    let mut config = hub::config(&NewGame {
        players: 2,
        kingdom: pick.kingdom.clone(),
        landscapes: pick.landscapes.clone(),
        colonies: pick.colonies,
        shelters: pick.shelters,
        setup: pick.setup.clone().into_iter().collect(),
        opening: pick.opening.clone(),
        seed: Some(seed),
        ..NewGame::default()
    })
    .map_err(|e| e.to_string())?;
    let sets = sets(settings)?;
    let chosen = config.setup_choices.values().flatten().filter(|c| {
        // Black Market's deck and the like: Boons aren't a set's to choose.
        c.def().kingdom
    });
    if let Some(card) = (config.kingdom.iter())
        .chain(&config.landscapes)
        .chain(chosen)
        .find(|c| !offered(**c, &sets))
    {
        return Err(format!("{} is not one of this series' cards", card.name()));
    }
    if let Some(card) = (config.kingdom.iter())
        .chain(&config.landscapes)
        .chain(config.setup_choices.values().flatten())
        .find(|c| excluded.contains(c))
    {
        return Err(format!(
            "{} is a card one of the players doesn't play",
            card.name()
        ));
    }
    config.excluded = excluded.to_vec();
    let of = |kind| {
        config
            .landscapes
            .iter()
            .filter(|c| c.kind() == kind)
            .count()
    };
    let (allies, prophecies) = (of(Kind::Ally), of(Kind::Prophecy));
    if config.landscapes.len() - allies - prophecies > MAX_LANDSCAPES {
        return Err(format!(
            "a kingdom has at most {MAX_LANDSCAPES} landscapes, an Ally or a Prophecy aside"
        ));
    }
    if allies > 0 && !has_type(&config.kingdom, "Liaison") {
        return Err("an Ally needs a Liaison in the kingdom".into());
    }
    if prophecies > 0 && !has_type(&config.kingdom, "Omen") {
        return Err("a Prophecy needs an Omen in the kingdom".into());
    }
    // Whether Shelters are in decides what an opening is made of, so that comes first.
    let opening = config.opening.take();
    let view = shown(&table(&config)?)?;
    config.colonies = Some(view.supply.iter().any(|p| p.card == Card::Colony.name()));
    config.shelters = Some(
        crate::setup_cards::setup_cards(&view)
            .iter()
            .any(|c| c == Card::Hovel.name()),
    );
    config.opening = opening;
    table(&config)?;
    Ok(config)
}

/// A kingdom dealt at random from the series' sets, without the `excluded` cards.
pub(super) fn deal(
    settings: &SeriesSettings,
    excluded: &[Card],
    seed: u64,
) -> Result<GameConfig, String> {
    let (mut config, _) = hub::deal_config(&DealRequest {
        players: 2,
        sets: settings.sets.clone(),
        banned: excluded.iter().map(|c| c.name().to_string()).collect(),
        seed: Some(seed),
        ..DealRequest::default()
    })
    .map_err(|e| e.to_string())?;
    config.excluded = excluded.to_vec();
    Ok(config)
}

fn table(config: &GameConfig) -> Result<Table, String> {
    let names = vec!["First player".into(), "Second player".into()];
    engine(|| Table::new("series", config.clone(), names))
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

fn shown(table: &Table) -> Result<AgentView, String> {
    table
        .watch_view(0)
        .ok_or_else(|| "this kingdom can't be shown".into())
}

/// What everyone may know of a kingdom before its game starts.
pub(super) struct Shown {
    pub others: Vec<String>,
    /// What cards were set up with, by their names.
    pub setup: BTreeMap<String, Vec<String>>,
    /// The cards every player starts with, by name.
    pub starting: Vec<String>,
    /// The text of every card in it.
    pub reference: String,
}

pub(super) fn show(config: &GameConfig) -> Result<Shown, String> {
    let table = table(config)?;
    let view = shown(&table)?;
    let mut setup: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for note in &view.notes {
        if !matches!(
            note.setup,
            Some(
                SetupRole::Bane
                    | SetupRole::ExtraPile
                    | SetupRole::ChosenPile
                    | SetupRole::SetAside
                    | SetupRole::Deck
            )
        ) {
            continue;
        }
        if let Some(card) = note.card.as_ref().or(note.pile.as_ref()) {
            let cards = setup.entry(note.source.clone()).or_default();
            if !cards.contains(card) {
                cards.push(card.clone());
            }
        }
    }
    let player = table.game().player(dominion_engine::PlayerId(0));
    let mut starting: Vec<String> = (player.hand.iter().chain(&player.deck))
        .map(|&id| table.game().card(id).name().to_string())
        .collect();
    starting.sort();
    let entries = dominion_agent::glossary_for(&view);
    Ok(Shown {
        others: crate::setup_cards::setup_cards(&view),
        setup,
        starting,
        reference: dominion_agent::text::reference(&view, &entries),
    })
}

fn listed(cards: &[Card]) -> String {
    let names: Vec<&str> = cards.iter().map(|c| c.name()).collect();
    names.join(", ")
}

/// Same cards in a row counted: "Copper x5, Estate x2".
pub(super) fn counted(names: &[String]) -> String {
    let mut groups: Vec<(&str, u32)> = vec![];
    for name in names {
        match groups.last_mut() {
            Some((last, n)) if last == name => *n += 1,
            _ => groups.push((name, 1)),
        }
    }
    let words: Vec<String> = (groups.into_iter())
        .map(|(name, n)| match n {
            1 => name.to_string(),
            n => format!("{name} x{n}"),
        })
        .collect();
    words.join(", ")
}

/// The chosen opening, a hand at a time.
pub(super) fn opening(config: &GameConfig) -> Option<String> {
    let cards = config.opening.as_ref()?;
    let hands: Vec<String> = (cards.chunks(5).enumerate())
        .map(|(i, hand)| {
            let mut names: Vec<String> = hand.iter().map(|c| c.name().to_string()).collect();
            names.sort();
            format!("hand {}: {}", i + 1, counted(&names))
        })
        .collect();
    Some(hands.join("; "))
}

/// The kingdom in a few lines, without the cards' text.
pub(super) fn outline(config: &GameConfig, shown: &Shown) -> String {
    let mut out = format!("Kingdom: {}", listed(&config.kingdom));
    if !config.landscapes.is_empty() {
        let _ = write!(out, "\nLandscapes: {}", listed(&config.landscapes));
    }
    if !shown.others.is_empty() {
        let _ = write!(out, "\nAlso in the game: {}", shown.others.join(", "));
    }
    for (card, chosen) in &shown.setup {
        let _ = write!(out, "\n{card} is set up with: {}", chosen.join(", "));
    }
    let _ = write!(
        out,
        "\nEach player starts with: {}",
        counted(&shown.starting)
    );
    match opening(config) {
        Some(opening) => {
            let _ = write!(out, "\nOpening, the same for both players: {opening}");
        }
        None => out.push_str("\nOpening: shuffled for each player"),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(kingdom: &[&str], landscapes: &[&str]) -> Pick {
        let names = |cards: &[&str]| cards.iter().map(|c| c.to_string()).collect();
        Pick {
            kingdom: names(kingdom),
            landscapes: names(landscapes),
            ..Pick::default()
        }
    }

    const BASE: [&str; 10] = [
        "Village", "Smithy", "Market", "Moat", "Cellar", "Militia", "Mine", "Witch", "Library",
        "Chapel",
    ];

    fn with(card: &str) -> Vec<&str> {
        let mut kingdom = BASE.to_vec();
        kingdom[0] = card;
        kingdom
    }

    #[test]
    fn a_pick_is_ten_allowed_piles_and_two_landscapes() {
        let settings = SeriesSettings::default();
        let refused = |p: &Pick, settings: &SeriesSettings| check(p, settings, &[], 7).unwrap_err();
        check(&pick(&BASE, &["Tax", "Way of the Ox"]), &settings, &[], 7).unwrap();
        assert!(refused(&pick(&BASE[..9], &[]), &settings).contains("exactly 10"));
        let three = pick(&BASE, &["Tax", "Way of the Ox", "Fair"]);
        assert!(refused(&three, &settings).contains("at most 2 landscapes"));
        assert!(refused(&pick(&with("Smithy"), &[]), &settings).contains("more than once"));
        assert!(refused(&pick(&BASE, &["Plateau Shepherds"]), &settings).contains("Liaison"));
        let base = SeriesSettings {
            sets: vec!["Base".into()],
            ..settings
        };
        check(&pick(&BASE, &[]), &base, &[], 7).unwrap();
        assert!(refused(&pick(&with("Goons"), &[]), &base).contains("Goons"));
    }

    #[test]
    fn what_a_pick_leaves_out_is_decided_and_shown_as_it_will_be_played() {
        let settings = SeriesSettings::default();
        let config = check(&pick(&with("Young Witch"), &[]), &settings, &[], 7).unwrap();
        assert!(config.colonies.is_some() && config.shelters.is_some());
        let shown = show(&config).unwrap();
        let bane = &shown.setup["Young Witch"];
        assert_eq!(bane.len(), 1);
        assert!(
            outline(&config, &shown).contains(&format!("Young Witch is set up with: {}", bane[0]))
        );
        assert_eq!(show(&config).unwrap().setup, shown.setup);
        assert_eq!(shown.starting.len(), 10);
    }

    #[test]
    fn a_wrong_opening_names_the_starting_cards() {
        let mut p = pick(&with("Pixie"), &[]);
        p.shelters = Some(false);
        p.opening = Some(vec!["Copper".into(); 10]);
        let why = check(&p, &SeriesSettings::default(), &[], 7).unwrap_err();
        assert!(why.contains("Goat"), "{why}");
        let mut cards = vec!["Copper".to_string(); 6];
        cards.extend([
            "Goat".into(),
            "Estate".into(),
            "Estate".into(),
            "Estate".into(),
        ]);
        p.opening = Some(cards);
        let config = check(&p, &SeriesSettings::default(), &[], 7).unwrap();
        assert_eq!(
            opening(&config).unwrap(),
            "hand 1: Copper x5; hand 2: Copper, Estate x3, Goat"
        );
    }
}
