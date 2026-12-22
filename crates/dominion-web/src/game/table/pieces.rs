//! The table's building blocks: a card or pile that can be a target, badges, card names
//! that open the study view, and the study view itself.

use super::layout::Rect;
use super::{Mark, Popup, use_table};
use crate::app::use_cards;
use crate::assets::use_assets;
use crate::card::{CardBack, CardHover, CardSize, CardView};
use crate::cards::CardDb;
use crate::game::board::Badge;
use crate::platform;
use dioxus::prelude::*;
use dominion_protocol::Cost;
use std::cell::Cell;
use std::rc::Rc;

/// A player's colour, by seat.
pub fn seat_class(seat: u8) -> String {
    format!("dt-p{}", seat % 6)
}

const CUBES: [&str; 6] = ["red", "blue", "green", "yellow", "orange", "purple"];

pub fn cube_icon(seat: u8) -> String {
    format!("images/cubes/cube_{}.png", CUBES[usize::from(seat % 6)])
}

/// The class colouring a card's name by its types, as the log does: the first of
/// Victory, Event, Duration, Reserve, Treasure, Reaction, Curse, Hex, Boon, State,
/// Project, Artifact, Landmark, Way, Trait and Prophecy it is, else white.
pub fn type_class(cards: &CardDb, name: &str) -> &'static str {
    let Some(c) = cards.get(name) else {
        return "dt-t-none";
    };
    let is = |t: &str| c.types.iter().any(|x| x == t);
    [
        ("Victory", "dt-t-victory"),
        ("Event", "dt-t-event"),
        ("Duration", "dt-t-duration"),
        ("Reserve", "dt-t-reserve"),
        ("Treasure", "dt-t-treasure"),
        ("Reaction", "dt-t-reaction"),
        ("Curse", "dt-t-curse"),
        ("Hex", "dt-t-hex"),
        ("Boon", "dt-t-boon"),
        ("State", "dt-t-state"),
        ("Project", "dt-t-project"),
        ("Artifact", "dt-t-artifact"),
        ("Landmark", "dt-t-landmark"),
        ("Way", "dt-t-way"),
        ("Trait", "dt-t-trait"),
        ("Prophecy", "dt-t-prophecy"),
        ("Study", "dt-t-study"),
    ]
    .into_iter()
    .find(|(t, _)| is(t))
    .map_or("dt-t-action", |(_, class)| class)
}

/// The cached image drawing a badge, by its kind.
pub fn badge_icon(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "coffers" => "images/elements/coffers.png",
        "villagers" => "images/elements/villagers.png",
        "favors" => "images/elements/favors.png",
        "debt" => "images/elements/debt_130.png",
        "vp" => "images/elements/victory_outlined.png",
        "pirate-ship" => "images/elements/pirate_130.png",
        "embargo" | "blockade" => "images/elements/embargo.png",
        "trade-route" | "tokens" => "images/elements/coin-token.png",
        "-card" => "images/tokens/minuscard.png",
        "-coin" => "images/tokens/minuscoin.png",
        "journey" => "images/tokens/journey-token.png",
        "journey-down" => "images/tokens/journey-token-back.png",
        "sun" => "images/elements/rsun.png",
        "+card" => "images/tokens/card.png",
        "+action" => "images/tokens/action.png",
        "+buy" => "images/tokens/buy.png",
        "+coin" => "images/tokens/coin.png",
        "-cost" => "images/tokens/ferry.png",
        "trashing" => "images/tokens/trash.png",
        _ => return None,
    })
}

/// What a badge says without its image.
fn badge_short(kind: &str) -> &str {
    match kind {
        "coffers" => "Cof",
        "villagers" => "Vil",
        "favors" => "Fav",
        "debt" => "D",
        "vp" => "VP",
        "pirate-ship" => "PS",
        "embargo" => "Emb",
        "blockade" => "Blk",
        "trade-route" => "TR",
        "tokens" => "Tok",
        "journey" | "journey-down" => "J",
        "sun" => "☀",
        "prophecy-active" => "Active",
        "trashing" => "Tr",
        "estate" => "Est",
        other => other,
    }
}

/// How dominion.games draws a badge that counts something on a pile or landscape (its
/// `CounterName`s): the image, the number's colour, whether it is outlined, and whether
/// it is in the coin font.
fn counter_look(kind: &str) -> Option<(&'static str, &'static str, bool, bool)> {
    Some(match kind {
        "vp" => ("images/elements/victory_outlined.png", "black", true, true),
        "debt" => ("images/elements/debt_130.png", "white", true, true),
        "embargo" | "blockade" => ("images/elements/embargo.png", "black", false, false),
        "trade-route" => ("images/elements/coin-token.png", "black", false, false),
        "sun" => ("images/elements/rsun.png", "black", true, false),
        "sinister-plot" => ("images/elements/sinister-plot.png", "black", true, true),
        "favors" => ("images/elements/favors.png", "white", true, false),
        _ => return None,
    })
}

/// A pile's or landscape's counters, in a row from the card's top left (dominion.games'
/// `token-layer-counters`), each `n` card widths (cqw) square.
#[component]
fn Counters(counters: Vec<Badge>, n: f64) -> Element {
    let assets = use_assets();
    rsx! {
        span { class: "dt-pile-counters",
            for (i, b) in counters.iter().enumerate() {
                {
                    let (image, color, stroke, coin) = counter_look(&b.kind).unwrap_or_default();
                    let src = assets.file_url(image);
                    let value = b.count.unwrap_or(1);
                    let outline = if stroke {
                        let other = if color == "white" { "black" } else { "white" };
                        format!("-webkit-text-stroke:{:.2}cqw {other};", 0.1 * n)
                    } else {
                        String::new()
                    };
                    rsx! {
                        span {
                            key: "{i}",
                            class: "dt-pile-counter",
                            class: if coin { "dt-pile-counter-coin" },
                            "data-badge": "{b.kind}",
                            title: "{b.text}",
                            style: "width:{n:.2}cqw;height:{n:.2}cqw;font-size:{0.95 * n:.2}cqw;color:{color};{outline}",
                            if let Some(src) = src {
                                img { src, alt: "", draggable: "false" }
                            }
                            span { "{value}" }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn BadgeView(badge: Badge) -> Element {
    let assets = use_assets();
    let b = &badge;
    if b.kind == "sinister-plot"
        && let (Some(seat), Some(count)) = (b.player, b.count)
    {
        return rsx! {
            span {
                class: "dt-badge dt-b-sinister-plot {seat_class(seat)}",
                title: "{b.text}",
                role: "img",
                "aria-label": "{b.text}",
                "data-badge": "sinister-plot",
                "{count}"
            }
        };
    }
    if matches!(b.kind.as_str(), "trait" | "note" | "bane")
        && let Some(card) = b.card.clone()
    {
        let label = match (b.kind.as_str(), b.player) {
            ("bane", _) => Some("Bane".into()),
            ("note", Some(_)) => Some(b.text.clone()),
            _ => None,
        };
        return rsx! {
            span { class: "dt-badge dt-b-trait dt-b-{b.kind}", title: "{b.text}",
                CardName { name: card, label }
                if let Some(n) = b.count {
                    " {n}"
                }
            }
        };
    }
    let image = badge_icon(&b.kind).and_then(|p| assets.file_url(p));
    let owner = b.player.map(seat_class).unwrap_or_default();
    // dominion.games' `colored-token`: the picture on a square of the player's colour.
    let colored = matches!(b.kind.as_str(), "-card" | "-coin");
    let on_disc = b.player.is_some() && b.kind != "pirate-ship" && !colored;
    let count = b.count.filter(|_| !colored);
    rsx! {
        span {
            class: "dt-badge dt-b-{b.kind} {owner}",
            class: if on_disc { "dt-disc" },
            class: if colored { "dt-colored" },
            title: "{b.text}",
            "data-badge": "{b.kind}",
            if let Some(src) = image {
                img { src, alt: "{b.kind}", draggable: "false" }
            } else {
                span { class: "dt-badge-text", "{badge_short(&b.kind)}" }
            }
            if let Some(n) = count {
                span { class: "dt-badge-n", "{n}" }
            }
        }
    }
}

/// A player's cube on a Project, Artifact holder and the like.
#[component]
pub fn Cube(seat: u8, name: String) -> Element {
    let assets = use_assets();
    let image = assets.file_url(&cube_icon(seat));
    rsx! {
        span { class: "dt-cube {seat_class(seat)}", title: "{name}",
            if let Some(src) = image {
                img { src, alt: "", draggable: "false" }
            }
        }
    }
}

/// dominion.games' reminder icon for a State or Artifact and the number drawn on it:
/// Twice Miserable is Miserable's icon with a 2.
pub fn reminder_icon(name: &str) -> (String, Option<u8>) {
    let (name, n) = match name {
        "Twice Miserable" => ("Miserable", Some(2)),
        _ => (name, None),
    };
    let dashed = name.to_lowercase().replace('\'', "").replace(' ', "-");
    (format!("images/reminders/{dashed}.png"), n)
}

/// A reminder beside a player's name (a lasting effect, kept Boon, State or Artifact):
/// dominion.games' icon for it, else the card's art, and how many there are, from 2; its
/// name where the cache has neither. Hovering shows the card; clicking studies it.
#[component]
pub fn Reminder(name: String, count: u32) -> Element {
    let assets = use_assets();
    let ctx = use_table();
    let (path, n) = reminder_icon(&name);
    let n = (count > 1).then_some(count).or(n.map(u32::from));
    let icon = assets.file_url(&path);
    let art = assets
        .card(&name)
        .and_then(|a| a.art.as_deref())
        .map(crate::assets::url);
    let style = icon
        .as_ref()
        .or(art.as_ref())
        .map(|src| format!("background-image:url('{src}');"));
    let look = match (&icon, &art) {
        (Some(_), _) => "",
        (None, Some(_)) => "dt-reminder-art",
        (None, None) => "dt-reminder-named",
    };
    let named = style.is_none();
    let n1 = name.clone();
    let n2 = name.clone();
    rsx! {
        CardHover { name: name.clone(),
            span {
                class: "dt-reminder {look}",
                "data-reminder": "{name}",
                style,
                onclick: move |e| {
                    e.stop_propagation();
                    ctx.study(&n1);
                },
                oncontextmenu: move |e| {
                    e.prevent_default();
                    e.stop_propagation();
                    ctx.study(&n2);
                },
                if named { "{name}" }
                if let Some(n) = n {
                    if named { " ×{n}" } else { "{n}" }
                }
            }
        }
    }
}

/// A card name in text, coloured by type; resting the pointer on it previews the card,
/// and clicking or right-clicking studies it.
#[component]
pub fn CardName(name: String, #[props(default)] label: Option<String>) -> Element {
    let ctx = use_table();
    let cards = use_cards();
    let class = type_class(&cards, &name);
    let shown = label.unwrap_or_else(|| name.clone());
    let token = use_hook(|| Rc::new(Cell::new(0u64)));
    {
        let token = token.clone();
        use_drop(move || {
            let id = token.get();
            if id != 0 {
                ctx.hover_leave(id);
            }
        });
    }
    let n_click = name.clone();
    let n_menu = name.clone();
    let n_enter = name;
    let t_enter = token.clone();
    let t_move = token.clone();
    let t_leave = token.clone();
    let t_down = token;
    rsx! {
        span {
            class: "dt-name {class}",
            onmouseenter: move |e| {
                let p = e.client_coordinates();
                t_enter.set(ctx.hover_enter(&n_enter, p.x, p.y));
            },
            onmousemove: move |e| {
                let id = t_move.get();
                if id != 0 {
                    let p = e.client_coordinates();
                    ctx.hover_move(id, p.x, p.y);
                }
            },
            onmouseleave: move |_| {
                let id = t_leave.replace(0);
                if id != 0 {
                    ctx.hover_leave(id);
                }
            },
            onmousedown: move |_| {
                t_down.set(0);
                ctx.hover_clear();
            },
            onclick: move |e| {
                e.stop_propagation();
                ctx.study(&n_click);
            },
            oncontextmenu: move |e| {
                e.prevent_default();
                e.stop_propagation();
                ctx.study(&n_menu);
            },
            "{shown}"
        }
    }
}

/// One card on the table: a stack of identical cards, a pile or a choice. A `target` is
/// clicked to answer (see [`Mark`]); its border takes the colour of what that does.
#[component]
pub fn TableCard(
    name: String,
    size: CardSize,
    #[props(default)] cost: Option<Cost>,
    /// The count badge, when given.
    #[props(default)]
    count: Option<u32>,
    #[props(default)] mark: Mark,
    /// An empty pile: washed out and crossed.
    #[props(default)]
    empty: bool,
    #[props(default)] back: bool,
    #[props(default)] badges: Vec<Badge>,
    #[props(default)] cubes: Vec<(u8, String)>,
    #[props(default)] label: Option<String>,
    #[props(default)] opens: Option<Popup>,
    #[props(default)] class: String,
    /// Names the zone or pile it stands for, for cards seen moving to and from it.
    #[props(default)]
    anchor: Option<String>,
    /// Where it is on the table, and how high it sits.
    #[props(default)]
    at: Option<Rect>,
    #[props(default)] z: i32,
    /// A buyable or gainable pile: the plus sign.
    #[props(default)]
    plus: bool,
    /// A pile holding different cards: a back peeking out from under it.
    #[props(default)]
    split: bool,
    /// A Supply pile's markers, printed on its mini card (`CardView::pile`).
    #[props(default)]
    pile: Option<Vec<String>>,
    /// The Trait on the pile (`CardView::attached`).
    #[props(default)]
    attached: Option<String>,
    /// The card of the pile a landscape names (a Trait's, Obelisk's), drawn on it, and
    /// what it costs now.
    #[props(default)]
    holds: Option<(String, Option<dominion_protocol::Cost>)>,
    #[props(default)] inspect_pile: bool,
    /// Upside down, as an opponent's cards across the table.
    #[props(default)]
    inverted: bool,
    /// The "All" chip: playing or picking every copy.
    #[props(default)]
    all: bool,
    /// A button for each Way the card may be played with (dominion.games' Way button):
    /// a click on the rest of the card plays it as itself.
    #[props(default)]
    ways: Vec<String>,
    /// The Way dominion.games' button shows greyed on an Action card in your hand when no
    /// click plays it with one (the game's first Way); `ways` takes its place when any.
    #[props(default)]
    way_off: Option<String>,
    /// A name to print instead of the card's (`CardView::title`).
    #[props(default)]
    title: Option<String>,
    /// Art to draw instead of the card's (`CardView::art`).
    #[props(default)]
    art: Option<String>,
) -> Element {
    let ctx = use_table();
    let assets = use_assets();
    let cost = cost.or_else(|| ctx.costs.read().get(&name).cloned());
    let Mark {
        target,
        options,
        picked,
        ordered,
        tone,
        option,
    } = mark;
    let n_menu = name.clone();
    let n_inspect = name.clone();
    let clickable = target.is_some() || opens.is_some();
    let size_class = match size {
        CardSize::Full => "dt-full",
        CardSize::Mini => "dt-mini",
        CardSize::Micro => "dt-micro",
    };
    let target_attr = target.map(|t| t.to_string()).unwrap_or_default();
    let wide = !back
        && use_cards()
            .get(&name)
            .is_some_and(crate::card::is_landscape);
    let open = opens.clone();
    let cross_url = super::super::interaction::cross(tone)
        .and_then(|c| assets.file_url(&format!("images/elements/{c}.png")));
    let red_cross = assets.file_url("images/elements/red-cross.png");
    // Their button shows the Way's "Card of the ..." picture, else its own art.
    let way_art = |w: &str| {
        let files = assets.card(w)?;
        (files.way_button_art())
            .and_then(|p| assets.file_url(&p))
            .or_else(|| files.art.as_deref().map(crate::assets::url))
    };
    let way_buttons: Vec<(String, Option<String>)> =
        ways.iter().map(|w| (w.clone(), way_art(w))).collect();
    let way_off = way_off
        .filter(|_| way_buttons.is_empty() && size == CardSize::Full && !back)
        .map(|w| way_art(&w));
    let (counters, badges): (Vec<Badge>, Vec<Badge>) = badges.into_iter().partition(|b| {
        counter_look(&b.kind).is_some() && (b.player.is_none() || b.kind == "sinister-plot")
    });
    // A counter is 0.3 of the card's shorter side; on a strip, 0.9 of its height.
    let counter_n = match size {
        CardSize::Micro => 90.0 * f64::from(crate::card::layout::MICRO_RATIO),
        _ => 30.0 * f64::from(crate::card::layout::ratio(wide, size)).min(1.0),
    };
    let n_picked = picked.len() as u32;
    // A stack's picked copies split off it, tilted. The copy and the crosses stay mounted
    // and are only shown or hidden, so picking never reloads their images.
    let stack_n = count.unwrap_or(1);
    let splits = target.is_some() && !ordered && stack_n > 1 && size == CardSize::Full;
    let split_off = splits && n_picked > 0;
    let spent = splits && n_picked as usize >= options.max(1);
    let shown_count = if splits {
        Some(stack_n.saturating_sub(n_picked))
    } else {
        count
    };
    let whole_picked = n_picked > 0 && !splits;
    let crossable = target.is_some();
    let style = at.map(|r| r.style()).unwrap_or_default();
    let z_style = if z != 0 {
        format!("z-index:{z};")
    } else {
        String::new()
    };
    let face = |picked_copy: bool| {
        rsx! {
            if back {
                CardBack { size }
            } else {
                CardView {
                    name: name.clone(),
                    size,
                    inverted,
                    cost: cost.clone(),
                    shifted: count.is_some() && size != CardSize::Full,
                    pile: pile.clone(),
                    attached: attached.clone(),
                    title: title.clone(),
                    art: art.clone(),
                    if let Some((held, cost)) = holds.clone() {
                        div {
                            class: "dt-held-pile",
                            style: crate::card::layout::LANDSCAPE_PILE.css(),
                            CardView { name: held, size: CardSize::Mini, cost }
                        }
                    }
                }
            }
            // dominion.games draws no art, and so no cross, on a strip.
            if empty && size != CardSize::Micro {
                div { class: "dt-empty-x",
                    if let Some(src) = red_cross.clone() {
                        img { src, alt: "", draggable: "false" }
                    }
                }
            }
            if crossable {
                div { class: if picked_copy { "dt-cross dt-on" } else { "dt-cross" },
                    if let Some(src) = cross_url.clone() {
                        img { src, alt: "picked", draggable: "false" }
                    } else {
                        span { class: "dt-cross-text", "✕" }
                    }
                }
            }
        }
    };
    let order_text = ordered.then(|| {
        picked
            .iter()
            .map(|p| (p + 1).to_string())
            .collect::<Vec<_>>()
            .join(",")
    });
    rsx! {
        div {
            class: "dt-c {size_class} dt-tone-{tone} {class}",
            class: if target.is_some() { "dt-target" },
            class: if whole_picked { "dt-picked" },
            class: if empty { "dt-empty" },
            class: if spent { "dt-spent" },
            class: if clickable { "dt-click" },
            class: if wide { "dt-wide" },
            class: if inverted { "dt-inverted" },
            class: if inverted && back { "dt-turned" },
            class: if at.is_some() { "dt-at" },
            style: "{style}{z_style}",
            "data-name": "{name}",
            "data-stack-size": if stack_n > 1 { "{stack_n}" },
            "data-anchor": anchor,
            "data-target": if target.is_some() { "{target_attr}" },
            "data-options": if target.is_some() { "{options}" },
            onclick: move |e| {
                if let Some(t) = target {
                    e.stop_propagation();
                    ctx.act_target(t, option);
                } else if let Some(p) = open.clone() {
                    e.stop_propagation();
                    ctx.open(p);
                }
            },
            oncontextmenu: move |e| {
                e.prevent_default();
                e.stop_propagation();
                if !back {
                    ctx.study(&n_menu);
                }
            },
            if split {
                div { class: "dt-split-back", CardBack { size } }
            }
            div { class: "dt-face", {face(whole_picked)} }
            if inspect_pile {
                button {
                    class: "dt-inspect-pile",
                    r#type: "button",
                    title: "Inspect pile",
                    "aria-label": "Inspect {name} pile",
                    onclick: move |e| {
                        e.stop_propagation();
                        ctx.study(&n_inspect);
                    },
                    "Pile"
                }
            }
            if splits {
                div {
                    class: if split_off { "dt-picked-copy dt-on" } else { "dt-picked-copy" },
                    "data-unpick": "{target_attr}",
                    onclick: move |e| {
                        e.stop_propagation();
                        if let Some(t) = target {
                            ctx.unpick(t);
                        }
                    },
                    {face(true)}
                    span { class: if n_picked < 2 { "dt-count dt-gone" } else { "dt-count" },
                        span { "{n_picked}" }
                    }
                }
            }
            div { class: "dt-ov",
                if let Some(n) = shown_count {
                    span { class: if splits && n < 2 { "dt-count dt-gone" } else { "dt-count" },
                        span { "{n}" }
                    }
                }
                if let Some(t) = order_text.filter(|t| !t.is_empty()) {
                    span { class: "dt-order-n", "{t}" }
                }
                if plus {
                    span { class: "dt-plus", "+" }
                }
                if !way_buttons.is_empty() {
                    div { class: "dt-ways",
                        for (way, art) in way_buttons {
                            {
                                let short = way.rsplit(' ').next().unwrap_or(&way).to_string();
                                let w = way.clone();
                                let bare = art.is_none();
                                rsx! {
                                    button {
                                        key: "{way}",
                                        class: "dt-way",
                                        r#type: "button",
                                        title: "Play {name} using {way}",
                                        "data-way": "{way}",
                                        style: art.map(|a| format!("background-image:url(\"{a}\");")).unwrap_or_default(),
                                        onclick: move |e| {
                                            e.stop_propagation();
                                            if let Some(t) = target {
                                                ctx.act_way(t, &w);
                                            }
                                        },
                                        if bare {
                                            span { class: "dt-way-name", "{short}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(art) = way_off {
                    div { class: "dt-ways",
                        span {
                            class: "dt-way dt-way-off",
                            style: art.map(|a| format!("background-image:url(\"{a}\");")).unwrap_or_default(),
                        }
                    }
                }
                if all {
                    span {
                        class: "dt-all",
                        "data-all": "{target_attr}",
                        onclick: move |e| {
                            e.stop_propagation();
                            if let Some(t) = target {
                                ctx.act_all(t);
                            }
                        },
                        "All"
                    }
                }
                if !counters.is_empty() {
                    Counters { counters: counters.clone(), n: counter_n }
                }
                if !badges.is_empty() {
                    span { class: "dt-tokens",
                        for (i, b) in badges.iter().enumerate() {
                            BadgeView { key: "{i}", badge: b.clone() }
                        }
                    }
                }
                if !cubes.is_empty() {
                    span { class: "dt-cubes",
                        for (seat, who) in cubes.iter() {
                            if !badges.iter().any(|b| b.kind == "sinister-plot" && b.player == Some(*seat)) {
                                Cube { key: "c{seat}", seat: *seat, name: who.clone() }
                            }
                        }
                    }
                }
            }
            if let Some(l) = label {
                div { class: "dt-label", "{l}" }
            }
        }
    }
}

/// The card preview opened by an extended hover on a card name, mounted at the root so
/// the side column's `backdrop-filter` and `overflow: hidden` never clip or trap it.
#[component]
pub fn HoverLayer(side: Rect) -> Element {
    let ctx = use_table();
    let Some(card) = ctx.hovered.read().clone() else {
        return rsx! {};
    };
    let cards = use_cards();
    let landscape = cards.get(&card.name).is_some_and(crate::card::is_landscape);
    let at = super::layout::hover_card_rect(card.at, landscape, side, platform::viewport());
    rsx! {
        div {
            class: "dt-hover-card",
            "data-hover-card": "{card.name}",
            style: "left:{at.x:.0}px;top:{at.y:.0}px;width:{at.w:.0}px;",
            CardView { name: card.name.clone(), size: CardSize::Full }
        }
    }
}

/// The study view: the card large in the middle of the screen over a dim backdrop, and
/// beside it the other cards of its pile, which can be selected to read in full.
#[component]
pub fn StudyLayer() -> Element {
    let ctx = use_table();
    let cards = use_cards();
    let Some(name) = ctx.studied.read().clone() else {
        return rsx! {};
    };
    let landscape = cards.get(&name).is_some_and(crate::card::is_landscape);
    let (vw, vh) = platform::viewport();
    let (h, ratio) = if landscape {
        (0.43 * vh, super::layout::WIDE)
    } else {
        (0.675 * vh, super::layout::FULL)
    };
    let w = h / ratio;
    let x = vw * 0.5 - w / 2.0;
    let y = vh * 0.5 - h / 2.0;
    let members: Vec<String> = cards
        .pile_members(&name)
        .iter()
        .filter(|c| c.name != name)
        .map(|c| c.name.clone())
        .collect();
    let placed = super::layout::study_members(members.len(), x, vh);
    rsx! {
        div {
            class: "dt-study",
            "data-study": "{name}",
            onmousedown: move |e| {
                e.stop_propagation();
                ctx.unstudy();
            },
            for (m, at) in members.iter().zip(placed) {
                button {
                    key: "{m}",
                    class: "dt-study-member",
                    r#type: "button",
                    "aria-label": "Read {m}",
                    style: "left:{at.x:.0}px;top:{at.y:.0}px;width:{at.w:.0}px;",
                    onmousedown: move |e| e.stop_propagation(),
                    onclick: {
                        let member = m.clone();
                        move |e| {
                            e.stop_propagation();
                            ctx.study(&member);
                        }
                    },
                    CardView { name: m.clone(), size: CardSize::Full }
                }
            }
            div {
                class: "dt-study-card",
                style: "left:{x:.0}px;top:{y:.0}px;width:{w:.0}px;",
                CardView { name: name.clone(), size: CardSize::Full }
            }
        }
    }
}
