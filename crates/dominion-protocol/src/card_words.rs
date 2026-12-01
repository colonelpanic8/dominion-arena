use std::borrow::Cow;

/// A card's plural, as English makes it.
pub fn plural(name: &str) -> String {
    let lower = name.to_lowercase();
    if lower.ends_with('s') {
        name.to_string()
    } else if lower.ends_with('y')
        && !matches!(
            lower.chars().rev().nth(1),
            Some('a' | 'e' | 'i' | 'o' | 'u')
        )
    {
        format!("{}ies", &name[..name.len() - 1])
    } else if lower.ends_with("ch") || lower.ends_with("sh") || lower.ends_with('x') {
        format!("{name}es")
    } else {
        format!("{name}s")
    }
}

/// "a Copper", "an Estate".
pub fn with_article(name: &str) -> String {
    let vowel = name
        .chars()
        .next()
        .is_some_and(|c| "AEIOUaeiou".contains(c));
    format!("{} {name}", if vowel { "an" } else { "a" })
}

/// Expand the article (`[^nGold]`) and plural (`[^pEstate]`) forms in official labels.
pub fn expand_card_name_forms(text: &str) -> Cow<'_, str> {
    const OPEN: &str = "[^";
    if !text.contains(OPEN) {
        return Cow::Borrowed(text);
    }

    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, tag)) = rest.split_once(OPEN) {
        out.push_str(before);
        if let Some((form, after)) = tag.split_once(']')
            && !form.contains('[')
        {
            match form.as_bytes() {
                [b'n', ..] if form.len() > 1 => {
                    let name = &form[1..];
                    // Some labels already include the article, e.g. Trader's reaction.
                    if before.ends_with(' ')
                        && matches!(
                            before.split_whitespace().next_back(),
                            Some("a" | "an" | "A" | "An")
                        )
                    {
                        out.push_str(name);
                    } else {
                        out.push_str(&with_article(name));
                    }
                    rest = after;
                    continue;
                }
                [b'p', ..] if form.len() > 1 => {
                    out.push_str(&plural(&form[1..]));
                    rest = after;
                    continue;
                }
                _ => {}
            }
        }
        out.push_str(OPEN);
        rest = tag;
    }
    out.push_str(rest);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_official_card_name_forms_in_action_labels() {
        for (label, expected) in [
            ("Tunnel: gain [^nGold]", "Tunnel: gain a Gold"),
            (
                "gain [^nDuchy] or 3 [^pEstate]",
                "gain a Duchy or 3 Estates",
            ),
            ("gain [^nEstate] (1/2)", "gain an Estate (1/2)"),
            (
                "Exchange Copper for a [^nSilver]",
                "Exchange Copper for a Silver",
            ),
            (
                "Reveal [Moat] [^xGold] [^n] [^pSilver",
                "Reveal [Moat] [^xGold] [^n] [^pSilver",
            ),
        ] {
            assert_eq!(expand_card_name_forms(label), expected);
        }
    }
}
