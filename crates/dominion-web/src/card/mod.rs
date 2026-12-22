//! Cards drawn the way dominion.games draws them: a frame template chosen by type, the
//! art, and the name, cost, type line and rules text set over them. Without the asset
//! cache the same layout is drawn in CSS.
//!
//! A card fills its container's width and keeps its aspect ratio
//! ([`aspect_ratio`]); everything inside scales with that width.

pub mod fit;
pub mod layout;
pub mod measure;
pub mod text;

use crate::app::use_cards;
use crate::assets::{AssetDb, url, use_assets};
use crate::platform;
use dioxus::prelude::*;
use dominion_protocol::AgentView;
use dominion_protocol::api::{CardCost, CardInfo};
use fit::{Font, Measure, fit_line, fit_text};
use layout::{Rect, Shape};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use text::{Line, LineKind, Piece, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardSize {
    /// The whole card.
    Full,
    /// A Supply pile on the table: art, name and cost.
    Mini,
    /// A one-line strip: name and cost.
    Micro,
}

impl CardSize {
    fn class(self) -> &'static str {
        match self {
            CardSize::Full => "dc-full",
            CardSize::Mini => "dc-mini",
            CardSize::Micro => "dc-micro",
        }
    }
}

/// Height over width of `card` drawn at `size` (landscapes are wider than tall).
pub fn aspect_ratio(card: Option<&CardInfo>, size: CardSize) -> f32 {
    layout::ratio(card.is_some_and(layout::is_landscape), size)
}

/// Whether a card is drawn horizontally: Events, Landmarks, Boons, Hexes, ...
pub fn is_landscape(card: &CardInfo) -> bool {
    layout::is_landscape(card)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Price {
    coins: u32,
    potions: u32,
    debt: u32,
}

/// What a card's cost box shows: `cost` in place of the printed cost, and nothing for a
/// card with none printed (Landmarks, Ways, Boons, ...), whatever `cost` says.
fn price(cost: Option<dominion_protocol::Cost>, printed: Option<CardCost>) -> Option<Price> {
    let printed = printed?;
    Some(match cost {
        Some(c) => Price {
            coins: c.coins,
            potions: c.potions,
            debt: c.debt,
        },
        None => Price {
            coins: printed.coins,
            potions: printed.potions,
            debt: printed.debt,
        },
    })
}

/// The game's public changes to the type lines of cards on the table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveTypes {
    estate: Option<Vec<String>>,
    action_treasures: bool,
    curse: Option<Vec<String>>,
}

impl LiveTypes {
    pub fn from_view(view: &AgentView) -> Self {
        let action_pile = |name| {
            view.supply
                .iter()
                .find(|p| p.card == name && p.types.iter().any(|t| t == "Action"))
        };
        Self {
            estate: action_pile("Estate").map(|p| p.types.clone()),
            action_treasures: action_pile("Copper").is_some()
                || view
                    .landscapes
                    .iter()
                    .any(|l| l.card == "Enlightenment" && l.active.unwrap_or(l.suns == Some(0))),
            curse: action_pile("Curse").map(|p| p.types.clone()),
        }
    }

    pub fn added_types(&self, info: &CardInfo) -> Vec<&str> {
        let has = |kind: &str| info.types.iter().any(|t| t == kind);
        if info.name == "Curse" {
            self.curse
                .iter()
                .flatten()
                .map(String::as_str)
                .filter(|t| !has(t))
                .collect()
        } else if self.action_treasures && has("Treasure") && !has("Action") {
            vec!["Action"]
        } else {
            vec![]
        }
    }
}

#[derive(Clone, Copy)]
pub struct CardTypeContext(pub Memo<LiveTypes>);

/// dominion.games' text for an Estate that is an Action (its `INHERITANCE_INSTRUCTIONS`).
const INHERITED_ESTATE_TEXT: &str = "Play the card with//your Estate token,//leaving it there.";

/// The card whose frame and boxes an Estate that is an Action is drawn with.
const INHERITED_ESTATE_FRAME: &str = "Mill";

/// `info` as an Estate with `types` is drawn.
fn inherited_estate(info: CardInfo, types: Vec<String>) -> CardInfo {
    CardInfo {
        types,
        basic: false,
        text: INHERITED_ESTATE_TEXT.replace("//", " "),
        online_text: Some(INHERITED_ESTATE_TEXT.into()),
        ..info
    }
}

/// One card. `cost` replaces the printed cost (cost reducers). `class` is added to the
/// card's root, for highlighting; `children` are drawn over the card (count badges,
/// tokens), in a layer covering it.
#[component]
pub fn CardView(
    name: String,
    size: CardSize,
    /// The cost to print, when it differs from the printed one (cost reducers).
    cost: Option<dominion_protocol::Cost>,
    #[props(default)] class: String,
    /// A pile's name, moved right to clear its count badge in the top left corner.
    #[props(default)]
    shifted: bool,
    /// A Supply pile's markers (Bane, Split, ...): its mini card prints them, then the
    /// types its cards show on a pile (Attack, ...), as dominion.games does.
    #[props(default)]
    pile: Option<Vec<String>>,
    /// The Trait on a Supply pile, drawn across the top of its mini card.
    #[props(default)]
    attached: Option<String>,
    /// A Trait drawn across its pile (`attached`): its name fills the strip.
    #[props(default)]
    inset: bool,
    /// A name to print instead of the card's own (a Boon or Hex deck's strip).
    #[props(default)]
    title: Option<String>,
    /// Turned towards the player across the table, as dominion.games turns the active
    /// opponent's cards: the frame upside down, the name and type line swapped, the art,
    /// cost and words upright and the text left off.
    #[props(default)]
    inverted: bool,
    /// Art to draw instead of the card's own, as a path in the asset cache (the Pig on a
    /// card Enchantress replaced the instructions of).
    #[props(default)]
    art: Option<String>,
    #[props(default = VNode::empty())] children: Element,
) -> Element {
    let cards = use_cards();
    let info = cards.get(&name);
    let is_landscape = info.is_some_and(layout::is_landscape);
    let ratio = layout::ratio(is_landscape, size);
    let landscape = if is_landscape {
        "dc-landscape"
    } else {
        "dc-portrait"
    };
    rsx! {
        div {
            class: "dc-card {size.class()} {landscape} {class}",
            style: "aspect-ratio: {1.0 / ratio};",
            "data-card": "{name}",
            CardFace {
                name: name.clone(),
                size,
                cost,
                shifted,
                pile,
                attached,
                inset,
                title,
                inverted,
                art,
            }
            div { class: "dc-overlay", {children} }
        }
    }
}

/// The card face itself, kept free of `Element` props so Dioxus skips re-rendering it
/// whenever only the surrounding wrapper or overlay changes (hover movement, selection).
#[component]
fn CardFace(
    name: String,
    size: CardSize,
    cost: Option<dominion_protocol::Cost>,
    shifted: bool,
    pile: Option<Vec<String>>,
    attached: Option<String>,
    inset: bool,
    title: Option<String>,
    inverted: bool,
    art: Option<String>,
) -> Element {
    let cards = use_cards();
    let assets = use_assets();
    let live_types = try_use_context::<CardTypeContext>().map(|ctx| ctx.0());
    let estate = live_types
        .as_ref()
        .filter(|_| name == "Estate")
        .and_then(|types| types.estate.clone());
    let frame = estate.is_some().then_some(INHERITED_ESTATE_FRAME);
    let info = cards.get(&name).map(|info| match estate {
        Some(types) => Cow::Owned(inherited_estate(info.clone(), types)),
        None => Cow::Borrowed(info),
    });
    let price = price(cost, info.as_ref().and_then(|c| c.cost));
    let m = measure::measurer(assets.fonts);
    match info.as_deref() {
        Some(info) => draw(
            info,
            size,
            price,
            Placing {
                shifted,
                pile: pile.as_deref(),
                attached: attached.as_deref().filter(|_| size == CardSize::Mini),
                inset,
                title: title.as_deref(),
                inverted: inverted && size == CardSize::Full,
                art: art.as_deref(),
                frame,
                added_types: &live_types
                    .as_ref()
                    .map(|t| t.added_types(info))
                    .unwrap_or_default(),
            },
            &assets,
            m.as_ref(),
        ),
        None => draw_unknown(&name, size, &assets, m.as_ref()),
    }
}

/// A face-down card.
#[component]
pub fn CardBack(size: CardSize) -> Element {
    let assets = use_assets();
    let ratio = layout::ratio(false, size);
    let image = match size {
        CardSize::Full => assets.file_url("images/cards/templates/back.jpg"),
        CardSize::Mini => assets.file_url("images/cards/templates/back-mini.jpg"),
        CardSize::Micro => None,
    };
    rsx! {
        div {
            class: "dc-card dc-back {size.class()}",
            style: "aspect-ratio: {1.0 / ratio};",
            div { class: "dc-bg" }
            if let Some(src) = image {
                img { class: "dc-back-img", src, loading: "lazy", alt: "" }
            } else {
                div { class: "dc-back-fallback" }
            }
        }
    }
}

const HOVER_WIDTH: f64 = 280.0;
const HOVER_LANDSCAPE_WIDTH: f64 = 420.0;

/// Shows the full card beside the pointer while it is over `children`.
#[component]
pub fn CardHover(name: String, children: Element) -> Element {
    let mut at = use_signal(|| None::<(f64, f64)>);
    let place = move |e: MouseEvent| {
        let p = e.client_coordinates();
        let next = Some((p.x.round(), p.y.round()));
        if *at.peek() != next {
            at.set(next);
        }
    };
    rsx! {
        span {
            class: "dc-hover",
            onmouseenter: place,
            onmousemove: place,
            onmouseleave: move |_| {
                if at.peek().is_some() {
                    at.set(None);
                }
            },
            {children}
            CardHoverPopup { name, at }
        }
    }
}

/// Isolated popup layer so pointer movement only updates popup coordinates and never
/// re-renders `CardHover`'s children.
#[component]
fn CardHoverPopup(name: String, at: Signal<Option<(f64, f64)>>) -> Element {
    let Some((x, y)) = *at.read() else {
        return rsx! {};
    };
    let cards = use_cards();
    let landscape = cards.get(&name).is_some_and(layout::is_landscape);
    let width = if landscape {
        HOVER_LANDSCAPE_WIDTH
    } else {
        HOVER_WIDTH
    };
    let height = width * layout::ratio(landscape, CardSize::Full) as f64;
    let (vw, vh) = platform::viewport();
    let margin = 8.0;
    let mut left = x + 18.0;
    if left + width > vw - margin {
        left = x - 18.0 - width;
    }
    let left = left.min(vw - width - margin).max(margin);
    let top = (y - height / 2.0).min(vh - height - margin).max(margin);
    let style = format!("left:{left:.0}px;top:{top:.0}px;width:{width:.0}px;");
    rsx! {
        div { class: "dc-hover-card", style,
            CardView { name, size: CardSize::Full }
        }
    }
}

fn set_slug(set: &str) -> String {
    let mut slug = String::new();
    for c in set.chars() {
        if c.is_alphanumeric() {
            slug.extend(c.to_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    slug.trim_end_matches('-').to_string()
}

fn title_text(name: &str, assets: &AssetDb) -> String {
    if assets.has_title_font() {
        name.to_string()
    } else {
        name.to_uppercase()
    }
}

fn draw_unknown(name: &str, size: CardSize, assets: &AssetDb, m: &dyn Measure) -> Element {
    let shape = Shape::plain();
    let ratio = shape.ratio(size);
    let name_box = shape.name(size);
    let title = title_text(name, assets);
    let fill = match size {
        CardSize::Micro => 0.8,
        CardSize::Full if shape.landscape => 0.9,
        _ => 0.7,
    };
    let name_size = fit_line(
        &title,
        Font::Title,
        name_box.width_cqw(),
        name_box.height_cqw(ratio),
        fill,
        m,
    );
    rsx! {
        div { class: "dc-bg" }
        div {
            class: "dc-frame",
            style: "{shape.template(size).css()}background:{layout::frame_background(&[])};",
        }
        if let Some(art) = shape.art(size) {
            div { class: "dc-art-ph", style: art.css() }
        }
        {name_node(&title, name_box, name_size, false)}
    }
}

fn name_node(title: &str, rect: Rect, size: f32, light: bool) -> Element {
    let color = if light { "dc-light" } else { "" };
    rsx! {
        div { class: "dc-name {color}", style: rect.css(),
            span { style: "font-size:{size:.3}cqw;", "{title}" }
        }
    }
}

/// Where a card lies, as far as its face shows it (`CardView`'s props of that name).
struct Placing<'a> {
    shifted: bool,
    pile: Option<&'a [String]>,
    attached: Option<&'a str>,
    inset: bool,
    title: Option<&'a str>,
    inverted: bool,
    art: Option<&'a str>,
    /// The card whose frame templates to draw instead of this one's own.
    frame: Option<&'a str>,
    /// Additional live types printed on the existing card face.
    added_types: &'a [&'a str],
}

/// Cached parsed and fitted rules text for a full-size upright card at one font generation.
struct CachedFullText {
    online_source: Option<String>,
    text_source: String,
    basic: bool,
    landscape: bool,
    heirloom: bool,
    body: Rc<FullText>,
}

struct FullText {
    online: Option<(Rect, f32, Vec<Line>)>,
    text_layout: Option<(Rect, fit::TextLayout)>,
    heirloom_layout: Option<(Rect, fit::TextLayout)>,
}

type FullTextCache = (u32, HashMap<String, [Option<CachedFullText>; 2]>);

thread_local! {
    static FULL_TEXT_CACHE: RefCell<FullTextCache> = RefCell::new((0, HashMap::new()));
}

fn full_text_layout(
    info: &CardInfo,
    shape: &Shape,
    ratio: f32,
    inherited: bool,
    font_gen: u32,
    m: &dyn Measure,
) -> Rc<FullText> {
    let slot = usize::from(inherited);
    FULL_TEXT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.0 != font_gen {
            cache.0 = font_gen;
            cache.1.clear();
        }
        if let Some(entry) = cache
            .1
            .get(info.name.as_str())
            .and_then(|slots| slots[slot].as_ref())
            .filter(|e| {
                e.basic == shape.basic
                    && e.landscape == shape.landscape
                    && e.heirloom == shape.heirloom
                    && e.online_source == info.online_text
                    && e.text_source == info.text
            })
        {
            return Rc::clone(&entry.body);
        }
        // dominion.games' own lines where the server has them, else the official text wrapped.
        let online = info
            .online_text
            .as_deref()
            .filter(|t| !shape.basic && !t.is_empty())
            .map(|t| {
                let lines = text::parse_online(t);
                let rect = shape.online_text();
                let s = fit::online_size(
                    &lines,
                    rect.width_cqw(),
                    rect.height_cqw(ratio),
                    shape.landscape,
                    m,
                );
                (rect, s, lines)
            });
        let lines = match online {
            Some(_) => vec![],
            None => text::parse(&info.text),
        };
        let (heirloom, body): (Vec<Line>, Vec<Line>) = lines
            .into_iter()
            .partition(|l| l.kind() == Some(LineKind::Heirloom));
        let text_layout = match shape.text() {
            Some(rect) if !body.is_empty() => {
                let max = rect.height_cqw(ratio) * if shape.landscape { 0.37 } else { 0.15 };
                Some((
                    rect,
                    fit_text(&body, rect.width_cqw(), rect.height_cqw(ratio), max, m),
                ))
            }
            _ => None,
        };
        let heirloom_layout = match heirloom.first() {
            Some(line) if !shape.landscape => {
                let rect = shape.heirloom_band();
                let l = fit_text(
                    std::slice::from_ref(line),
                    rect.width_cqw(),
                    rect.height_cqw(ratio),
                    rect.height_cqw(ratio) * 0.8,
                    m,
                );
                Some((rect, l))
            }
            _ => None,
        };
        let result = Rc::new(FullText {
            online,
            text_layout,
            heirloom_layout,
        });
        cache.1.entry(info.name.clone()).or_insert([None, None])[slot] = Some(CachedFullText {
            online_source: info.online_text.clone(),
            text_source: info.text.clone(),
            basic: shape.basic,
            landscape: shape.landscape,
            heirloom: shape.heirloom,
            body: Rc::clone(&result),
        });
        result
    })
}

fn draw(
    info: &CardInfo,
    size: CardSize,
    price: Option<Price>,
    placing: Placing<'_>,
    assets: &AssetDb,
    m: &dyn Measure,
) -> Element {
    let Placing {
        shifted,
        pile,
        attached,
        inset,
        title,
        inverted,
        art: art_instead,
        frame,
        added_types,
    } = placing;
    let shape = Shape::of(info);
    let inverted = inverted && !shape.landscape;
    let ratio = shape.ratio(size);
    let files = assets.card(&info.name);
    let frames = frame.map_or(files, |f| assets.card(f));
    let (art, template) = match size {
        CardSize::Full => (
            files.and_then(|f| f.art.as_deref()),
            frames.and_then(|f| f.template.as_deref()),
        ),
        CardSize::Mini => (
            files.and_then(|f| f.mini_art.as_deref().or(f.art.as_deref())),
            frames.and_then(|f| f.mini_template.as_deref()),
        ),
        CardSize::Micro => (None, frames.and_then(|f| f.micro_template.as_deref())),
    };
    let art = art_instead.filter(|_| size != CardSize::Micro).or(art);
    // A pile with a Trait has its frame with room for it, where the cache has one.
    let trait_template = attached
        .and(template)
        .and_then(|t| t.strip_suffix(".webp"))
        .map(|t| format!("{t}-trait.webp"))
        .filter(|t| assets.has(t));
    let template = trait_template.as_deref().or(template);
    let fallback = template.is_none();
    let dark_band = template.is_some_and(|t| t.ends_with("-learning.webp"));
    let template_box = shape.template(size);
    let title = title_text(title.unwrap_or(&info.name), assets);
    let mut name_box = shape.name(size);
    // Beside a count: upstream's "shifted-name" box.
    if shifted && (size == CardSize::Micro || (size == CardSize::Mini && !shape.landscape)) {
        name_box.x = 0.24;
        name_box.w = 0.68;
    }
    if attached.is_some() && !shape.landscape {
        name_box.y = 0.16;
        name_box.h = 0.12;
    }
    if inset && size == CardSize::Micro {
        name_box = layout::ATTACHED_NAME;
    }
    if inverted {
        name_box = layout::INVERTED_NAME.flipped_from(name_box);
    }
    // Upstream prints no cost on a micro card.
    let price = price.filter(|_| size != CardSize::Micro);
    let fill = match size {
        CardSize::Micro => 0.8,
        CardSize::Full if shape.landscape => 0.9,
        _ => 0.7,
    };
    let name_size = fit_line(
        &title,
        Font::Title,
        name_box.width_cqw(),
        name_box.height_cqw(ratio),
        fill,
        m,
    );
    let light_title = match size {
        CardSize::Mini if shape.landscape => false,
        _ => shape.dark_title,
    };
    let corner_types = shape.landscape && size == CardSize::Full;
    let types = shape.types(size).map(|rect| {
        let rect = if inverted {
            layout::INVERTED_TYPES.flipped_from(rect)
        } else {
            rect
        };
        let printed = layout::type_line(info);
        let line = if added_types.is_empty() {
            printed
        } else {
            format!("{} - {printed}", added_types.join(" - "))
        };
        let line = title_text(&line, assets);
        let s = fit_line(
            &line,
            Font::Title,
            rect.width_cqw(),
            rect.height_cqw(ratio),
            if corner_types { 0.75 } else { 0.6 },
            m,
        );
        (rect, line, s)
    });
    // Printed types only: dominion.games leaves what a card gains in play (Enlightenment's
    // Action) off its pile's strip.
    let pile_types = pile.filter(|_| size == CardSize::Mini).and_then(|markers| {
        let rect = shape.pile_types()?;
        if markers.is_empty() {
            return None;
        }
        let line = title_text(&markers.join("/"), assets);
        let s = fit_line(
            &line,
            Font::Title,
            rect.width_cqw(),
            rect.height_cqw(ratio),
            0.6,
            m,
        );
        Some((rect, line, s))
    });
    let full_text = (size == CardSize::Full && !inverted)
        .then(|| full_text_layout(info, &shape, ratio, frame.is_some(), assets.fonts, m));
    let cost = price.map(|p| (shape.cost(size), p));
    // dominion.games' own list where the server has it, else the basic Treasures'.
    let production = (size == CardSize::Full && !inverted)
        .then(|| match &info.online_production {
            Some(p) => Some(p.clone()),
            None if shape.basic && shape.treasure_only => Some(if info.potions > 0 {
                "P".to_string()
            } else {
                info.coins.to_string()
            }),
            None => None,
        })
        .flatten();
    let symbol =
        (size == CardSize::Full && shape.basic && art.is_none()).then(|| basic_symbol(info));
    let set_icon = (size == CardSize::Full)
        .then(|| {
            let slug = set_slug(&info.set);
            // dominion.games marks the cards second editions removed, but for Base's and
            // Intrigue's, as "deprecated".
            let slug = if info.removed && !matches!(slug.as_str(), "base" | "intrigue") {
                "deprecated".to_string()
            } else {
                slug
            };
            assets.file_url(&format!("images/elements/{slug}-small.png"))
        })
        .flatten();
    let colors = layout::colors(info);
    let frame_bg = layout::frame_background(&colors);
    let dark = if shape.dark_text { "dc-dark" } else { "" };
    rsx! {
        div { class: "dc-bg" }
        if fallback {
            div {
                class: "dc-frame {dark}",
                class: if inverted { "dc-inverted" },
                style: "{template_box.css()}background:{frame_bg};",
            }
            if let (CardSize::Full, Some(rect)) = (size, shape.text()) {
                div { class: "dc-fb-panel {dark}", style: rect.css() }
            }
        }
        if let Some(rect) = shape.art(size).map(|r| if inverted { r.flipped() } else { r }) {
            if let Some(src) = art {
                img {
                    class: "dc-art",
                    src: url(src),
                    loading: "lazy",
                    alt: "",
                    style: rect.css(),
                }
            } else {
                div { class: "dc-art-ph", style: rect.css(),
                    if let Some(sym) = symbol {
                        div { class: "dc-symbol", {sym} }
                    }
                }
            }
        }
        if let Some(src) = template {
            img {
                class: "dc-template",
                class: if inverted { "dc-inverted" },
                src: url(src),
                loading: "lazy",
                alt: "",
                style: template_box.css(),
            }
        }
        {name_node(&title, name_box, name_size, light_title)}
        if let Some(t) = attached {
            // A frame made for a Trait has its banner: the Trait's name alone goes on it.
            div {
                class: "dc-attached",
                class: if trait_template.is_some() { "dc-on-banner" },
                style: layout::ATTACHED.css(),
                CardView { name: t.to_string(), size: CardSize::Micro, inset: true }
            }
        }
        if let Some((rect, line, s)) = types {
            div {
                class: if corner_types { "dc-types dc-corner" } else { "dc-types" },
                class: if light_title && !corner_types { "dc-light" },
                style: rect.css(),
                span { style: "font-size:{s:.3}cqw;", "{line}" }
            }
        }
        if let Some((rect, line, s)) = pile_types {
            div {
                class: "dc-types dc-pile-types",
                class: if light_title { "dc-light" },
                style: rect.css(),
                span { style: "font-size:{s:.3}cqw;", "{line}" }
            }
        }
        if let Some(ft) = full_text.as_deref() {
            if let Some((rect, s, lines)) = &ft.online {
                {online_text_node(*rect, *s, lines, shape.landscape, shape.dark_text, dark_band)}
            }
            if let Some((rect, l)) = &ft.text_layout {
                {text_node(*rect, l, shape.dark_text, "dc-text")}
            }
            if let Some((rect, l)) = &ft.heirloom_layout {
                {text_node(*rect, l, dark_band, "dc-text dc-heirloom")}
            }
        }
        if let Some((rect, p)) = cost {
            div {
                class: "dc-cost-box",
                style: "{rect.css()}font-size:{rect.height_cqw(ratio):.3}cqw;",
                {cost_node(p)}
            }
        }
        if let Some(made) = production {
            for (i, rect) in shape.production().into_iter().enumerate() {
                div {
                    key: "{i}",
                    class: "dc-cost-box",
                    style: "{rect.css()}font-size:{rect.height_cqw(ratio):.3}cqw;",
                    if made == "P" {
                        span { class: "dc-cost",
                            span { class: "dc-i dc-potion" }
                        }
                    } else {
                        span { class: "dc-cost",
                            span { class: "dc-i dc-coin", "{made}" }
                        }
                    }
                }
            }
        }
        if let Some(src) = set_icon {
            img {
                class: "dc-set",
                src,
                loading: "lazy",
                alt: "",
                style: shape.set_icon().css_whole_px(),
            }
        }
    }
}

/// What a basic card shows when its art (which carries it) is missing.
fn basic_symbol(info: &CardInfo) -> Element {
    if info.potions > 0 {
        rsx! { span { class: "dc-i dc-potion" } }
    } else if info.types.iter().any(|t| t == "Treasure") {
        rsx! { span { class: "dc-i dc-coin", "{info.coins}" } }
    } else {
        rsx! {
            span { class: "dc-vp",
                span { class: "dc-vp-n", "{info.vp}" }
                span { class: "dc-i dc-shield" }
            }
        }
    }
}

/// A cost as dominion.games draws it: no mark for a variable cost or overpaying.
fn cost_node(p: Price) -> Element {
    let coin = p.coins > 0 || (p.potions == 0 && p.debt == 0);
    rsx! {
        span { class: "dc-cost",
            if coin {
                span { class: "dc-i dc-coin", "{p.coins}" }
            }
            if p.potions > 0 {
                span { class: "dc-i dc-potion",
                    if p.potions > 1 {
                        "{p.potions}"
                    }
                }
            }
            if p.debt > 0 {
                span { class: "dc-i dc-debt", "{p.debt}" }
            }
        }
    }
}

fn text_node(rect: Rect, l: &fit::TextLayout, dark: bool, class: &str) -> Element {
    let dark = if dark { "dc-light" } else { "" };
    rsx! {
        div { class: "{class} {dark}", style: rect.css(),
            div { class: "dc-text-inner", style: "font-size:{l.size:.3}cqw;",
                for (i, line) in l.lines.iter().enumerate() {
                    if line.gap_before {
                        div { key: "g{i}", class: "dc-gap" }
                    }
                    if line.kind.is_none() {
                        div { key: "s{i}", class: "dc-sep" }
                    }
                    for (j, row) in line.rows.iter().enumerate() {
                        div { key: "r{i}-{j}", class: "dc-row {row_class(line.kind)}",
                            for p in row.iter() {
                                {piece_node(p)}
                            }
                        }
                    }
                }
            }
        }
    }
}

/// dominion.games' own lines, drawn as its TextLayer draws them: centred, one block per
/// piece, each line unbroken.
fn online_text_node(
    rect: Rect,
    size: f32,
    lines: &[Line],
    landscape: bool,
    light: bool,
    light_band: bool,
) -> Element {
    let (separator, gap) = fit::online_spacing(landscape);
    rsx! {
        div { class: "dc-ol", class: if light { "dc-light" }, style: rect.css(),
            div { class: "dc-ol-lines", style: "font-size:{size:.3}cqw;",
                for (i, line) in lines.iter().enumerate() {
                    match line {
                        Line::Separator => rsx! {
                            div {
                                key: "{i}",
                                class: "dc-ol-line dc-ol-sep",
                                style: "height:{0.2 * separator:.3}em;margin:{0.5 * separator:.3}em 0 {0.3 * separator:.3}em;",
                            }
                        },
                        Line::Gap => rsx! {
                            div { key: "{i}", class: "dc-ol-line", style: "height:{gap}em;" }
                        },
                        Line::Text { kind, pieces } => rsx! {
                            div {
                                key: "{i}",
                                class: "dc-ol-line {online_line_class(*kind)}",
                                class: if light_band && *kind == LineKind::Heirloom { "dc-light" },
                                for p in pieces.iter() {
                                    {online_block(p)}
                                }
                            }
                        },
                    }
                }
            }
        }
    }
}

fn online_line_class(kind: LineKind) -> &'static str {
    match kind {
        LineKind::Normal => "",
        LineKind::Bonus => "dc-ol-bold",
        LineKind::Huge => "dc-ol-huge",
        LineKind::Italic => "dc-ol-italic",
        LineKind::Heirloom => "dc-ol-heirloom",
    }
}

fn online_block(p: &Piece) -> Element {
    let (left, right) = text::block_margins(p);
    let margins = match (left, right) {
        (true, true) => "",
        (false, true) => "dc-nl",
        (true, false) => "dc-nr",
        (false, false) => "dc-nl dc-nr",
    };
    let n = |v: &Option<u32>| v.map(|v| v.to_string()).unwrap_or_default();
    match p {
        Piece::Text(t, style) => {
            let style = match style {
                Style::Normal => "",
                Style::Bold => "dc-b",
                Style::Italic => "dc-it",
            };
            rsx! { span { class: "dc-ol-block {margins} {style}", "{t}" } }
        }
        Piece::Coin(v) => rsx! {
            span { class: "dc-ol-block {margins}",
                span { class: "dc-ol-cost",
                    span { class: "dc-i dc-coin", "{n(v)}" }
                }
            }
        },
        Piece::Debt(v) => rsx! {
            span { class: "dc-ol-block {margins}",
                span { class: "dc-ol-cost",
                    span { class: "dc-i dc-debt", "{n(v)}" }
                }
            }
        },
        Piece::Potion => rsx! {
            span { class: "dc-ol-block {margins}",
                span { class: "dc-ol-cost",
                    span { class: "dc-i dc-potion" }
                }
            }
        },
        Piece::Vp(v) => rsx! {
            span { class: "dc-ol-vp",
                span { class: "dc-ol-vp-n",
                    if let Some(v) = v {
                        "{v}"
                    }
                }
                span { class: "dc-i dc-shield" }
            }
        },
        Piece::Sun => rsx! { span { class: "dc-i dc-sun" } },
        Piece::Book => rsx! { span { class: "dc-i dc-book" } },
    }
}

fn row_class(kind: Option<LineKind>) -> &'static str {
    match kind {
        Some(LineKind::Bonus) => "dc-bonus",
        Some(LineKind::Huge) => "dc-huge",
        Some(LineKind::Italic) | Some(LineKind::Heirloom) => "dc-italic",
        _ => "",
    }
}

fn piece_node(p: &Piece) -> Element {
    let n = |v: &Option<u32>| v.map(|v| v.to_string()).unwrap_or_default();
    match p {
        Piece::Text(t, style) => {
            let class = match style {
                Style::Normal => "",
                Style::Bold => "dc-b",
                Style::Italic => "dc-it",
            };
            rsx! { span { class, "{t}" } }
        }
        Piece::Coin(v) => rsx! { span { class: "dc-i dc-coin", "{n(v)}" } },
        Piece::Debt(v) => rsx! { span { class: "dc-i dc-debt", "{n(v)}" } },
        Piece::Potion => rsx! { span { class: "dc-i dc-potion" } },
        Piece::Sun => rsx! { span { class: "dc-i dc-sun" } },
        Piece::Book => rsx! { span { class: "dc-i dc-book" } },
        Piece::Vp(v) => rsx! {
            span { class: "dc-vp",
                if let Some(v) = v {
                    span { class: "dc-vp-n", "{v}" }
                }
                span { class: "dc-i dc-shield" }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Price, price, set_slug};
    use dominion_protocol::{Cost, api::CardCost};

    #[test]
    fn set_names_become_icon_slugs() {
        assert_eq!(set_slug("Dark Ages"), "dark-ages");
        assert_eq!(set_slug("Cornucopia & Guilds"), "cornucopia-guilds");
        assert_eq!(set_slug("Base"), "base");
    }

    #[test]
    fn only_a_card_with_a_printed_cost_shows_one() {
        let zero = Cost {
            coins: 0,
            potions: 0,
            debt: 0,
        };
        assert_eq!(price(Some(zero.clone()), None), None);
        assert_eq!(price(None, None), None);
        let printed = CardCost {
            coins: 5,
            potions: 0,
            debt: 0,
        };
        let shown = |coins| Price {
            coins,
            potions: 0,
            debt: 0,
        };
        assert_eq!(price(None, Some(printed)), Some(shown(5)));
        assert_eq!(price(Some(zero), Some(printed)), Some(shown(0)));
    }
}
