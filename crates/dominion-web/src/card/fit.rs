//! Fitting text into a card's boxes: words wrapped into rows and the largest font size
//! at which they fit. Sizes are in whatever unit the box is given in (the renderer uses
//! `cqw`, a hundredth of the card's width), so a layout holds at every card size.

use super::text::{Line, LineKind, Piece, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Font {
    Body,
    BodyBold,
    BodyItalic,
    /// The numbers on coins, Debt and VP.
    Number,
    Title,
}

impl Font {
    pub fn of(style: Style) -> Font {
        match style {
            Style::Normal => Font::Body,
            Style::Bold => Font::BodyBold,
            Style::Italic => Font::BodyItalic,
        }
    }
}

/// Text widths at a font size of 1.
pub trait Measure {
    fn width(&self, text: &str, font: Font) -> f32;
}

/// Row height of a text line, in ems of its own size.
pub const LINE_HEIGHT: f32 = 1.06;
/// A bonus line's size relative to the text.
pub const BONUS_SCALE: f32 = 1.3;
/// A Treasure's value or a Victory card's VP alone on its line.
pub const HUGE_SCALE: f32 = 2.0;
pub const HUGE_LINE_HEIGHT: f32 = 1.1;
/// The dividing line with its margins.
pub const SEPARATOR_HEIGHT: f32 = 0.8;
/// The space between paragraphs.
pub const GAP: f32 = 0.35;
/// Room above and below the text for icons standing out of their rows.
pub const PADDING: f32 = 0.1;

/// Icon widths in ems, margins included; must agree with cards.css.
pub const COIN_WIDTH: f32 = 1.2;
pub const DEBT_WIDTH: f32 = 1.2;
pub const POTION_WIDTH: f32 = 0.85;
pub const SUN_WIDTH: f32 = 1.1;
pub const SHIELD_WIDTH: f32 = 1.05;

/// Rows are filled to at most this share of the box, for what measuring can't see
/// (kerning, rounding).
const WIDTH_SLACK: f32 = 0.96;
/// Text is laid out to at most this share of its box's height, for rounding.
const HEIGHT_SLACK: f32 = 0.97;

#[derive(Clone, Debug, PartialEq)]
pub struct LaidLine {
    /// `None` for the dividing line.
    pub kind: Option<LineKind>,
    /// A paragraph gap goes before this line.
    pub gap_before: bool,
    pub rows: Vec<Vec<Piece>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextLayout {
    /// The body text's font size.
    pub size: f32,
    pub lines: Vec<LaidLine>,
}

fn scale(kind: Option<LineKind>) -> f32 {
    match kind {
        Some(LineKind::Bonus) => BONUS_SCALE,
        Some(LineKind::Huge) => HUGE_SCALE,
        _ => 1.0,
    }
}

fn row_height(kind: Option<LineKind>) -> f32 {
    match kind {
        Some(LineKind::Huge) => HUGE_SCALE * HUGE_LINE_HEIGHT,
        k => scale(k) * LINE_HEIGHT,
    }
}

fn gap_between(prev: Option<LineKind>, cur: Option<LineKind>) -> bool {
    use LineKind::*;
    match (prev, cur) {
        (Some(Bonus), Some(Bonus)) => false,
        (Some(Huge), _) | (_, Some(Huge)) => false,
        (Some(_), Some(_)) => true,
        _ => false,
    }
}

/// The width of one piece at size 1.
pub fn piece_width(p: &Piece, m: &dyn Measure) -> f32 {
    match p {
        Piece::Text(t, style) => m.width(t, Font::of(*style)),
        Piece::Coin(_) => COIN_WIDTH,
        Piece::Debt(_) => DEBT_WIDTH,
        Piece::Potion => POTION_WIDTH,
        Piece::Sun | Piece::Book => SUN_WIDTH,
        Piece::Vp(n) => {
            SHIELD_WIDTH + n.map_or(0.0, |n| m.width(&n.to_string(), Font::Number) + 0.05)
        }
    }
}

/// Splits pieces into words: what lies between spaces, icons included.
fn words(pieces: &[Piece]) -> Vec<Vec<Piece>> {
    let mut words = vec![];
    let mut cur: Vec<Piece> = vec![];
    for p in pieces {
        match p {
            Piece::Text(t, style) => {
                let mut parts = t.split(' ').peekable();
                while let Some(part) = parts.next() {
                    if !part.is_empty() {
                        cur.push(Piece::Text(part.into(), *style));
                    }
                    if parts.peek().is_some() && !cur.is_empty() {
                        words.push(std::mem::take(&mut cur));
                    }
                }
            }
            p => cur.push(p.clone()),
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn word_width(w: &[Piece], m: &dyn Measure) -> f32 {
    w.iter().map(|p| piece_width(p, m)).sum()
}

/// Joins words into a row, with a space between them carried by the text around it.
fn join(words: &[Vec<Piece>]) -> Vec<Piece> {
    let mut row: Vec<Piece> = vec![];
    for (i, w) in words.iter().enumerate() {
        for (j, p) in w.iter().enumerate() {
            let p = if i > 0 && j == 0 {
                match p {
                    Piece::Text(t, s) => Piece::Text(format!(" {t}"), *s),
                    p => {
                        push(&mut row, Piece::Text(" ".into(), Style::Normal));
                        p.clone()
                    }
                }
            } else {
                p.clone()
            };
            push(&mut row, p);
        }
    }
    row
}

fn push(row: &mut Vec<Piece>, p: Piece) {
    if let (Some(Piece::Text(prev, ps)), Piece::Text(t, s)) = (row.last_mut(), &p)
        && ps == s
    {
        prev.push_str(t);
        return;
    }
    row.push(p);
}

/// Pre-split line with word widths measured once for repeated binary-search checks.
enum PreparedLine {
    Separator {
        gap_before: bool,
    },
    Gap {
        gap_before: bool,
    },
    Text {
        kind: LineKind,
        gap_before: bool,
        words: Vec<Vec<Piece>>,
        widths: Vec<f32>,
        max_word: f32,
    },
}

fn prepare(lines: &[Line], m: &dyn Measure) -> Vec<PreparedLine> {
    let mut out = Vec::with_capacity(lines.len());
    let mut prev = None;
    for line in lines {
        let kind = line.kind();
        let gap_before = !out.is_empty() && gap_between(prev, kind);
        let prepared = match line {
            Line::Separator => PreparedLine::Separator { gap_before },
            Line::Gap => PreparedLine::Gap { gap_before },
            Line::Text { kind, pieces } => {
                let words = words(pieces);
                let mut widths = Vec::with_capacity(words.len());
                let mut max_word = 0.0f32;
                for w in &words {
                    let ww = word_width(w, m);
                    if ww > max_word {
                        max_word = ww;
                    }
                    widths.push(ww);
                }
                PreparedLine::Text {
                    kind: *kind,
                    gap_before,
                    words,
                    widths,
                    max_word,
                }
            }
        };
        out.push(prepared);
        prev = kind;
    }
    out
}

/// Counts wrapped rows for pre-measured word widths without allocating.
fn wrap_count(widths: &[f32], max_word: f32, width: f32, space: f32) -> Option<usize> {
    if max_word > width {
        return None;
    }
    let mut rows = 0usize;
    let mut start = 0usize;
    let mut used = 0.0f32;
    for (i, &ww) in widths.iter().enumerate() {
        if i > start && used + space + ww > width {
            rows += 1;
            start = i;
            used = ww;
        } else {
            used += if i > start { space + ww } else { ww };
        }
    }
    if start < widths.len() || rows == 0 {
        rows += 1;
    }
    Some(rows)
}

/// Materializes wrapped rows for pre-measured words once the winning size is known.
fn wrap_prepared(
    words: &[Vec<Piece>],
    widths: &[f32],
    max_word: f32,
    width: f32,
    space: f32,
) -> Option<Vec<Vec<Piece>>> {
    if max_word > width {
        return None;
    }
    let mut rows = vec![];
    let mut start = 0usize;
    let mut used = 0.0f32;
    for (i, &ww) in widths.iter().enumerate() {
        if i > start && used + space + ww > width {
            rows.push(join(&words[start..i]));
            start = i;
            used = ww;
        } else {
            used += if i > start { space + ww } else { ww };
        }
    }
    if start < words.len() || rows.is_empty() {
        rows.push(join(&words[start..]));
    }
    Some(rows)
}

fn fits_height(
    prepared: &[PreparedLine],
    size: f32,
    width: f32,
    max_height: f32,
    space: f32,
) -> bool {
    let mut height = 2.0 * PADDING * size;
    if height > max_height {
        return false;
    }
    for line in prepared {
        match line {
            PreparedLine::Separator { gap_before } => {
                if *gap_before {
                    height += GAP * size;
                }
                height += SEPARATOR_HEIGHT * size;
            }
            PreparedLine::Gap { gap_before } => {
                if *gap_before {
                    height += GAP * size;
                }
                height += GAP * size;
            }
            PreparedLine::Text {
                kind,
                gap_before,
                widths,
                max_word,
                ..
            } => {
                if *gap_before {
                    height += GAP * size;
                }
                let s = size * scale(Some(*kind));
                let Some(rows) = wrap_count(widths, *max_word, width * WIDTH_SLACK / s, space)
                else {
                    return false;
                };
                height += rows as f32 * row_height(Some(*kind)) * size;
            }
        }
        if height > max_height {
            return false;
        }
    }
    true
}

fn materialize(
    prepared: &[PreparedLine],
    size: f32,
    width: f32,
    space: f32,
) -> Option<Vec<LaidLine>> {
    let mut out = Vec::with_capacity(prepared.len());
    for line in prepared {
        let laid = match line {
            PreparedLine::Separator { gap_before } => LaidLine {
                kind: None,
                gap_before: *gap_before,
                rows: vec![],
            },
            PreparedLine::Gap { gap_before } => LaidLine {
                kind: None,
                gap_before: *gap_before,
                rows: vec![],
            },
            PreparedLine::Text {
                kind,
                gap_before,
                words,
                widths,
                max_word,
            } => {
                let s = size * scale(Some(*kind));
                let rows = wrap_prepared(words, widths, *max_word, width * WIDTH_SLACK / s, space)?;
                LaidLine {
                    kind: Some(*kind),
                    gap_before: *gap_before,
                    rows,
                }
            }
        };
        out.push(laid);
    }
    Some(out)
}

/// The largest body size, up to `max`, at which `lines` fit a `width` × `height` box.
pub fn fit_text(lines: &[Line], width: f32, height: f32, max: f32, m: &dyn Measure) -> TextLayout {
    let prepared = prepare(lines, m);
    let space = m.width(" ", Font::Body);
    let max_height = height * HEIGHT_SLACK;
    if fits_height(&prepared, max, width, max_height, space) {
        let lines = materialize(&prepared, max, width, space).unwrap_or_default();
        return TextLayout { size: max, lines };
    }
    let (mut lo, mut hi) = (0.0f32, max);
    for _ in 0..20 {
        let mid = (lo + hi) / 2.0;
        if fits_height(&prepared, mid, width, max_height, space) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let size = lo.max(max / 1000.0);
    let lines = materialize(&prepared, size, width, space).unwrap_or_default();
    TextLayout { size, lines }
}

/// The size of a one-line `text` in a `width` × `height` box: `fill` of the height,
/// or less if it would be too wide.
pub fn fit_line(
    text: &str,
    font: Font,
    width: f32,
    height: f32,
    fill: f32,
    m: &dyn Measure,
) -> f32 {
    let w = m.width(text, font);
    let by_height = fill * height;
    if w <= 0.0 {
        return by_height;
    }
    by_height.min(width * WIDTH_SLACK / w)
}

/// The heights, in ems of the body size, of dominion.games' dividing line (margins
/// included) and of an empty line.
pub fn online_spacing(landscape: bool) -> (f32, f32) {
    if landscape { (0.4, 0.2) } else { (0.8, 0.4) }
}

/// The body size dominion.games' client sets its own lines (`text::parse_online`) at in
/// a `width` × `height` box, unwrapped: the least of 15% of the height (40% on a
/// landscape), the height over the lines' and the width over the widest line's.
pub fn online_size(
    lines: &[Line],
    width: f32,
    height: f32,
    landscape: bool,
    m: &dyn Measure,
) -> f32 {
    let (separator, gap) = online_spacing(landscape);
    // It measures at 50px, both sums starting at 1px.
    let mut widest = 1.0 / 50.0;
    let mut total = 1.0 / 50.0;
    for line in lines {
        let (w, h) = match line {
            Line::Separator => (0.0, separator),
            Line::Gap => (0.0, gap),
            Line::Text { kind, pieces } => online_extent(*kind, pieces, m),
        };
        widest = f32::max(widest, w);
        total += h;
    }
    let cap = height * if landscape { 0.4 } else { 0.15 };
    cap.min(height / total).min(width / widest)
}

/// A line's width and height as dominion.games measures them: text by its font, VP by
/// its number plus 0.9 of the size, any other icon the size. A huge line's coin makes
/// the line 1.1 times larger, and its VP number is measured at twice its size.
fn online_extent(kind: LineKind, pieces: &[Piece], m: &dyn Measure) -> (f32, f32) {
    let mut s = match kind {
        LineKind::Bonus => BONUS_SCALE,
        LineKind::Huge => HUGE_SCALE,
        LineKind::Heirloom => 0.8,
        LineKind::Normal | LineKind::Italic => 1.0,
    };
    let huge = kind == LineKind::Huge;
    let mut width = 0.0;
    for p in pieces {
        width += match p {
            Piece::Text(t, style) => m.width(t, Font::of(*style)) * s,
            Piece::Vp(n) => {
                let n = n.map(|n| n.to_string()).unwrap_or_default();
                let size = if huge { 2.0 * s } else { s };
                m.width(&n, Font::Number) * size + 0.9 * s
            }
            Piece::Coin(_) | Piece::Debt(_) | Piece::Potion if huge => {
                s *= 1.1;
                s
            }
            _ => s,
        };
    }
    (width, s)
}

/// Rough Times-like widths, for native builds and tests.
pub struct Approx;

impl Measure for Approx {
    fn width(&self, text: &str, font: Font) -> f32 {
        let bold = matches!(font, Font::BodyBold | Font::Number);
        text.chars()
            .map(|c| {
                let w = match c {
                    ' ' => 0.25,
                    'i' | 'j' | 'l' | '\'' | '.' | ',' | ';' | ':' | '!' | '|' => 0.28,
                    'f' | 't' | 'r' | 'I' | '(' | ')' | '-' => 0.35,
                    'm' | 'w' | 'M' | 'W' => 0.8,
                    c if c.is_ascii_uppercase() => 0.68,
                    c if c.is_ascii_digit() => 0.5,
                    _ => 0.48,
                };
                match font {
                    Font::Title => w * 1.25,
                    _ if bold => w * 1.06,
                    _ => w,
                }
            })
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::text::parse;

    fn total_height(l: &TextLayout) -> f32 {
        l.lines
            .iter()
            .map(|line| {
                let gap = if line.gap_before { GAP } else { 0.0 };
                let body = match line.kind {
                    None => SEPARATOR_HEIGHT,
                    k => line.rows.len() as f32 * row_height(k),
                };
                (gap + body) * l.size
            })
            .sum()
    }

    #[test]
    fn short_texts_take_the_largest_size_and_long_ones_shrink_to_fit() {
        let village = fit_text(&parse("+1 Card\n+2 Actions"), 80.0, 49.0, 7.0, &Approx);
        assert_eq!(village.size, 7.0);
        assert_eq!(village.lines.len(), 2);

        let long = "The player to your left takes an extra turn after this one (but not a 2nd extra turn in a row), in which you can see all cards they can and make all decisions for them. Any cards or Debt they would gain on that turn, you gain instead; any cards of theirs that are trashed are set aside and put in their discard pile at end of turn.";
        let l = fit_text(&parse(long), 80.0, 49.0, 7.0, &Approx);
        assert!(l.size < 5.5, "{}", l.size);
        let h = total_height(&l);
        assert!(h <= 49.0 && h > 49.0 * 0.85, "{h}");
        for row in &l.lines[0].rows {
            let w: f32 = row.iter().map(|p| piece_width(p, &Approx)).sum();
            assert!(w * l.size <= 80.0, "{w}");
        }
    }

    #[test]
    fn rows_keep_icons_with_their_punctuation() {
        let l = fit_text(
            &parse("Gain a card costing up to $4."),
            30.0,
            40.0,
            5.0,
            &Approx,
        );
        let rows = &l.lines[0].rows;
        assert!(rows.len() > 1);
        let last = rows.last().unwrap();
        assert_eq!(
            last[last.len() - 2..],
            [Piece::Coin(Some(4)), Piece::Text(".".into(), Style::Normal)]
        );
    }

    #[test]
    fn online_lines_set_the_size_by_the_widest_and_the_total_height() {
        use crate::card::text::parse_online;
        let short = parse_online("|+1 Card|//|+2 Actions|");
        assert_eq!(online_size(&short, 80.0, 49.0, false, &Approx), 49.0 * 0.15);

        let wide = parse_online("A line far too long to fit at the largest size there is.");
        let w: f32 = Approx.width(
            "A line far too long to fit at the largest size there is.",
            Font::Body,
        );
        assert_eq!(online_size(&wide, 80.0, 49.0, false, &Approx), 80.0 / w);

        let tall = parse_online("a//a//a//a//---//a////a//a//a//a//a");
        let lines = 10.0 + 0.8 + 0.4 + 0.02;
        let s = online_size(&tall, 80.0, 49.0, false, &Approx);
        assert!((s - 49.0 / lines).abs() < 1e-4, "{s}");
        let landscape = online_size(&tall, 80.0, 49.0, true, &Approx);
        assert!((landscape - 49.0 / (10.0 + 0.4 + 0.2 + 0.02)).abs() < 1e-4);

        let (w, h) = online_extent(LineKind::Huge, &[Piece::Coin(Some(2))], &Approx);
        assert!((w - 2.2).abs() < 1e-6 && (h - 2.2).abs() < 1e-6);
        let (w, h) = online_extent(LineKind::Huge, &[Piece::Vp(Some(2))], &Approx);
        assert!((w - (4.0 * Approx.width("2", Font::Number) + 1.8)).abs() < 1e-5 && h == 2.0);
    }
}
