//! Kingdom-analysis cases (`cases/<id>/case.json` and `key.md`): checking them, and the
//! blind brief an analyst is given, with the cards' text from dominion-engine.

use dominion_engine::{Card, Kind, Types};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const SOURCE_TYPES: [&str; 8] = [
    "designed-tournament",
    "blog-analysis",
    "annotated-game",
    "reddit-kotw",
    "commentated-match",
    "podcast",
    "forum",
    "agent-game",
];

/// What an analyst sees of a case: `case.json`'s `kingdom`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Kingdom {
    #[serde(default)]
    pub cards: Vec<String>,
    #[serde(default)]
    pub landscapes: Vec<String>,
    /// Trait -> the pile it is on.
    #[serde(default)]
    pub traits: Map<String, Value>,
    #[serde(default)]
    pub bane: Option<String>,
    #[serde(default)]
    pub colonies: Option<bool>,
    #[serde(default)]
    pub shelters: Option<bool>,
    #[serde(default)]
    pub players: Option<u64>,
    #[serde(default)]
    pub setup_notes: String,
    #[serde(default)]
    pub extra_cards: Vec<String>,
}

impl Kingdom {
    /// Every name the brief gives the text of, in order.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.cards.clone();
        names.extend(self.landscapes.iter().cloned());
        names.extend(self.traits.keys().cloned());
        names.extend(self.bane.iter().cloned());
        names.extend(self.extra_cards.iter().cloned());
        names
    }
}

/// The benchmark's cases.
pub struct Cases {
    pub dir: PathBuf,
}

impl Cases {
    pub fn new(bench: &Path) -> Self {
        Self {
            dir: bench.join("cases"),
        }
    }

    /// The named cases' directories, or every case's.
    pub fn dirs(&self, ids: &[String]) -> Result<Vec<PathBuf>, String> {
        if !ids.is_empty() {
            return Ok(ids.iter().map(|id| self.dir.join(id)).collect());
        }
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&self.dir)
            .map_err(|e| format!("{}: {e}", self.dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        Ok(dirs)
    }

    pub fn meta(&self, id: &str) -> Result<Value, String> {
        read_meta(&self.dir.join(id))
    }

    pub fn kingdom(&self, id: &str) -> Result<Kingdom, String> {
        let meta = self.meta(id)?;
        serde_json::from_value(meta["kingdom"].clone()).map_err(|e| format!("{id}: kingdom: {e}"))
    }

    pub fn render(&self, id: &str) -> Result<String, String> {
        Ok(render(&self.kingdom(id)?))
    }

    /// One line per case: id, quality, date and title.
    pub fn list(&self) -> Result<Vec<String>, String> {
        self.dirs(&[])?
            .iter()
            .map(|dir| {
                let meta = read_meta(dir)?;
                let text = |k: &str| meta[k].as_str().unwrap_or("").to_string();
                Ok(format!(
                    "{}\t{}\t{}\t{}",
                    file_name(dir),
                    text("quality"),
                    text("date"),
                    text("title")
                ))
            })
            .collect()
    }

    /// Every problem with the named cases (all, if none are named).
    pub fn check(&self, ids: &[String]) -> Result<Vec<String>, String> {
        let mut errors = vec![];
        for dir in self.dirs(ids)? {
            let id = file_name(&dir);
            match read_meta(&dir) {
                Ok(meta) => errors.extend(check_case(&id, &meta, &dir)),
                Err(e) => errors.push(format!("{id}: case.json: {e}")),
            }
        }
        Ok(errors)
    }
}

fn file_name(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn read_meta(dir: &Path) -> Result<Value, String> {
    let path = dir.join("case.json");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn check_case(id: &str, meta: &Value, dir: &Path) -> Vec<String> {
    let mut errors = vec![];
    let mut err = |msg: String| errors.push(format!("{id}: {msg}"));
    if meta["id"].as_str() != Some(id) {
        err("id must equal the directory name".into());
    }
    for field in [
        "title",
        "source_type",
        "date",
        "sources",
        "quality",
        "kingdom",
    ] {
        if meta.get(field).is_none() {
            err(format!("missing {field}"));
        }
    }
    if !SOURCE_TYPES.contains(&meta["source_type"].as_str().unwrap_or("")) {
        err(format!("source_type must be one of {SOURCE_TYPES:?}"));
    }
    if !["A", "B", "C"].contains(&meta["quality"].as_str().unwrap_or("")) {
        err("quality must be A, B or C".into());
    }
    let date = Regex::new(r"^\d{4}(-\d{2}(-\d{2})?)?$").expect("date pattern");
    let date_text = match &meta["date"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if !date.is_match(&date_text) {
        err("date must be YYYY, YYYY-MM or YYYY-MM-DD".into());
    }
    let sources = meta["sources"].as_array();
    if sources.is_none_or(|s| {
        s.is_empty()
            || s.iter()
                .any(|s| s["url"].as_str().is_none_or(str::is_empty))
    }) {
        err("sources must be a non-empty list with urls".into());
    }
    let kingdom = &meta["kingdom"];
    match kingdom["cards"].as_array() {
        None => err("kingdom.cards is empty".into()),
        Some(cards) if cards.is_empty() => err("kingdom.cards is empty".into()),
        Some(cards) if cards.len() != 10 && kingdom["card_count_note"].is_null() => err(format!(
            "{} kingdom piles; add kingdom.card_count_note to explain",
            cards.len()
        )),
        Some(_) => {}
    }
    for field in ["colonies", "shelters"] {
        if !matches!(
            kingdom.get(field),
            None | Some(Value::Bool(_) | Value::Null)
        ) {
            err(format!("kingdom.{field} must be true, false or null"));
        }
    }
    match serde_json::from_value::<Kingdom>(kingdom.clone()) {
        Ok(k) => {
            for name in k.names() {
                if resolve(&name).is_none() {
                    err(format!("unknown card or pile '{name}'"));
                }
            }
        }
        Err(e) => err(format!("kingdom: {e}")),
    }
    match std::fs::read_to_string(dir.join("key.md")) {
        Err(_) => err("key.md missing".into()),
        Ok(body) => {
            let item = Regex::new(r"(?m)^- \*\*R\d+\*\*").expect("rubric pattern");
            if !item.is_match(&body) {
                err("key.md has no rubric items (- **R1** ...)".into());
            }
            for heading in ["## Sources", "## Expert summary", "## Rubric"] {
                if !body.contains(heading) {
                    err(format!("key.md missing section '{heading}'"));
                }
            }
        }
    }
    errors
}

/// The cards a pile spec names: `Smithy`, a split pile by its top card (`Catapult`, or
/// `Catapult/Rocks`), a mixed pile by its randomizer (`Castles`, `Knights`, `Augurs`),
/// or cards joined by `/`. A pile's own card comes first.
pub fn resolve(name: &str) -> Option<Vec<Card>> {
    let head = name.split('/').next().unwrap_or(name).trim();
    for key in [name, head] {
        if let Some(card) = Card::from_name(key) {
            let members: Vec<Card> = (Card::ALL.iter().copied())
                .filter(|c| c.def().pile == Some(card))
                .collect();
            if !members.is_empty() {
                return Some(std::iter::once(card).chain(members).collect());
            }
        }
    }
    if let Some(card) = Card::from_name(name) {
        return Some(vec![card]);
    }
    if name.contains('/') {
        return name.split('/').map(|p| Card::from_name(p.trim())).collect();
    }
    None
}

fn cost(card: Card) -> String {
    let Some(cost) = card.cost() else {
        return "-".into();
    };
    let mut parts = vec![format!("${}", cost.coins)];
    if cost.potions > 0 {
        parts.push("Potion".into());
    }
    if cost.debt > 0 {
        parts.push(format!("{}D", cost.debt));
    }
    parts.join("+")
}

fn card_md(card: Card) -> String {
    let def = card.def();
    let mut text = def.text.trim().to_string();
    if text.is_empty() {
        // Basic cards such as Platinum, Colony and Potion have no text in the data.
        let mut parts = vec![];
        if def.coins > 0 {
            parts.push(format!("${}", def.coins));
        }
        if def.potions > 0 {
            parts.push("+1 Potion".into());
        }
        if def.vp != 0 {
            parts.push(format!("{} VP", def.vp));
        }
        text = parts.join(", ");
    }
    format!(
        "## {} ({}) [{}]\n{text}\n",
        def.name,
        cost(card),
        def.printed_types.join(" - ")
    )
}

/// What a card brings into a game besides itself, by the engine's relations: the piles
/// it uses (a mixed pile with its cards), its Heirloom, Study, Artifacts, setup
/// trash and States, and the Boons or Hexes of a Fate or Doom card.
fn companions(card: Card) -> BTreeSet<Card> {
    let mut out = BTreeSet::new();
    for &pile in Card::ALL {
        if pile != card && card.uses_pile(pile) && (pile == Card::Potion || !pile.is_basic()) {
            out.insert(pile);
        }
    }
    let related = card.related();
    out.extend(related.heirloom);
    out.extend(related.study);
    out.extend(
        related
            .artifacts
            .iter()
            .chain(related.trash)
            .chain(related.starting)
            .chain(related.states),
    );
    if card.kind() == Kind::Randomizer {
        out.extend(card.pile_members());
    }
    for (types, kind) in [(Types::FATE, Kind::Boon), (Types::DOOM, Kind::Hex)] {
        if card.is(types) {
            out.extend(Card::ALL.iter().copied().filter(|c| c.kind() == kind));
        }
    }
    out
}

/// Everything the shown cards bring in, followed transitively, a layer at a time in card
/// data order.
fn related(shown: &[Card], seen: &mut BTreeSet<Card>) -> Vec<Card> {
    let mut out = vec![];
    let mut layer: Vec<Card> = shown.to_vec();
    while !layer.is_empty() {
        let next: BTreeSet<Card> = (layer.iter())
            .flat_map(|&c| companions(c))
            .filter(|c| !seen.contains(c))
            .collect();
        seen.extend(next.iter().copied());
        out.extend(next.iter().copied());
        layer = next.into_iter().collect();
    }
    out
}

/// The blind brief: the setup, then the text of every card in it and of the cards they
/// bring in.
pub fn render(k: &Kingdom) -> String {
    let yes_no = |v: Option<bool>| match v {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    };
    let mut lines = vec![
        "# Kingdom".to_string(),
        String::new(),
        format!("Kingdom piles: {}", k.cards.join(", ")),
    ];
    if let Some(bane) = &k.bane {
        lines.push(format!("Young Witch Bane pile: {bane}"));
    }
    if !k.landscapes.is_empty() {
        lines.push(format!("Landscapes: {}", k.landscapes.join(", ")));
    }
    for (name, pile) in &k.traits {
        lines.push(format!(
            "Trait: {name} on the {} pile",
            pile.as_str().unwrap_or_default()
        ));
    }
    lines.push(format!(
        "Colonies/Platinum: {}. Shelters: {}.",
        yes_no(k.colonies),
        yes_no(k.shelters)
    ));
    lines.push(format!("Players: {}.", k.players.unwrap_or(2)));
    if !k.setup_notes.is_empty() {
        lines.push(k.setup_notes.clone());
    }
    lines.extend(["".into(), "# Card text".into(), "".into()]);
    let mut shown = vec![];
    let mut seen = BTreeSet::new();
    for name in k.names() {
        let Some(cards) = resolve(&name) else {
            lines.push(format!("## {name}\n(text not available)\n"));
            continue;
        };
        for card in cards {
            if seen.insert(card) {
                shown.push(card);
                lines.push(card_md(card));
            }
        }
    }
    let mut extras = vec![];
    if k.colonies == Some(true) {
        extras.extend([Card::Platinum, Card::Colony]);
    }
    if k.shelters == Some(true) {
        extras.extend([Card::Hovel, Card::Necropolis, Card::OvergrownEstate]);
    }
    extras.retain(|c| seen.insert(*c));
    extras.extend(related(&shown, &mut seen));
    if !extras.is_empty() {
        lines.extend(["# Related cards outside the Kingdom".into(), "".into()]);
        lines.extend(extras.into_iter().map(card_md));
    }
    format!("{}\n", lines.join("\n").trim_end())
}

/// A brief's Kingdom, landscapes, Bane and Traits by name, for the ratings lookup.
pub fn brief_names(brief: &str) -> Vec<String> {
    let mut names = vec![];
    for line in brief.lines() {
        if let Some(rest) = ["Kingdom piles:", "Landscapes:", "Young Witch Bane pile:"]
            .iter()
            .find_map(|p| line.strip_prefix(p))
        {
            names.extend(
                rest.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from),
            );
        } else if let Some(rest) = line.strip_prefix("Trait:")
            && let Some((name, _)) = rest.split_once(" on the ")
        {
            names.push(name.trim().to_string());
        }
    }
    names
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    fn kingdom(cards: &[&str], landscapes: &[&str]) -> Kingdom {
        Kingdom {
            cards: cards.iter().map(|s| s.to_string()).collect(),
            landscapes: landscapes.iter().map(|s| s.to_string()).collect(),
            colonies: Some(false),
            shelters: None,
            ..Kingdom::default()
        }
    }

    #[test]
    fn piles_resolve_with_their_cards() {
        let names = |spec: &str| -> Vec<&str> {
            resolve(spec).unwrap().into_iter().map(Card::name).collect()
        };
        assert_eq!(names("Catapult"), ["Catapult", "Rocks"]);
        assert_eq!(names("catapult/rocks"), ["Catapult", "Rocks"]);
        assert_eq!(names("Smithy"), ["Smithy"]);
        let knights = names("Knights");
        assert_eq!(knights[0], "Knights");
        assert!(knights.contains(&"Sir Martin") && knights.len() == 11);
        assert!(resolve("Not A Card").is_none());
    }

    #[test]
    fn a_brief_gives_the_setup_and_every_card_brought_in() {
        let mut k = kingdom(
            &[
                "Marauder",
                "Tournament",
                "Pixie",
                "Cursed Village",
                "Footman",
            ],
            &["Hasty"],
        );
        k.traits.insert("Hasty".into(), Value::from("Pixie"));
        k.landscapes.clear();
        k.bane = None;
        k.colonies = Some(true);
        let brief = render(&k);
        assert!(brief.starts_with(
            "# Kingdom\n\nKingdom piles: Marauder, Tournament, Pixie, Cursed Village, Footman\n"
        ));
        assert!(brief.contains("Trait: Hasty on the Pixie pile"));
        assert!(brief.contains("Colonies/Platinum: yes. Shelters: unknown.\nPlayers: 2."));
        assert!(brief.contains("## Marauder ($4) [Action - Attack - Looter]\n"));
        let related = brief
            .split("# Related cards outside the Kingdom")
            .nth(1)
            .unwrap();
        for card in [
            "## Platinum ($9) [Treasure]\n$5\n",
            "## Spoils",
            "## Abandoned Mine",
            "## Trusty Steed",
            "## Goat",
            "## Hunting",
            "## The Sea's Gift",
            "## Misery",
            "## Twice Miserable",
        ] {
            assert!(related.contains(card), "{card} in {related}");
        }
        assert!(!related.contains("## Copper"));
        assert_eq!(
            brief_names(&brief),
            [
                "Marauder",
                "Tournament",
                "Pixie",
                "Cursed Village",
                "Footman",
                "Hasty"
            ]
        );
    }

    #[test]
    fn potion_and_debt_costs_read_as_printed() {
        let brief = render(&kingdom(&["Familiar", "Engineer"], &[]));
        assert!(brief.contains("## Familiar ($3+Potion)"), "{brief}");
        assert!(brief.contains("## Engineer ($0+4D)"));
        assert!(brief.contains("## Potion ($4) [Treasure]\n+1 Potion\n"));
    }

    /// A bench with one valid case and one with every kind of problem.
    pub(crate) fn bench() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let case = |id: &str, meta: Value, key: Option<&str>| {
            let d = dir.path().join("cases").join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("case.json"), meta.to_string()).unwrap();
            if let Some(key) = key {
                std::fs::write(d.join("key.md"), key).unwrap();
            }
        };
        let cards = [
            "Smithy",
            "Village",
            "Militia",
            "Market",
            "Moat",
            "Cellar",
            "Chapel",
            "Witch",
            "Laboratory",
            "Catapult/Rocks",
        ];
        case(
            "good-case",
            json!({"id": "good-case", "title": "Good", "source_type": "forum", "date": "2021-03",
                "sources": [{"url": "https://example.com"}], "quality": "A",
                "kingdom": {"cards": cards, "landscapes": ["Hasty"], "colonies": false, "players": 2}}),
            Some("## Sources\n## Expert summary\n## Rubric\n- **R1** [core] Witch.\n"),
        );
        case(
            "bad-case",
            json!({"id": "other", "title": "Bad", "source_type": "tweet", "date": "March",
                "sources": [{}], "quality": "D",
                "kingdom": {"cards": ["Smithy", "Not A Card"], "colonies": "maybe"}}),
            None,
        );
        dir
    }

    #[test]
    fn checks_find_every_problem_with_a_case() {
        let dir = bench();
        let cases = Cases::new(dir.path());
        assert_eq!(
            cases.check(&["good-case".into()]).unwrap(),
            Vec::<String>::new()
        );
        let errors = cases.check(&[]).unwrap();
        for problem in [
            "bad-case: id must equal the directory name",
            "bad-case: source_type must be one of",
            "bad-case: quality must be A, B or C",
            "bad-case: date must be YYYY, YYYY-MM or YYYY-MM-DD",
            "bad-case: sources must be a non-empty list with urls",
            "bad-case: 2 kingdom piles; add kingdom.card_count_note to explain",
            "bad-case: kingdom.colonies must be true, false or null",
            "bad-case: key.md missing",
        ] {
            assert!(
                errors.iter().any(|e| e.starts_with(problem)),
                "{problem} in {errors:?}"
            );
        }
        assert!(errors.iter().any(|e| e.contains("kingdom")), "{errors:?}");
        assert_eq!(cases.list().unwrap()[1], "good-case\tA\t2021-03\tGood");
        assert!(cases.render("good-case").unwrap().contains("## Rocks"));
    }
}
