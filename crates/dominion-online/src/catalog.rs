//! Static extraction from the exact supported public bundle. No upstream code executes.
use std::collections::BTreeMap;

use dominion_protocol::Cost;
use dominion_protocol::card_words::expand_card_name_forms;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

pub const VERSION: &str = "2.3.7";
pub const BODY_URL: &str = "https://dominion.games/js/dominion-webclient-body-2.3.7.min.js";
pub const BODY_SHA256: &str = "53f5163219f75d782e971d9dd96337a016c1f4d2c23a51476f50700ec6a816dc";
const PREV_2_3_8_VERSION: &str = "2.3.8";
const PREV_2_3_8_BODY_SHA256: &str =
    "e05c44d51d6c147f7e8fcbc12d6b2a17ebc4c80baf002a2751d1c889fb516151";
const PREV_2_4_0_VERSION: &str = "2.4.0";
const PREV_2_4_0_BODY_SHA256: &str =
    "6614fd6585879cff8b102b2aed92203f570fbc95470252bdae3ec0faa46ffa4b";
const PREV_2_5_0_VERSION: &str = "2.5.0";
const PREV_2_5_0_BODY_SHA256: &str =
    "7520e4c88c492921ca8ac2f4ec2221a65b303dba9ca66240638f3d2995a707cb";
const PREV_2_5_1_VERSION: &str = "2.5.1";
const PREV_2_5_1_BODY_SHA256: &str =
    "037dabab1c26af2b4e3012fc8d4ac5a76f0c4746d766de333848cd7651430801";
const PREV_2_6_0_VERSION: &str = "2.6.0";
const PREV_2_6_0_BODY_SHA256: &str =
    "6e86d03511c191c2dd6d64eaaff89e185710d9f032189e82031e54e51b9ea5c5";
pub const LIVE_VERSION: &str = "2.6.1";
pub const LIVE_BODY_URL: &str = "https://dominion.games/js/dominion-webclient-body-2.6.1.min.js";
const LIVE_BODY_SHA256: &str = "4ef8acc6f0ba1625a0c0f4953eb999e4307c1925711f80a01dc70072cc40ec86";
/// Earlier client versions whose verified bundles still read their recordings.
pub const PREVIOUS_VERSIONS: [&str; 5] = [
    PREV_2_6_0_VERSION,
    PREV_2_5_1_VERSION,
    PREV_2_5_0_VERSION,
    PREV_2_4_0_VERSION,
    PREV_2_3_8_VERSION,
];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CardInfo {
    pub key: String,
    pub name: String,
    pub cost: Cost,
    pub types: Vec<String>,
    /// The client's own flag, which landscapes and the Ruins pile have too.
    pub kingdom: bool,
}

impl CardInfo {
    /// A Kingdom card by the rules: their client flags Ruins one too, as it deals the
    /// Ruins pile in the kingdom zone.
    pub fn kingdom_card(&self) -> bool {
        self.kingdom && !self.types.iter().any(|t| t == "Ruins")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Catalog {
    pub cards: Vec<CardInfo>,
    pub enums: BTreeMap<String, Vec<String>>,
    pub labels: BTreeMap<String, Vec<Option<String>>>,
    /// Each card's English text as the client sets it on the card, by `CardNames` key.
    #[serde(default)]
    pub texts: BTreeMap<String, String>,
    /// What the client prints in the coins beside a full Treasure's name, by `CardNames`
    /// key: a number, `P` for a Potion, or its own text (`?`, `x2`).
    #[serde(default)]
    pub productions: BTreeMap<String, String>,
}

impl Catalog {
    pub fn from_bundle(bytes: &[u8]) -> Result<Self> {
        Self::from_bundle_for(VERSION, bytes)
    }

    pub fn from_bundle_for(version: &str, bytes: &[u8]) -> Result<Self> {
        let (expected, counts) = match version {
            VERSION => (BODY_SHA256, (881, 35)),
            PREV_2_3_8_VERSION => (PREV_2_3_8_BODY_SHA256, (881, 35)),
            PREV_2_4_0_VERSION => (PREV_2_4_0_BODY_SHA256, (881, 35)),
            PREV_2_5_0_VERSION => (PREV_2_5_0_BODY_SHA256, (952, 36)),
            PREV_2_5_1_VERSION => (PREV_2_5_1_BODY_SHA256, (952, 36)),
            PREV_2_6_0_VERSION => (PREV_2_6_0_BODY_SHA256, (881, 35)),
            LIVE_VERSION => (LIVE_BODY_SHA256, (881, 35)),
            _ => return Err(Error::Unsupported(format!("client version {version}"))),
        };
        let hash = format!("{:x}", Sha256::digest(bytes));
        if hash != expected {
            return Err(Error::Unsupported(format!(
                "client bundle hash {hash}; expected {version} / {expected}"
            )));
        }
        let source = std::str::from_utf8(bytes)
            .map_err(|_| Error::Protocol("bundle is not UTF-8".into()))?;
        Self::extract(source, counts)
    }

    /// `counts`: how many `CardNames` and `ZoneNames` the version has.
    fn extract(source: &str, (card_count, zone_count): (usize, usize)) -> Result<Self> {
        let mut enums = BTreeMap::new();
        for name in [
            "Types",
            "CounterNames",
            "TokenNames",
            "AbilityNames",
            "CardModes",
            "GameButtons",
            "QuestionTypes",
            "QuestionIds",
            "CleanupActions",
            "ExtraTurnTypes",
            "LogEntryNames",
            "DeclineButtonIds",
            "MovementTypes",
            "ResignationTypes",
            "TimerPresetOptions",
            "TimeSettingsParameters",
            "TableRuleIds",
            "Expansions",
            "UpdateTypes",
            "UserPrefIds",
            "UserPrefTypes",
            "ActivityStati",
            "TableStati",
            "FailureReasons",
            "SuccessDescriptions",
        ] {
            let values: Vec<String> = object(source, name)?
                .into_iter()
                .map(|(k, _)| k.to_string())
                .collect();
            enums.insert(name.to_string(), values);
        }
        let zones = list(assignment(source, "ZoneNames").ok_or_else(|| malformed("ZoneNames"))?)?;
        if zones.len() != zone_count
            || zones
                .iter()
                .any(|name| !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        {
            return Err(malformed("ZoneNames constructors"));
        }
        enums.insert(
            "ZoneNames".into(),
            zones.into_iter().map(str::to_owned).collect(),
        );
        let types: Vec<_> = object(source, "Types")?
            .into_iter()
            .map(|(_, v)| {
                string(
                    args(v)?
                        .first()
                        .copied()
                        .ok_or_else(|| malformed("type name"))?,
                )
            })
            .collect::<Result<_>>()?;
        let mut cards = Vec::new();
        let mut client_names = BTreeMap::new();
        for (key, value) in object(source, "CardNames")? {
            let values = args(value)?;
            if values.len() < 5 {
                return Err(malformed("CardName fields"));
            }
            let mut name = string(values[0])?;
            client_names.insert(key, name.clone());
            if let Some(english) = assignment(source, &format!("EnglishCardNames[CardNames.{key}]"))
                && let Ok(parts) = args(english)
                && let Some(first) = parts.first()
                && let Ok(s) = string(first)
            {
                name = s;
            }
            let cost = args(values[2])?;
            let number = |i: usize| -> Result<u32> {
                cost.get(i)
                    .map_or(Ok(0), |v| v.parse().map_err(|_| malformed("card cost")))
            };
            let card_types = list(values[3])?
                .into_iter()
                .map(|v| {
                    let key = v
                        .strip_prefix("Types.")
                        .ok_or_else(|| malformed("card type"))?;
                    let index = enums["Types"]
                        .iter()
                        .position(|k| k == key)
                        .ok_or_else(|| malformed("type reference"))?;
                    Ok(types[index].clone())
                })
                .collect::<Result<_>>()?;
            cards.push(CardInfo {
                key: key.into(),
                name,
                cost: Cost {
                    coins: number(0)?,
                    potions: number(1)?,
                    debt: number(2)?,
                },
                types: card_types,
                kingdom: matches!(values[4], "!0" | "true"),
            });
        }
        if cards.len() != card_count || cards[2].name != "Copper" || cards[31].name != "Village" {
            return Err(malformed("catalog ordinals"));
        }
        let mut labels = BTreeMap::new();
        for (en, english) in [
            ("AbilityNames", "EnglishAbilityNames"),
            ("CardModes", "EnglishCardModes"),
            ("GameButtons", "EnglishGameButtons"),
            ("QuestionIds", "EnglishQuestionDescriptions"),
            ("CleanupActions", "EnglishCleanupActions"),
            ("LogEntryNames", "EnglishLogEntries"),
            ("DeclineButtonIds", "EnglishDeclineButtons"),
        ] {
            let entries = enums[en]
                .iter()
                .map(|key| {
                    let value = assignment(source, &format!("{english}[{en}.{key}]"))?;
                    let value = if value.starts_with('[') {
                        list(value).ok()?.last().copied()?
                    } else {
                        value
                    };
                    evaluate(source, &client_names, value, 0)
                })
                .collect();
            labels.insert(en.into(), entries);
        }
        labels.insert(
            "AbilityDescriptions".into(),
            enums["AbilityNames"]
                .iter()
                .map(|key| {
                    let value = assignment(
                        source,
                        &format!("EnglishAbilityDescriptions[AbilityNames.{key}]"),
                    )?;
                    evaluate(source, &client_names, value, 0)
                })
                .collect(),
        );
        let texts = card_texts(source);
        if texts.len() < cards.len() / 2 {
            return Err(malformed("EnglishCardTexts"));
        }
        let productions = coin_productions(source);
        if !productions.contains_key("COPPER") {
            return Err(malformed("setCoinProduction"));
        }
        Ok(Self {
            cards,
            enums,
            labels,
            texts,
            productions,
        })
    }

    /// The text the client sets on the card named `name`, found as [`Self::ordinal`] finds it.
    pub fn text(&self, name: &str) -> Option<&str> {
        let key = &self.card(self.ordinal(name)?).ok()?.key;
        self.texts.get(key).map(String::as_str)
    }

    /// What the client prints beside the name of the full card named `name`.
    pub fn production(&self, name: &str) -> Option<&str> {
        let key = &self.card(self.ordinal(name)?).ok()?.key;
        self.productions.get(key).map(String::as_str)
    }

    pub fn card(&self, ordinal: i32) -> Result<&CardInfo> {
        usize::try_from(ordinal)
            .ok()
            .and_then(|i| self.cards.get(i))
            .ok_or_else(|| malformed("card ordinal"))
    }

    pub fn ordinal(&self, name: &str) -> Option<i32> {
        let key = normalize(name);
        self.cards
            .iter()
            .position(|c| normalize(&c.name) == key)
            .map(|i| i as i32)
    }

    pub fn label(&self, table: &str, ordinal: i32) -> Option<String> {
        let i = usize::try_from(ordinal).ok()?;
        if let Some(Some(label)) = self.labels.get(table).and_then(|v| v.get(i)) {
            return Some(expand_card_name_forms(label).into_owned());
        }
        self.enums
            .get(table)?
            .get(i)
            .map(|key| key.replace('_', " ").to_lowercase())
    }
}

pub fn normalize(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn malformed(field: &str) -> Error {
    Error::Protocol(format!("invalid pinned catalog: {field}"))
}

fn assignment<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=");
    source.match_indices(&needle).find_map(|(i, _)| {
        if i > 0
            && (source.as_bytes()[i - 1].is_ascii_alphanumeric()
                || b"_$.".contains(&source.as_bytes()[i - 1]))
        {
            return None;
        }
        let rest = &source[i + needle.len()..];
        let end = boundary(rest, true).ok()?;
        Some(&rest[..end])
    })
}

/// The text a label's expression makes, for the forms the client writes its English
/// labels in: string literals joined with `+`, another table's entry
/// (`EnglishLogEntries[LogEntryNames.PLAY]`), a constructor's first argument (a
/// `TranslatedCardName`'s `.singular`, a `CleanupButtonText`'s first text), and a card
/// name marked up as the client marks it (`getColoredEnglishCardName(CardNames.X)`:
/// `[X]`). `client_names` is each `CardNames` key's name as the client spells it.
fn evaluate(
    source: &str,
    client_names: &BTreeMap<&str, String>,
    expr: &str,
    depth: u8,
) -> Option<String> {
    if depth > 8 {
        return None;
    }
    let terms = terms(expr)?;
    let mut out = String::new();
    for term in terms {
        out.push_str(&term_text(source, client_names, term, depth)?);
    }
    Some(out)
}

fn term_text(
    source: &str,
    client_names: &BTreeMap<&str, String>,
    term: &str,
    depth: u8,
) -> Option<String> {
    let term = term.trim();
    if term.starts_with('"') {
        return string(term).ok();
    }
    if let Some(base) = term.strip_suffix(".singular") {
        return term_text(source, client_names, base, depth);
    }
    if term.starts_with("new ") {
        let first = *args(term).ok()?.first()?;
        return evaluate(source, client_names, first, depth + 1);
    }
    for (function, mark) in [
        ("getColoredEnglishCardName", ""),
        ("getColoredEnglishCardNamePlural", "^p"),
        ("getColoredEnglishCardNameNoun", "^n"),
    ] {
        if let Some(key) = term
            .strip_prefix(function)
            .and_then(|r| r.strip_prefix("(CardNames."))
            .and_then(|r| r.strip_suffix(')'))
        {
            return Some(format!("[{mark}{}]", client_names.get(key)?));
        }
    }
    let (table, index) = term.strip_suffix(']')?.split_once('[')?;
    let (enumeration, key) = index.split_once('.')?;
    let valid =
        |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !(valid(table) && valid(enumeration) && valid(key)) {
        return None;
    }
    let value = assignment(source, term)?;
    let value = if value.starts_with('[') {
        list(value).ok()?.last().copied()?
    } else {
        value
    };
    evaluate(source, client_names, value, depth + 1)
}

/// `expr` split at its top-level `+`s.
fn terms(mut expr: &str) -> Option<Vec<&str>> {
    let mut out = vec![];
    loop {
        let at = scan(expr, |b| b == b'+').ok()?;
        out.push(&expr[..at]);
        if at == expr.len() {
            return Some(out);
        }
        expr = &expr[at + 1..];
    }
}

/// Every `EnglishCardTexts[CardNames.KEY]="..."` in one pass; the first of a key counts.
fn card_texts(source: &str) -> BTreeMap<String, String> {
    const NEEDLE: &str = "EnglishCardTexts[CardNames.";
    let mut texts = BTreeMap::new();
    for (i, _) in source.match_indices(NEEDLE) {
        if i > 0
            && (source.as_bytes()[i - 1].is_ascii_alphanumeric()
                || b"_$.".contains(&source.as_bytes()[i - 1]))
        {
            continue;
        }
        let Some((key, value)) = source[i + NEEDLE.len()..].split_once("]=") else {
            continue;
        };
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        let Ok(end) = boundary(value, true) else {
            continue;
        };
        if let Ok(text) = string(&value[..end]) {
            texts.entry(key.to_string()).or_insert(text);
        }
    }
    texts
}

/// Every `CardNames.KEY.setCoinProduction(new Cost(...))`: `Cost(2)` is "2", `Cost(0,1)`
/// a Potion ("P"), `Cost("?")` its text.
fn coin_productions(source: &str) -> BTreeMap<String, String> {
    const NEEDLE: &str = ".setCoinProduction(new Cost(";
    let mut out = BTreeMap::new();
    for (i, _) in source.match_indices(NEEDLE) {
        let Some(key) = source[..i].rsplit_once("CardNames.").map(|(_, k)| k) else {
            continue;
        };
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        let Some((args, _)) = source[i + NEEDLE.len()..].split_once("))") else {
            continue;
        };
        let value = match args {
            "0,1" => "P".to_string(),
            a if a.starts_with('"') => match string(a) {
                Ok(text) => text,
                Err(_) => continue,
            },
            a if !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit()) => a.to_string(),
            _ => continue,
        };
        out.entry(key.to_string()).or_insert(value);
    }
    out
}

fn object<'a>(source: &'a str, name: &str) -> Result<Vec<(&'a str, &'a str)>> {
    let value = assignment(source, name).ok_or_else(|| malformed(name))?;
    let inner = value
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .ok_or_else(|| malformed(name))?;
    split(inner)?
        .into_iter()
        .map(|entry| {
            entry
                .split_once(':')
                .map(|(k, v)| (k.trim(), v.trim()))
                .ok_or_else(|| malformed(name))
        })
        .collect()
}

fn args(value: &str) -> Result<Vec<&str>> {
    let start = value.find('(').ok_or_else(|| malformed("constructor"))?;
    split(
        value[start + 1..]
            .strip_suffix(')')
            .ok_or_else(|| malformed("constructor close"))?,
    )
}

fn list(value: &str) -> Result<Vec<&str>> {
    split(
        value
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .ok_or_else(|| malformed("array"))?,
    )
}

fn split(mut source: &str) -> Result<Vec<&str>> {
    let mut out = Vec::new();
    while !source.trim().is_empty() {
        let at = boundary(source, false)?;
        out.push(source[..at].trim());
        source = &source[at..];
        if source.starts_with(',') {
            source = &source[1..];
        } else {
            break;
        }
    }
    Ok(out)
}

fn boundary(source: &str, semicolon: bool) -> Result<usize> {
    scan(source, |b| b == b',' || (semicolon && b == b';'))
}

/// Where the first byte `stop` accepts lies outside any literal or brackets, else the end.
fn scan(source: &str, stop: impl Fn(u8) -> bool) -> Result<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escape = false;
    for (i, b) in source.bytes().enumerate() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' | b'`' => quote = Some(b),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| malformed("unbalanced literal"))?
            }
            b if depth == 0 && stop(b) => return Ok(i),
            _ => {}
        }
    }
    if depth != 0 || quote.is_some() {
        return Err(malformed("unterminated literal"));
    }
    Ok(source.len())
}

fn string(value: &str) -> Result<String> {
    if value.starts_with('"') {
        return serde_json::from_str(value).map_err(|_| malformed("string literal"));
    }
    Err(malformed("string literal"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drift_is_rejected_before_extraction() {
        for version in [
            VERSION,
            PREV_2_3_8_VERSION,
            PREV_2_4_0_VERSION,
            PREV_2_5_0_VERSION,
            PREV_2_5_1_VERSION,
            PREV_2_6_0_VERSION,
            LIVE_VERSION,
        ] {
            let err = Catalog::from_bundle_for(version, b"CardNames={}").unwrap_err();
            assert!(
                matches!(err, Error::Unsupported(ref msg) if msg.contains("client bundle hash")),
                "unexpected error for {version}: {err:?}"
            );
        }
        let err = Catalog::from_bundle_for("2.3.9", b"CardNames={}").unwrap_err();
        assert!(matches!(err, Error::Unsupported(ref msg) if msg.contains("client version 2.3.9")));
    }
    #[test]
    fn literal_boundaries_do_not_split_strings_or_nested_data() {
        assert_eq!(
            object("A={X:new K(\"a,b\",[1,2]),Y:new K(3)};", "A")
                .unwrap()
                .len(),
            2
        );
        assert_eq!(assignment("LongA={};A=\"hello\";", "A"), Some("\"hello\""));
        assert!(split("[1,2").is_err());
    }
    #[test]
    fn coin_productions_are_read_by_key() {
        let source = r#"CardNames.COPPER.setCoinProduction(new Cost(1)),CardNames.POTION.setCoinProduction(new Cost(0,1)),CardNames.BANK.setCoinProduction(new Cost("?")),CardNames.X.setCoinProduction(new Cost(a))"#;
        let p = coin_productions(source);
        assert_eq!(p.len(), 3);
        assert_eq!((&*p["COPPER"], &*p["POTION"], &*p["BANK"]), ("1", "P", "?"));
    }
    #[test]
    fn card_texts_are_read_by_key() {
        let source = r#"x.EnglishCardTexts[CardNames.A]="no";EnglishCardTexts[CardNames.VILLAGE]="|+1 Card|//a, \"b\"",EnglishCardTexts[CardNames.VILLAGE]="later";EnglishCardTexts[CardNames.B]=f(1);"#;
        let texts = card_texts(source);
        assert_eq!(texts.len(), 1);
        assert_eq!(texts["VILLAGE"], "|+1 Card|//a, \"b\"");
    }
    #[test]
    fn labels_built_from_other_labels_are_evaluated() {
        let source = r#"EnglishLogEntries[LogEntryNames.PLAY]="Argument0 plays Argument1.",EnglishLogEntries[LogEntryNames.PLAY_WITH]=EnglishLogEntries[LogEntryNames.PLAY]+" (Argument2)",EnglishCardNames[CardNames.HAVEN]=new TranslatedCardName("Haven","Havens","a Haven");"#;
        let names = BTreeMap::from([("PILLAGE", "Pillage".to_string())]);
        let eval = |expr| evaluate(source, &names, expr, 0);
        assert_eq!(
            eval("EnglishLogEntries[LogEntryNames.PLAY_WITH]").as_deref(),
            Some("Argument0 plays Argument1. (Argument2)")
        );
        assert_eq!(
            eval("EnglishCardNames[CardNames.HAVEN].singular").as_deref(),
            Some("Haven")
        );
        assert_eq!(
            eval(r#"getColoredEnglishCardName(CardNames.PILLAGE)+" wasn't trashed, a+b.""#)
                .as_deref(),
            Some("[Pillage] wasn't trashed, a+b.")
        );
        assert_eq!(
            eval(r#"new CleanupButtonText("Topdeck","Discard")"#).as_deref(),
            Some("Topdeck")
        );
        assert_eq!(eval("EnglishLogEntries[LogEntryNames.MISSING]"), None);
        assert_eq!(eval("someFunction(1)"), None);
    }
    #[test]
    #[ignore = "requires downloaded public pinned bundle; no network in tests"]
    fn extracts_verified_bundle() {
        let path = std::env::var("DOMINION_ONLINE_TEST_BUNDLE").expect("test bundle path");
        let version =
            std::env::var("DOMINION_ONLINE_TEST_VERSION").unwrap_or_else(|_| VERSION.into());
        let catalog = Catalog::from_bundle_for(&version, &std::fs::read(path).unwrap()).unwrap();
        let arcana = [PREV_2_5_0_VERSION, PREV_2_5_1_VERSION].contains(&version.as_str());
        assert_eq!(catalog.cards.len(), if arcana { 952 } else { 881 });
        assert_eq!(
            catalog.enums["ZoneNames"].len(),
            if arcana { 36 } else { 35 }
        );
        let limits = match version.as_str() {
            LIVE_VERSION => Some(crate::wire::Limits::LIVE),
            VERSION => Some(crate::wire::Limits::PINNED),
            _ => None,
        };
        if let Some(l) = limits {
            let count = |name: &str| catalog.enums[name].len() as i32;
            assert_eq!(catalog.cards.len() as i32, l.card_names);
            assert_eq!(count("Types"), l.types);
            assert_eq!(count("ZoneNames"), l.zone_names);
            assert_eq!(count("MovementTypes"), l.movement_types);
            assert_eq!(count("LogEntryNames"), l.log_entry_names);
            assert_eq!(count("TimeSettingsParameters"), l.time_settings_parameters);
            assert_eq!(count("QuestionTypes"), l.question_types);
        }
        for (index, name) in [
            (0, "HandZone"),
            (1, "DrawZone"),
            (2, "DiscardZone"),
            (3, "TrashZone"),
            (4, "SupplyCardZone"),
            (5, "BasicTreasureZone"),
            (6, "BasicVictoryZone"),
            (8, "InPlayZone"),
        ] {
            assert_eq!(catalog.enums["ZoneNames"][index], name);
        }
        assert_eq!(catalog.enums["ResignationTypes"][0], "MANUAL");
        assert_eq!(catalog.enums["TimerPresetOptions"][4], "OFF");
        assert_eq!(catalog.enums["ExtraTurnTypes"][0], "REGULAR");
        // Every extra turn's type names the card a turn header shows for it.
        for key in &catalog.enums["ExtraTurnTypes"][2..] {
            let card = catalog
                .ordinal(key)
                .map(|n| catalog.card(n).unwrap().name.clone());
            assert_eq!(card.map(|n| normalize(&n)), Some(normalize(key)), "{key}");
        }
        assert_eq!(
            catalog.enums["UpdateTypes"],
            ["NONE", "AUTOMATCH", "FRIEND_LIST", "TABLES"]
        );
        assert_eq!(catalog.enums["Expansions"].len(), 20);
        assert_eq!(catalog.enums["TableRuleIds"].len(), 25);
        assert_eq!(catalog.enums["UserPrefIds"].len(), 52);
        assert_eq!(catalog.enums["ActivityStati"].len(), 6);
        assert_eq!(catalog.enums["TableStati"].len(), 5);
        assert_eq!(catalog.enums["SuccessDescriptions"].len(), 11);
        assert_eq!(catalog.enums["FailureReasons"], crate::transport::FAILURES);
        assert_eq!(
            catalog.enums["CardModes"].len(),
            if arcana { 231 } else { 221 }
        );
        assert_eq!(catalog.enums["GameButtons"].len(), 8);
        assert_eq!(catalog.enums["DeclineButtonIds"].len(), 71);
        assert_eq!(
            catalog.label("DeclineButtonIds", 0).as_deref(),
            Some("End Actions")
        );
        let log = |key: &str| {
            let i = catalog.enums["LogEntryNames"].iter().position(|k| k == key);
            catalog.label("LogEntryNames", i.unwrap() as i32)
        };
        assert_eq!(
            log("PLAY_WITH").as_deref(),
            Some("Argument0 plays Argument1. (Argument2)")
        );
        assert_eq!(
            log("PLAY_TREASURES_FOR").as_deref(),
            Some("Argument0 plays Argument1. (+$Argument2)")
        );
        let tunnel = catalog.enums["AbilityNames"]
            .iter()
            .position(|key| key == "TUNNEL_REVEAL")
            .unwrap();
        assert_eq!(
            catalog
                .label("AbilityDescriptions", tunnel as i32)
                .as_deref(),
            Some("gain a Gold")
        );
        assert_eq!(
            catalog.texts.len(),
            match version.as_str() {
                PREV_2_5_1_VERSION => 889,
                PREV_2_5_0_VERSION => 881,
                _ => 871,
            }
        );
        assert_eq!(catalog.productions.len(), 74);
        assert_eq!(catalog.production("Fortune"), Some("x2"));
        assert!(catalog.text("Village").unwrap().starts_with("|+1 Card|//"));
        assert_eq!(
            catalog
                .card(catalog.ordinal("King's Court").unwrap())
                .unwrap()
                .name,
            "King's Court"
        );
    }
}
