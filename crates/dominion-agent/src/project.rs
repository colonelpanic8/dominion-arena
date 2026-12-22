//! Projection of an engine game, as one seat or someone watching knows it, onto
//! agent-view@2, and of answers back onto engine responses.

use dominion_engine::{
    Card, CardId, Decision, DecisionKind, EndReason, Event, Game, Kind, KnownCards, Mat, Move,
    Note, Opt, Phase, PileId, PlayerId, Purpose, Response, Token, TrashedFrom, Types, Until, View,
    Zone,
};
use dominion_protocol::view::{self as types, *};
use std::collections::{BTreeMap, BTreeSet};

/// Kebab-case of a CamelCase name.
pub(crate) fn kebab(name: &str) -> String {
    let mut out = String::new();
    for (i, ch) in name.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn purpose_name(p: Purpose) -> String {
    match p {
        // agent-view@2 has no purpose of its own for it.
        Purpose::Way => "mode".into(),
        p => kebab(&format!("{p:?}")),
    }
}

pub(crate) fn phase_name(p: Phase) -> String {
    kebab(&format!("{p:?}"))
}

fn mat_name(mat: Mat) -> &'static str {
    match mat {
        Mat::Tavern => "tavern",
        Mat::Island => "island",
        Mat::NativeVillage => "nativeVillage",
        Mat::Exile => "exile",
    }
}

/// A zone's name as seen from its owner: `hand`, `deck`, `tavern`, ...
pub(crate) fn zone_name(zone: Zone) -> String {
    match zone {
        Zone::Deck(_) => "deck".into(),
        Zone::Hand(_) => "hand".into(),
        Zone::Discard(_) => "discard".into(),
        Zone::InPlay(_) => "inPlay".into(),
        Zone::SetAside(_) => "setAside".into(),
        Zone::Looking(_) => "looking".into(),
        Zone::Mat(_, mat) => mat_name(mat).into(),
        Zone::Pile(_) => "pile".into(),
        Zone::Trash => "trash".into(),
    }
}

fn token_name(t: Token) -> &'static str {
    match t {
        Token::PlusCard => "+card",
        Token::PlusAction => "+action",
        Token::PlusBuy => "+buy",
        Token::PlusCoin => "+coin",
        Token::MinusCost => "-cost",
        Token::Trashing => "trashing",
        Token::Estate => "estate",
    }
}

pub(crate) fn cost(c: dominion_engine::Cost) -> types::Cost {
    types::Cost {
        coins: c.coins.into(),
        potions: c.potions.into(),
        debt: c.debt.into(),
    }
}

pub(crate) fn cost_text(c: &types::Cost) -> String {
    dominion_engine::Cost {
        coins: c.coins as u8,
        potions: c.potions as u8,
        debt: c.debt as u8,
    }
    .to_string()
}

fn names(cards: &[Card]) -> Vec<String> {
    cards.iter().map(|c| c.name().to_string()).collect()
}

fn count(known: &dominion_engine::CardCount) -> CardCount {
    known
        .iter()
        .map(|(c, &n)| (c.name().to_string(), n))
        .collect()
}

fn zone_view(k: &KnownCards, zone: Zone) -> ZoneView {
    let z = k.zone(zone);
    ZoneView {
        count: z.count as u32,
        known: count(&z.known),
        unknown: z.unknown as u32,
        order: vec![],
    }
}

/// The names of a zone's `size` cards in the order they lie, `seen` being those the
/// viewer sees: none unless it sees them all.
fn seen_in_order(v: &View<'_>, seen: &[CardId], size: usize) -> Vec<String> {
    if seen.len() != size {
        return vec![];
    }
    seen.iter()
        .map(|&c| v.card(c).map(|c| c.name().to_string()))
        .collect::<Option<_>>()
        .unwrap_or_default()
}

/// Seat names and ids a table supplies.
pub struct Context<'a> {
    pub game_id: Option<&'a str>,
    pub names: &'a [String],
    pub decision_id: Option<&'a str>,
    /// Log entries from this index on are shown as `sinceLastDecision`.
    pub log_from: usize,
}

impl Context<'_> {
    fn name(&self, p: PlayerId) -> String {
        self.names
            .get(p.index())
            .cloned()
            .unwrap_or_else(|| p.to_string())
    }
}

pub fn view(game: &Game, known: &KnownCards, seat: PlayerId, cx: &Context<'_>) -> AgentView {
    view_of(game, known, Some(seat), cx)
}

/// The view of someone watching without a seat, with every player's cards visible
/// and nothing to answer. Non-player zones retain their public knowledge.
pub fn watch_view(game: &Game, known: &KnownCards, cx: &Context<'_>) -> AgentView {
    let mut known = known.clone();
    known.zones.retain(|zone, _| zone.owner().is_none());
    known
        .uncertain
        .retain(|u| u.zones.iter().all(|(zone, _)| zone.owner().is_none()));
    for i in 0..game.num_players() {
        let p = PlayerId(i as u8);
        let owned = &mut known.owned[i];
        *owned = Default::default();
        for id in game.player(p).owned() {
            *owned.0.entry(game.printed(id)).or_default() += 1;
            let zone = known.zones.entry(game.zone(id)).or_default();
            zone.count += 1;
            *zone.known.entry(game.card(id)).or_default() += 1;
        }
    }
    view_of(game, &known, None, cx)
}

fn view_of(game: &Game, known: &KnownCards, seat: Option<PlayerId>, cx: &Context<'_>) -> AgentView {
    let v = match seat {
        Some(seat) => game.view(seat),
        None => game.watch(),
    };
    let n = game.num_players();
    let player = |p: PlayerId| player_view(&v, known, p, cx);
    // In turn order after the seat; from the first player for someone watching.
    let opponents = (seat.map_or(0, |s| s.index() + 1)..)
        .take(n - seat.is_some() as usize)
        .map(|i| player(PlayerId((i % n) as u8)))
        .collect();
    let notes = v.notes();
    let pile_card = |pile: Option<PileId>| pile.map(|p| v.pile(p).card().name().to_string());
    let mut supply = vec![];
    let mut non_supply = vec![];
    for pile in v.piles().filter(|p| !p.removed()) {
        let top = pile.top().and_then(|c| v.card(c));
        let shown = top.unwrap_or(pile.card());
        let types: Vec<String> = match pile.top() {
            Some(c) => v.types(c).map(|t| t.names().map(String::from).collect()),
            None if pile.hidden() => Some(vec![]),
            None => None,
        }
        .unwrap_or_else(|| v.card_types(shown).names().map(String::from).collect());
        let pile_cost = match pile.top() {
            Some(c) => v.cost_of(c),
            None if pile.hidden() => None,
            None => shown.cost().map(|_| v.cost(shown)),
        };
        let pv = PileView {
            card: pile.card().name().to_string(),
            count: pile.size() as u32,
            top: top
                .filter(|&t| t != pile.card())
                .map(|t| t.name().to_string()),
            members: {
                let members = pile.card().pile_members();
                if members.len() > 1 {
                    names(&members)
                } else {
                    vec![]
                }
            },
            cost: pile_cost.map(cost),
            types,
            kingdom: pile.kingdom(),
            hidden: pile.hidden(),
            structure: pile.structure().map(|structure| PileStructure {
                kind: match structure.kind {
                    dominion_engine::PileKind::Stacked => PileKind::Stacked,
                    dominion_engine::PileKind::Rotating => PileKind::Rotating,
                    dominion_engine::PileKind::Shuffled => PileKind::Shuffled,
                },
                cards: structure
                    .cards
                    .iter()
                    .map(|group| PileGroup {
                        card: group.card.name().to_string(),
                        count: group.count,
                    })
                    .collect(),
                sample_size: structure.sample_size,
            }),
            tokens: PileTokens {
                embargo: pile.embargo(),
                blockade: pile.blockades(),
                trade_route: pile.trade_route(),
                vp: pile.vp_tokens(),
                debt: pile.debt_tokens(),
                players: pile
                    .tokens()
                    .iter()
                    .map(|&(p, t)| PlayerToken {
                        player: p.0,
                        token: token_name(t).into(),
                    })
                    .collect(),
            },
            traits: names(pile.traits()),
        };
        if pile.in_supply() {
            supply.push(pv);
        } else {
            non_supply.push(pv);
        }
    }
    let prophecy = v.prophecy();
    let landscapes = v
        .landscapes()
        .iter()
        .map(|&card| {
            let suns = prophecy.filter(|(p, _)| *p == card).map(|(_, n)| n);
            let vp = notes
                .iter()
                .find(|n| n.source == card && n.player.is_none() && n.pile.is_none())
                .map(|n| n.count)
                .filter(|_| card.kind() == Kind::Landmark);
            LandscapeView {
                card: card.name().to_string(),
                kind: match card.kind() {
                    k @ (Kind::Event
                    | Kind::Landmark
                    | Kind::Project
                    | Kind::Way
                    | Kind::Ally
                    | Kind::Trait
                    | Kind::Prophecy
                    | Kind::Study) => kebab(&format!("{k:?}")),
                    _ => "other".into(),
                },
                cost: card.cost().map(|_| cost(v.cost(card))),
                types: card.type_names().into_iter().map(String::from).collect(),
                vp,
                suns,
                active: suns.map(|n| n == 0),
                owners: v
                    .players()
                    .filter(|p| p.projects().contains(&card))
                    .map(|p| p.id().0)
                    .collect(),
            }
        })
        .collect();
    let card_deck = |d: dominion_engine::CardDeckView<'_>| {
        (d.draw_size > 0 || !d.discard.is_empty()).then(|| CardDeckView {
            count: d.draw_size as u32,
            discard: names(d.discard),
        })
    };
    let lasting = v
        .lasting()
        .into_iter()
        .map(|l| {
            let mut cards: Vec<CardId> = l.keeps.clone();
            cards.extend(l.data.cards.iter().copied());
            cards.extend(l.data.pick);
            cards.sort();
            cards.dedup();
            let (until, until_player) = match v.lasting_ends(&l) {
                Until::EndOfTurn => ("end-of-turn", None),
                Until::StartOfTurn(p) => ("start-of-turn", Some(p.0)),
                // The start of its owner's extra turn.
                Until::ExtraTurn => ("start-of-turn", Some(l.owner.0)),
                Until::Removed => ("removed", None),
            };
            LastingView {
                card: l.card.name().to_string(),
                owner: l.owner.0,
                until: until.into(),
                until_player,
                cards: cards
                    .into_iter()
                    .filter_map(|c| v.card(c))
                    .map(|c| c.name().to_string())
                    .collect(),
                count: v.lasting_tokens(&l).map(|n| n as i32),
            }
        })
        .collect();
    let mut uncertain = vec![];
    for u in &known.uncertain {
        let owner = u.zones[0].0.owner();
        if owner.is_some() && u.zones.iter().all(|(z, _)| z.owner() == owner) {
            continue;
        }
        uncertain.push(SharedUncertain {
            zones: u
                .zones
                .iter()
                .map(|&(z, n)| ZoneRef {
                    player: z.owner().map(|p| p.0),
                    pile: match z {
                        Zone::Pile(p) => pile_card(Some(p)),
                        _ => None,
                    },
                    zone: zone_name(z),
                    count: n as u32,
                })
                .collect(),
            count: u.zones.iter().map(|(_, n)| *n as u32).sum(),
            candidates: count(&u.candidates),
            unknown: u.unknown as u32,
        });
    }
    AgentView {
        schema: SCHEMA.into(),
        game: game_info(game, cx),
        seat: seat.map(|s| s.0),
        spectating: seat.is_none(),
        turn: turn_view(game, &v, cx),
        you: seat.map(player),
        opponents,
        supply,
        non_supply,
        landscapes,
        trash: zone_view(known, Zone::Trash),
        uncertain,
        boons: card_deck(v.boons()),
        hexes: card_deck(v.hexes()),
        artifacts: v
            .artifacts()
            .iter()
            .map(|&(card, holder)| ArtifactView {
                card: card.name().to_string(),
                holder: holder.map(|p| p.0),
            })
            .collect(),
        lasting,
        extra_turns: v
            .extra_turns()
            .iter()
            .map(|e| ExtraTurnView {
                player: e.player.0,
                source: e.source.name().to_string(),
            })
            .collect(),
        notes: notes
            .iter()
            .map(|n| NoteView {
                source: n.source.name().to_string(),
                player: n.player.map(|p| p.0),
                pile: pile_card(n.pile),
                card: n.card.map(|c| c.name().to_string()),
                count: n.count,
                setup: n.setup.map(|role| match role {
                    dominion_engine::SetupRole::SetAside => SetupRole::SetAside,
                    dominion_engine::SetupRole::Bane => SetupRole::Bane,
                    dominion_engine::SetupRole::ExtraPile => SetupRole::ExtraPile,
                    dominion_engine::SetupRole::ChosenPile => SetupRole::ChosenPile,
                    dominion_engine::SetupRole::Deck => SetupRole::Deck,
                }),
            })
            .collect(),
        counters: BTreeMap::new(),
        decision: v
            .pending()
            .map(|d| decision(game, known, d, cx.decision_id.unwrap_or("?"), cx.names).0),
        since_last_decision: log(game, cx),
    }
}

fn game_info(game: &Game, cx: &Context<'_>) -> GameInfo {
    let result = game.outcome().map(|o| {
        let n = o.scores.len();
        let resigned = |p: usize| o.resigned.contains(&PlayerId(p as u8));
        let key = |p: usize| (resigned(p), std::cmp::Reverse(o.scores[p]), o.turns[p]);
        GameResult {
            reason: Some(
                match o.reason {
                    EndReason::ProvincesGone => "provinces-gone",
                    EndReason::ColoniesGone => "colonies-gone",
                    EndReason::PilesEmpty => "piles-empty",
                    EndReason::TurnLimit => "turn-limit",
                    EndReason::Resigned => "resigned",
                    EndReason::Stalled => "stalled",
                }
                .into(),
            ),
            players: (0..n)
                .map(|p| ResultPlayer {
                    index: p as u8,
                    name: cx.name(PlayerId(p as u8)),
                    vp: o.scores[p],
                    rank: 1 + (0..n).filter(|&q| key(q) < key(p)).count() as u32,
                    turns: o.turns[p],
                    resigned: resigned(p),
                })
                .collect(),
        }
    });
    GameInfo {
        id: cx.game_id.map(String::from),
        running: game.outcome().is_none(),
        result,
        kingdom: game
            .piles()
            .iter()
            .filter(|p| p.is_kingdom())
            .map(|p| p.card.name().to_string())
            .collect(),
        landscapes: names(game.landscapes()),
    }
}

fn turn_view(game: &Game, v: &View<'_>, cx: &Context<'_>) -> TurnView {
    let t = v.turn();
    if game.outcome().is_some() {
        // What the last turn had left, as dominion.games still shows it; no turn goes on.
        return TurnView {
            actions: Some(t.actions),
            buys: Some(t.buys),
            coins: Some(t.coins),
            potions: Some(t.potions),
            ..TurnView::default()
        };
    }
    TurnView {
        number: Some(v.player(t.player).turns_taken()),
        player: Some(t.player.0),
        active_player: Some(cx.name(t.player)),
        your_turn: v.me() == Some(t.player),
        phase: Some(phase_name(t.phase)),
        extra: t.extra.map(|c| c.name().to_string()),
        actions: Some(t.actions),
        buys: Some(t.buys),
        coins: Some(t.coins),
        potions: Some(t.potions),
        debt: Some(v.player(t.player).debt()).filter(|&d| d > 0),
    }
}

fn player_view(v: &View<'_>, known: &KnownCards, p: PlayerId, cx: &Context<'_>) -> PlayerView {
    let pv = v.player(p);
    let uses_journey = [Card::Ranger, Card::Giant, Card::Pilgrimage]
        .iter()
        .any(|&c| v.supply_pile(c).is_some() || v.landscapes().contains(&c));
    let mut other_zones = BTreeMap::new();
    let mut zones: Vec<Zone> = vec![Zone::SetAside(p), Zone::Looking(p)];
    zones.extend(
        [Mat::Tavern, Mat::Island, Mat::NativeVillage, Mat::Exile].map(|m| Zone::Mat(p, m)),
    );
    for zone in zones {
        let mut z = zone_view(known, zone);
        if zone == Zone::Looking(p) {
            z.order = seen_in_order(v, &pv.looking(), pv.looking_size());
        }
        if z.count > 0 {
            other_zones.insert(zone_name(zone), z);
        }
    }
    let deck = zone_view(known, Zone::Deck(p));
    let (owned_known, owned_unknown) = &known.owned[p.index()];
    let uncertain = known
        .uncertain
        .iter()
        .filter(|u| u.zones.iter().all(|(z, _)| z.owner() == Some(p)))
        .map(|u| Uncertain {
            zones: u.zones.iter().map(|&(z, _)| zone_name(z)).collect(),
            count: u.zones.iter().map(|(_, n)| *n as u32).sum(),
            candidates: count(&u.candidates),
            outside: u.outside as u32,
            unknown: u.unknown as u32,
        })
        .collect();
    let mut counters = BTreeMap::new();
    for (name, value) in [
        ("extraTurnsTaken", pv.extra_turns_taken()),
        ("skipTurns", pv.skip_turns()),
        ("turnsSkipped", pv.turns_skipped()),
    ] {
        if value > 0 {
            counters.insert(name.to_string(), value.into());
        }
    }
    PlayerView {
        index: p.0,
        name: cx.name(p),
        vp: Some(pv.score()),
        hand: zone_view(known, Zone::Hand(p)),
        in_play: zone_view(known, Zone::InPlay(p)),
        deck: DeckView {
            count: deck.count,
            known: deck.known,
            unknown: deck.unknown,
            order_known: false,
        },
        discard: zone_view(known, Zone::Discard(p)),
        other_zones,
        owned: Owned {
            known: count(owned_known),
            unknown: *owned_unknown as u32,
        },
        uncertain,
        unlocated: CardCount::new(),
        tokens: Tokens {
            coffers: pv.coffers(),
            villagers: pv.villagers(),
            favors: pv.favors(),
            debt: pv.debt(),
            vp_tokens: pv.vp_tokens(),
            pirate_ship: pv.pirate_ship(),
            minus_card: pv.minus_card(),
            minus_coin: pv.minus_coin(),
            journey_face_up: uses_journey.then(|| pv.journey_face_up()),
        },
        adventure_tokens: pv
            .tokens()
            .iter()
            .map(|(&t, &pile)| {
                (
                    token_name(t).to_string(),
                    pile.map(|x| v.pile(x).card().name().to_string()),
                )
            })
            .collect(),
        projects: names(pv.projects()),
        states: names(pv.states()),
        boons: names(pv.boons_kept()),
        artifacts: v
            .artifacts()
            .iter()
            .filter(|(_, h)| *h == Some(p))
            .map(|(a, _)| a.name().to_string())
            .collect(),
        turns_taken: Some(pv.turns_taken()),
        counters,
    }
}

/// What an option of a decision answers with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Target {
    Move(Move),
    Card(CardId),
    Pile(Option<PileId>),
    Opt(Opt),
    Name(Card),
    Number(i32),
}

fn option(index: usize, action: &str, label: String) -> AgentOption {
    AgentOption {
        index: index as u32,
        group: 0,
        action: action.into(),
        label,
        card: None,
        zone: None,
        cost: None,
        value: None,
        player: None,
    }
}

/// What choosing cards or a pile for `p` does to them, if the purpose says.
fn verb(p: Purpose) -> Option<&'static str> {
    Some(match p {
        Purpose::Discard => "discard",
        Purpose::Trash => "trash",
        Purpose::Gain => "gain",
        Purpose::TopDeck => "put onto your deck",
        Purpose::Move => "move",
        Purpose::Play => "play",
        Purpose::SetAside => "set aside",
        Purpose::Reveal => "reveal",
        Purpose::Reaction => "react with",
        Purpose::Exile => "exile",
        Purpose::Return => "return",
        Purpose::Pass => "pass",
        Purpose::Trigger
        | Purpose::Mode
        | Purpose::Way
        | Purpose::Either
        | Purpose::Overpay
        | Purpose::Name
        | Purpose::Turn
        | Purpose::Other => return None,
    })
}

fn lower_first(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map(|c| c.to_lowercase().chain(chars).collect())
        .unwrap_or_default()
}

/// "a card", "2 cards", "up to 3 cards", "1 to 3 cards".
fn how_many(min: usize, max: usize, one: &str, many: &str) -> String {
    let noun = |n: usize| if n == 1 { one } else { many };
    match (min, max) {
        (1, 1) if one.starts_with(['a', 'e', 'i', 'o', 'u']) => format!("an {one}"),
        (1, 1) => format!("a {one}"),
        (a, b) if a == b => format!("{a} {}", noun(a)),
        (0, b) => format!("up to {b} {}", noun(b)),
        (a, b) => format!("{a} to {b} {many}"),
    }
}

/// The cards an agent may expect to name: those of the game's visible piles and every
/// card the seat knows of.
fn nameable(game: &Game, known: &KnownCards, seat: PlayerId) -> Vec<Card> {
    let v = game.view(seat);
    let mut cards = BTreeSet::new();
    for pile in v.piles().filter(|p| !p.removed() && !p.hidden()) {
        cards.extend(pile.card().pile_members());
    }
    for z in known.zones.values() {
        cards.extend(z.known.keys().copied());
    }
    cards.retain(|c: &Card| c.kind() == Kind::Card);
    let mut cards: Vec<Card> = cards.into_iter().collect();
    cards.sort_by_key(|c| c.name());
    cards
}

/// Said on decisions whose answer may play an Action in a game with Ways.
pub const WAY_HINT: &str = "(to pre-answer the Way question, add way: \"none\" or a Way's name)";

/// Whether answering `d` may play an Action card, in a game with Ways: a Way question
/// may follow. Only what the seat is shown decides it.
fn may_ask_way(v: &View<'_>, d: &Decision) -> bool {
    if !v.landscapes().iter().any(|l| l.kind() == Kind::Way) {
        return false;
    }
    let action = |c: CardId| v.types(c).is_none_or(|t| t.intersects(Types::ACTION));
    match &d.kind {
        DecisionKind::Turn { moves, .. } => moves
            .iter()
            .any(|m| matches!(m, Move::Play(c) if action(*c))),
        DecisionKind::Cards { candidates, .. } if d.purpose == Purpose::Play => {
            candidates.iter().any(|&c| action(c))
        }
        // Abilities that play a card (a Reaction playing itself, Innovation), "play it?":
        // the engine says which options do. A Way question's pre-answer is for its replays.
        DecisionKind::Choose { .. } if d.purpose != Purpose::Way => !d.plays.is_empty(),
        _ => d.purpose == Purpose::Play,
    }
}

/// `text` written by the engine, which calls players by seat ("P2 attacks you", "P2's
/// Copper"), with the players' names.
pub(crate) fn named(text: &str, names: &[String]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('P') {
        let (before, at) = rest.split_at(i);
        out.push_str(before);
        let digits = at[1..].len()
            - at[1..]
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .len();
        let after = at[1 + digits..].chars().next();
        let seat = at[1..1 + digits].parse::<usize>().ok();
        let word = !out.ends_with(|c: char| c.is_alphanumeric())
            && !after.is_some_and(|c| c.is_alphanumeric());
        match seat
            .filter(|_| word)
            .and_then(|n| names.get(n.wrapping_sub(1)))
        {
            Some(name) => {
                out.push_str(name);
                rest = &at[1 + digits..];
            }
            None => {
                out.push('P');
                rest = &at[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A label written for its chooser, as the log says it of them: "Put Silver into your
/// hand" is chosen "to put Silver into their hand".
fn announced(label: &str) -> String {
    const VERBS: &[&str] = &[
        "Add", "Buy", "Discard", "Draw", "Exile", "Gain", "Keep", "Look", "Move", "Pass", "Play",
        "Put", "Receive", "Remove", "Replay", "Return", "Reveal", "Set", "Spend", "Take", "Trash",
    ];
    const LOWER: &[&str] = &["At", "Each", "Now", "The"];
    let mut words: Vec<String> = vec![];
    for c in label.chars() {
        match words.last_mut() {
            Some(w) if w.chars().all(char::is_alphabetic) == c.is_alphabetic() => w.push(c),
            _ => words.push(c.to_string()),
        }
    }
    let mut out = String::with_capacity(label.len() + 8);
    for (i, word) in words.iter().enumerate() {
        let word = match word.as_str() {
            "you" => "they",
            "You" => "They",
            "your" => "their",
            "Your" => "Their",
            "yours" => "theirs",
            "yourself" => "themselves",
            w => w,
        };
        if i == 0 && VERBS.contains(&word) {
            out.push_str("to ");
        }
        // "chooses that they gain it"
        if i == 0 && word == "They" {
            out.push_str("that ");
        }
        if i == 0
            && (VERBS.contains(&word) || LOWER.contains(&word) || ["They", "Their"].contains(&word))
        {
            out.push_str(&word.to_lowercase());
        } else {
            out.push_str(word);
        }
    }
    out
}

/// Where a card offered to `me` is, in words: "in play", "in Ann's hand".
fn option_place(game: &Game, zone: Zone, me: PlayerId, names: &[String]) -> String {
    let whose = |p: PlayerId| {
        if p == me {
            "your".to_string()
        } else {
            let name = names.get(p.index()).cloned();
            format!("{}'s", name.unwrap_or_else(|| p.to_string()))
        }
    };
    match zone {
        Zone::InPlay(p) if p == me => "in play".into(),
        Zone::InPlay(p) => format!("in {} play area", whose(p)),
        Zone::Hand(p) => format!("in {} hand", whose(p)),
        Zone::Deck(p) => format!("in {} deck", whose(p)),
        Zone::Discard(p) => format!("in {} discard pile", whose(p)),
        Zone::Looking(p) => format!("from the top of {} deck", whose(p)),
        Zone::SetAside(p) if p == me => "set aside".into(),
        Zone::SetAside(p) => format!("set aside by {}", whose(p).trim_end_matches("'s")),
        Zone::Mat(p, mat) => format!("on {} {} mat", whose(p), mat_title(mat)),
        Zone::Pile(id) => format!("in the {} pile", game.pile(id).card),
        Zone::Trash => "in the trash".into(),
    }
}

fn mat_title(mat: Mat) -> &'static str {
    match mat {
        Mat::Tavern => "Tavern",
        Mat::Island => "Island",
        Mat::NativeVillage => "Native Village",
        Mat::Exile => "Exile",
    }
}

/// The decision as agent-view@2 options, with what each option answers with.
pub(crate) fn decision(
    game: &Game,
    known: &KnownCards,
    d: &Decision,
    id: &str,
    names: &[String],
) -> (AgentDecision, Vec<Target>) {
    let v = game.view(d.player);
    // Cards are said to be somewhere only where that tells options apart.
    let cards: Vec<CardId> = match &d.kind {
        DecisionKind::Turn { moves, .. } => (moves.iter())
            .filter_map(|m| match m {
                Move::Play(c) => Some(*c),
                _ => None,
            })
            .collect(),
        DecisionKind::Cards { candidates, .. } => candidates.clone(),
        _ => vec![],
    };
    let zones: BTreeSet<Zone> = cards.iter().filter_map(|&c| v.zone(c)).collect();
    let placed = zones.len() > 1;
    let gains = matches!(d.kind, DecisionKind::Cards { .. }) && d.purpose == Purpose::Gain;
    let question = d.question.as_deref().map(|q| named(q, names));
    let source = d.source.map(|c| c.name().to_string());
    let about: Vec<&str> = d
        .about
        .iter()
        .filter_map(|&c| v.card(c))
        .map(|c| c.name())
        .collect();
    let prefix = match (d.source, about.is_empty()) {
        (Some(c), true) => format!("{c}: "),
        (Some(c), false) => format!("{c} (looking at {}): ", about.join(", ")),
        (None, false) => format!("Looking at {}: ", about.join(", ")),
        (None, true) => String::new(),
    };
    let mut items: Vec<(AgentOption, Target)> = vec![];
    let card_option = |i: usize, c: CardId, action: &str| {
        let name = v
            .card(c)
            .map_or("a card".to_string(), |c| c.name().to_string());
        let mut o = option(i, action, name.clone());
        o.card = v.card(c).map(|c| c.name().to_string());
        o.zone = v.zone(c).map(zone_name);
        let mut about = vec![];
        // What a card to gain or buy costs now.
        if let Some(cost) = v.cost_of(c).filter(|_| gains) {
            about.push(cost.to_string());
            o.cost = Some(self::cost(cost));
        }
        if let Some(z) = v.zone(c).filter(|_| placed) {
            about.push(option_place(game, z, d.player, names));
        }
        if !about.is_empty() {
            o.label = format!("{name} ({})", about.join(", "));
        }
        o
    };
    let (kind, prompt, min, max, ordered, phase) = match &d.kind {
        DecisionKind::Turn { phase, moves } => {
            let phase_label = format!("{phase:?}");
            for &m in moves {
                let i = items.len();
                let o = match m {
                    Move::Play(c) => {
                        let mut o = card_option(i, c, "play");
                        o.label = format!("Play {}", o.label);
                        o
                    }
                    Move::Buy(pile) => {
                        let top = v.pile(pile).top();
                        let card = top.and_then(|c| v.card(c)).unwrap_or(v.pile(pile).card());
                        let c = top
                            .and_then(|t| v.cost_of(t))
                            .unwrap_or_else(|| v.cost(card));
                        let mut o = option(i, "buy", format!("Buy {card} ({c})"));
                        o.card = Some(card.name().to_string());
                        o.cost = Some(cost(c));
                        o
                    }
                    Move::BuyLandscape(card) => {
                        let c = v.cost(card);
                        let kind = format!("{:?}", card.kind());
                        let mut o = option(i, "buy-landscape", format!("Buy {kind} {card} ({c})"));
                        o.card = Some(card.name().to_string());
                        o.cost = Some(cost(c));
                        o
                    }
                    Move::Coffers(n) => {
                        let label = match n {
                            1 => "Spend a Coffers (+$1)".into(),
                            n => format!("Spend {n} Coffers (+${n})"),
                        };
                        let mut o = option(i, "spend-coffers", label);
                        o.value = Some(n as i32);
                        o
                    }
                    Move::Villager => {
                        option(i, "spend-villager", "Spend a Villager (+1 Action)".into())
                    }
                    Move::PayDebt(n) => {
                        let mut o = option(i, "pay-debt", format!("Pay off {n} Debt with ${n}"));
                        o.value = Some(n as i32);
                        o
                    }
                    Move::EndPhase => {
                        option(i, "end-phase", format!("End your {} phase", phase_label))
                    }
                };
                items.push((o, Target::Move(m)));
            }
            let prompt = format!("{phase_label} phase: choose a move");
            ("turn", prompt, 1, 1, false, Some(phase_name(*phase)))
        }
        DecisionKind::Cards {
            candidates,
            min,
            max,
            ordered,
        } => {
            for &c in candidates {
                let i = items.len();
                items.push((card_option(i, c, "select"), Target::Card(c)));
            }
            let order = if *ordered {
                ", in order (first listed ends on top)"
            } else {
                ""
            };
            let what = how_many(*min, *max, "card", "cards");
            let ask = match (&question, verb(d.purpose)) {
                (Some(q), _) => format!("choose {what} to {q}"),
                (None, Some(verb)) => format!("choose {what} to {verb}"),
                (None, None) => format!("choose {what}"),
            };
            let prompt = format!("{prefix}{ask}{order}");
            ("cards", prompt, *min, *max, *ordered, None)
        }
        DecisionKind::Pile { piles, optional } => {
            for &pile in piles {
                let i = items.len();
                let pv = v.pile(pile);
                let card = pv.top().and_then(|c| v.card(c)).unwrap_or(pv.card());
                let c = pv.top().and_then(|t| v.cost_of(t)).unwrap_or(v.cost(card));
                let mut o = option(i, "pile", format!("{card} ({c}, {} left)", pv.size()));
                o.card = Some(card.name().to_string());
                o.cost = Some(cost(c));
                items.push((o, Target::Pile(Some(pile))));
            }
            if *optional {
                let i = items.len();
                items.push((option(i, "decline", "None".into()), Target::Pile(None)));
            }
            let prompt = match (&question, verb(d.purpose)) {
                (Some(q), _) => format!("{prefix}{q}"),
                (None, Some(verb)) => format!("{prefix}choose a pile to {verb} from"),
                (None, None) => format!("{prefix}choose a pile"),
            };
            ("pile", prompt, 1, 1, false, None)
        }
        DecisionKind::Choose {
            options: opts,
            labels,
            min,
            max,
        } => {
            let triggers = v.pending_triggers();
            for (j, &opt) in opts.iter().enumerate() {
                let i = items.len();
                let label = labels.get(j).map_or(String::new(), |l| named(l, names));
                let mut o = match opt {
                    Opt::Yes => option(i, "yes", label),
                    Opt::No => option(i, "no", label),
                    Opt::Mode(m) => {
                        let mut o = option(i, "mode", label);
                        o.value = Some(m.into());
                        o
                    }
                    Opt::Card(card) => {
                        let mut o = option(i, "select", label);
                        o.card = Some(card.name().to_string());
                        o
                    }
                    Opt::Player(p) => {
                        let mut o = option(i, "player", label);
                        o.player = Some(p.0);
                        o
                    }
                    Opt::Trigger(t) => {
                        let mut o = option(i, "trigger", label);
                        o.card = triggers
                            .get(t as usize)
                            .map(|tr| tr.card.name().to_string());
                        o
                    }
                };
                if o.label.is_empty() {
                    o.label = o.card.clone().unwrap_or_else(|| format!("{opt:?}"));
                }
                items.push((o, Target::Opt(opt)));
            }
            let prompt = match (&question, opts.as_slice()) {
                (Some(q), _) => format!("{prefix}{q}"),
                (None, [Opt::Yes, Opt::No]) => {
                    format!("{prefix}{}?", lower_first(&items[0].0.label))
                }
                (None, _) => format!(
                    "{prefix}choose {}",
                    how_many(*min, *max, "option", "options")
                ),
            };
            ("choose", prompt, *min, *max, false, None)
        }
        DecisionKind::NameCard => {
            for card in nameable(game, known, d.player) {
                let i = items.len();
                let mut o = option(i, "name", card.name().to_string());
                o.card = Some(card.name().to_string());
                items.push((o, Target::Name(card)));
            }
            let prompt = format!("{prefix}name a card (any card may be named)");
            ("name", prompt, 1, 1, false, None)
        }
        DecisionKind::Number { min, max } => {
            for n in *min..=*max {
                let i = items.len();
                let mut o = option(i, "number", n.to_string());
                o.value = Some(n);
                items.push((o, Target::Number(n)));
            }
            let prompt = match (&question, d.purpose) {
                (Some(q), _) => format!("{prefix}{q} ({min} to {max})"),
                (None, Purpose::Overpay) => {
                    format!("{prefix}choose how much to overpay (${min} to ${max})")
                }
                (None, _) => format!("{prefix}choose a number from {min} to {max}"),
            };
            ("number", prompt, 1, 1, false, None)
        }
    };
    let (options, targets): (Vec<AgentOption>, Vec<Target>) = items.into_iter().unzip();
    let prompt = if may_ask_way(&v, d) {
        format!("{prompt} {WAY_HINT}")
    } else {
        prompt
    };
    let decision = AgentDecision {
        id: id.to_string(),
        player: Some(d.player.0),
        prompt: prompt.clone(),
        kind: kind.into(),
        purpose: purpose_name(d.purpose),
        source,
        phase,
        ordered,
        name_any: matches!(d.kind, DecisionKind::NameCard),
        min: Some(min as u32),
        max: Some(max as u32),
        groups: vec![DecisionGroup {
            group: 0,
            kind: kind.into(),
            prompt,
            min: min as u32,
            max: max as u32,
        }],
        alternatives: vec![],
        options,
    };
    (decision, targets)
}

/// What `d` asks its seat, as the event stream writes it: a canonical projection, as
/// agent-view@2 shows it to that seat but without the seat's knowledge (a name question
/// offers the visible piles' cards, which is all knowledge changes) or what only Arena's
/// answer tool takes (the Way pre-answer), with one option group and `min` and `max`
/// given.
pub(crate) fn question(
    game: &Game,
    d: &Decision,
    names: &[String],
) -> (dominion_protocol::events::Ask, Vec<Target>) {
    let known = KnownCards {
        zones: Default::default(),
        uncertain: vec![],
        owned: vec![],
    };
    let (agent, targets) = decision(game, &known, d, "", names);
    let prompt = agent
        .prompt
        .trim_end_matches(WAY_HINT)
        .trim_end()
        .to_string();
    let ask = dominion_protocol::events::Ask {
        seat: d.player.0,
        prompt,
        kind: agent.kind,
        purpose: agent.purpose,
        source: agent.source,
        phase: agent.phase,
        ordered: agent.ordered,
        name_any: agent.name_any,
        min: agent.min.unwrap_or(1),
        max: agent.max.unwrap_or(1),
        options: agent.options,
    };
    (ask, targets)
}

/// The answer `response` is to a question whose options answer with `targets`.
pub(crate) fn answer_of(
    response: &Response,
    targets: &[Target],
) -> Option<(Option<Vec<u32>>, Option<String>)> {
    let index = |t: Target| (targets.iter().position(|&x| x == t)).map(|i| i as u32);
    let indices = match response {
        Response::Name(card) => return Some((None, Some(card.name().to_string()))),
        Response::Move(m) => vec![index(Target::Move(*m))?],
        Response::Cards(cards) => (cards.iter())
            .map(|&c| index(Target::Card(c)))
            .collect::<Option<_>>()?,
        Response::Pile(p) => vec![index(Target::Pile(*p))?],
        Response::Options(opts) => (opts.iter())
            .map(|&o| index(Target::Opt(o)))
            .collect::<Option<_>>()?,
        Response::Number(n) => vec![index(Target::Number(*n))?],
    };
    Some((Some(indices), None))
}

/// The engine response a recorded answer to the question `d` asks stands for.
pub(crate) fn recorded_response(
    game: &Game,
    d: &Decision,
    names: &[String],
    indices: Option<Vec<u32>>,
    name: Option<String>,
) -> Result<Response, String> {
    let known = KnownCards {
        zones: Default::default(),
        uncertain: vec![],
        owned: vec![],
    };
    let (agent, targets) = decision(game, &known, d, "", names);
    let answer = Answer {
        decision: String::new(),
        indices,
        name,
    };
    response(d, &agent, &targets, &answer)
}

/// Turns an answer's indices or name into the engine response, checking what the
/// engine's own validation can't explain in agent terms.
pub(crate) fn response(
    d: &Decision,
    agent: &AgentDecision,
    targets: &[Target],
    answer: &Answer,
) -> Result<Response, String> {
    if let Some(name) = &answer.name {
        if answer.indices.is_some() {
            return Err("give either indices or name, not both".into());
        }
        if !agent.name_any {
            return Err(format!(
                "decision {} doesn't take a name; answer with option indices",
                agent.id
            ));
        }
        let card = Card::from_name(name)
            .filter(|c| c.kind() == Kind::Card)
            .ok_or_else(|| format!("{name:?} is not the name of a card"))?;
        return Ok(Response::Name(card));
    }
    let indices = answer
        .indices
        .as_ref()
        .ok_or("an answer needs indices (or name, where allowed)")?;
    let mut seen = BTreeSet::new();
    let mut chosen = vec![];
    for &i in indices {
        let t = targets.get(i as usize).ok_or_else(|| match targets.len() {
            0 => format!(
                "there is no option {i}: decision {} has no options",
                agent.id
            ),
            n => format!(
                "there is no option {i}: the options are numbered 0 to {}",
                n - 1
            ),
        })?;
        if !seen.insert(i) {
            return Err(format!("option {i} is chosen more than once"));
        }
        chosen.push(*t);
    }
    let (min, max) = (agent.min.unwrap_or(1), agent.max.unwrap_or(1));
    if !(min..=max).contains(&(chosen.len() as u32)) {
        let (one, many) = match d.kind {
            DecisionKind::Turn { .. } => ("move", "moves"),
            DecisionKind::Cards { .. } => ("card", "cards"),
            DecisionKind::Pile { .. } => ("pile", "piles"),
            DecisionKind::NameCard => ("card name", "card names"),
            DecisionKind::Number { .. } => ("number", "numbers"),
            DecisionKind::Choose { .. } => ("option", "options"),
        };
        let chose = match chosen.len() {
            0 => "none".to_string(),
            n => n.to_string(),
        };
        return Err(format!(
            "choose {}; you chose {chose}",
            how_many(min as usize, max as usize, one, many)
        ));
    }
    let one = || chosen.first().copied();
    Ok(match &d.kind {
        DecisionKind::Turn { .. } => match one() {
            Some(Target::Move(m)) => Response::Move(m),
            _ => unreachable!("turn options are moves"),
        },
        DecisionKind::Cards { .. } => Response::Cards(
            chosen
                .iter()
                .map(|t| match t {
                    Target::Card(c) => *c,
                    _ => unreachable!("card options are cards"),
                })
                .collect(),
        ),
        DecisionKind::Pile { .. } => match one() {
            Some(Target::Pile(p)) => Response::Pile(p),
            _ => unreachable!("pile options are piles"),
        },
        DecisionKind::Choose { .. } => Response::Options(
            chosen
                .iter()
                .map(|t| match t {
                    Target::Opt(o) => *o,
                    _ => unreachable!("choose options are options"),
                })
                .collect(),
        ),
        DecisionKind::NameCard => match one() {
            Some(Target::Name(c)) => Response::Name(c),
            _ => unreachable!("name options are names"),
        },
        DecisionKind::Number { .. } => match one() {
            Some(Target::Number(n)) => Response::Number(n),
            _ => unreachable!("number options are numbers"),
        },
    })
}

/// `n` of a thing, in words: "a card", "3 cards".
fn several(n: usize, one: &str, many: &str) -> String {
    match n {
        1 => format!("a {one}"),
        n => format!("{n} {many}"),
    }
}

use dominion_engine::amount;

/// A token's printed name.
fn token_text(t: Token) -> &'static str {
    match t {
        Token::PlusCard => "+1 Card",
        Token::PlusAction => "+1 Action",
        Token::PlusBuy => "+1 Buy",
        Token::PlusCoin => "+$1",
        Token::MinusCost => "-$2 cost",
        Token::Trashing => "Trashing",
        Token::Estate => "Estate",
    }
}

/// Where `zone` is, from `player`'s side of the table.
fn place(game: &Game, zone: Zone, player: PlayerId, cx: &Context<'_>) -> String {
    let whose = |p: PlayerId| {
        if p == player {
            "their".to_string()
        } else {
            format!("{}'s", cx.name(p))
        }
    };
    match zone {
        Zone::Hand(p) => format!("{} hand", whose(p)),
        Zone::Deck(p) => format!("{} deck", whose(p)),
        Zone::Discard(p) => format!("{} discard pile", whose(p)),
        Zone::InPlay(p) if p == player => "play".to_string(),
        Zone::InPlay(p) => format!("{} play area", whose(p)),
        Zone::SetAside(p) if p == player => "set aside".to_string(),
        Zone::SetAside(p) => format!("{} set-aside cards", whose(p)),
        Zone::Looking(p) => format!("the top of {} deck", whose(p)),
        Zone::Mat(p, mat) => {
            let mat = match mat {
                Mat::Tavern => "Tavern",
                Mat::Island => "Island",
                Mat::NativeVillage => "Native Village",
                Mat::Exile => "Exile",
            };
            format!("{} {mat} mat", whose(p))
        }
        Zone::Pile(id) => format!("the {} pile", game.pile(id).card),
        Zone::Trash => "the trash".to_string(),
    }
}

/// "puts Copper from their hand onto their deck" and the like.
fn put_text(
    game: &Game,
    player: PlayerId,
    (from, to, bottom, under): (Option<Zone>, Zone, bool, usize),
    cards: &[Card],
    count: usize,
    cx: &Context<'_>,
) -> String {
    let mut what: Vec<String> = cards.iter().map(|c| c.to_string()).collect();
    let hidden = count.saturating_sub(cards.len());
    if hidden > 0 {
        what.push(if cards.is_empty() {
            several(hidden, "card", "cards")
        } else {
            several(hidden, "other card", "other cards")
        });
    }
    let what = what.join(", ");
    let mut to_text = place(game, to, player, cx);
    if bottom {
        to_text = format!("the bottom of {to_text}");
    }
    let back = match (from, to) {
        (Some(Zone::Looking(p)), Zone::Deck(q)) => p == q,
        _ => false,
    };
    if back {
        return format!("puts {what} back onto {to_text}");
    }
    let from = match from {
        Some(Zone::SetAside(p)) if p == player => " they had set aside".to_string(),
        Some(Zone::Pile(_)) if matches!(to, Zone::Pile(_)) => String::new(),
        Some(z) => format!(" from {}", place(game, z, player, cx)),
        None => String::new(),
    };
    match to {
        Zone::SetAside(p) if p == player => format!("sets aside {what}{from}"),
        Zone::Pile(_) => format!("returns {what}{from} to {to_text}"),
        Zone::Deck(_) if under > 0 => format!(
            "puts {what}{from} into {to_text}, under {}",
            several(under, "card", "cards")
        ),
        Zone::Deck(_) => format!("puts {what}{from} onto {to_text}"),
        Zone::Mat(..) => format!("puts {what}{from} on {to_text}"),
        _ => format!("puts {what}{from} into {to_text}"),
    }
}

fn counter_text(
    game: &Game,
    (player, pile): (Option<PlayerId>, Option<PileId>),
    counter: dominion_engine::Counter,
    delta: i32,
    cx: &Context<'_>,
) -> String {
    use dominion_engine::Counter as C;
    let n = delta.abs();
    let up = delta > 0;
    if let Some(p) = player {
        let (verb, what) = match counter {
            C::Coffers => (
                if up { "takes" } else { "spends" },
                several(n as usize, "Coffers", "Coffers"),
            ),
            C::Villagers => (
                if up { "takes" } else { "spends" },
                amount(n, "Villager", "Villagers"),
            ),
            C::Favors => (
                if up { "takes" } else { "spends" },
                amount(n, "Favor", "Favors"),
            ),
            C::Debt => (if up { "takes" } else { "pays off" }, format!("{n} Debt")),
            C::VpTokens => (
                if up { "takes" } else { "loses" },
                amount(n, "VP token", "VP tokens"),
            ),
            C::PirateShip => {
                let what = amount(n, "coin token", "coin tokens");
                return if up {
                    format!("{} puts {what} on their Pirate Ship mat", cx.name(p))
                } else {
                    format!("{} removes {what} from their Pirate Ship mat", cx.name(p))
                };
            }
            _ => ("gets", format!("{delta:+} {counter:?}")),
        };
        return format!("{} {verb} {what}", cx.name(p));
    }
    let what = match counter {
        C::VpTokens => amount(n, "VP token", "VP tokens"),
        C::Debt => amount(n, "Debt token", "Debt tokens"),
        C::Embargo => amount(n, "Embargo token", "Embargo tokens"),
        C::TradeRoute if pile.is_some() => amount(n, "Trade Route token", "Trade Route tokens"),
        C::TradeRoute => amount(n, "coin token", "coin tokens"),
        C::Sun => amount(n, "Sun token", "Sun tokens"),
        _ => amount(n, "token", "tokens"),
    };
    let place = match (pile, counter) {
        (Some(id), _) => format!("the {} pile", game.pile(id).card),
        (None, C::TradeRoute) => "the Trade Route mat".to_string(),
        (None, _) => game
            .prophecy()
            .map_or("the Prophecy".to_string(), |(c, _)| c.to_string()),
    };
    if up {
        format!("{what} put on {place}")
    } else {
        format!("{what} removed from {place}")
    }
}

/// Public state setup made during play, as a log line.
fn note_text(game: &Game, note: &Note, cx: &Context<'_>) -> String {
    let source = note.source;
    let pile = note.pile.map(|p| game.pile(p).card);
    match (note.setup, pile, note.card) {
        (Some(dominion_engine::SetupRole::Bane), Some(pile), _) => {
            format!("The {pile} pile is the Bane")
        }
        (Some(dominion_engine::SetupRole::ExtraPile), Some(pile), _) => {
            format!("The {pile} pile is set aside for {source}")
        }
        (Some(dominion_engine::SetupRole::Deck), _, Some(card)) if note.count > 1 => {
            format!("The {source} deck holds {card} ({})", note.count)
        }
        (Some(dominion_engine::SetupRole::Deck), _, Some(card)) => {
            format!("The {source} deck holds {card}")
        }
        (Some(dominion_engine::SetupRole::SetAside), _, Some(card)) => {
            format!("{card} is set aside for {source}")
        }
        _ => {
            let mut parts: Vec<String> = vec![];
            parts.extend(note.player.map(|p| cx.name(p)));
            parts.extend(pile.map(|p| format!("the {p} pile")));
            parts.extend(note.card.map(|c| c.to_string()));
            if note.count != 0 {
                parts.push(note.count.to_string());
            }
            format!("{source}: {}", parts.join(" "))
        }
    }
}

pub(crate) fn log_entry(seq: usize, event: &Event, game: &Game, cx: &Context<'_>) -> LogEntry {
    let name = |p: PlayerId| cx.name(p);
    let (player, card, text) = match event {
        Event::TurnStart {
            player,
            turn,
            number,
            extra,
        } => (
            Some(*player),
            *extra,
            format!(
                "{} starts turn {}",
                name(*player),
                if *number == 0 { turn } else { number }
            ),
        ),
        Event::TurnSkipped { player, extra } => (
            Some(*player),
            *extra,
            match extra {
                Some(c) => format!("{} skips the extra turn from {c}", name(*player)),
                None => format!("{} skips a turn", name(*player)),
            },
        ),
        Event::ExtraTurnLost { player, source } => (
            Some(*player),
            Some(*source),
            format!(
                "{} loses the extra turn from {source} (it would be a third turn in a row)",
                name(*player)
            ),
        ),
        Event::Played { player, card } => (
            Some(*player),
            Some(*card),
            format!("{} plays {card}", name(*player)),
        ),
        Event::UsedWay { player, card, way } => (
            Some(*player),
            Some(*way),
            format!("{} uses {way} for {card}", name(*player)),
        ),
        Event::Named { player, card } => (
            Some(*player),
            Some(*card),
            format!("{} names {card}", name(*player)),
        ),
        Event::Chosen {
            player,
            source,
            choices,
        } => (
            Some(*player),
            *source,
            format!(
                "{} chooses {}{}",
                name(*player),
                named(
                    &(choices.iter().map(|c| announced(c)))
                        .collect::<Vec<_>>()
                        .join("; "),
                    cx.names
                ),
                source.map_or(String::new(), |c| format!(" ({c})"))
            ),
        ),
        Event::CardCounter {
            player,
            card,
            pile,
            delta,
        } => (
            *player,
            Some(*card),
            format!(
                "{}{} {} {}",
                player.map_or(String::new(), |p| format!("{}: ", name(p))),
                amount(delta.unsigned_abs(), "token", "tokens"),
                if *delta > 0 { "put on" } else { "removed from" },
                match pile {
                    Some(p) => format!("the {} pile ({card})", game.pile(*p).card),
                    None => card.to_string(),
                }
            ),
        ),
        Event::Bought { player, card } | Event::BoughtLandscape { player, card } => (
            Some(*player),
            Some(*card),
            format!("{} buys {card}", name(*player)),
        ),
        Event::Overpaid {
            player,
            amount,
            potions,
        } => {
            let p = if *potions > 0 {
                format!(
                    " and {}",
                    dominion_engine::amount(*potions as i64, "Potion", "Potions")
                )
            } else {
                String::new()
            };
            (
                Some(*player),
                None,
                format!("{} overpays ${amount}{p}", name(*player)),
            )
        }
        Event::Gained { player, card, to } => {
            let to = match to {
                dominion_engine::Dest::Discard => "",
                dominion_engine::Dest::Hand => " to their hand",
                dominion_engine::Dest::DeckTop => " onto their deck",
                dominion_engine::Dest::SetAside => ", setting it aside",
            };
            (
                Some(*player),
                Some(*card),
                format!("{} gains {card}{to}", name(*player)),
            )
        }
        Event::Trashed { player, card, from } => (
            Some(*player),
            Some(*card),
            format!(
                "{} trashes {card}{}",
                name(*player),
                match from {
                    Some(TrashedFrom::Supply) => " from the Supply",
                    Some(TrashedFrom::Pile) => " from its pile",
                    Some(TrashedFrom::Player) | None => "",
                }
            ),
        ),
        Event::Discarded { player, card } => (
            Some(*player),
            Some(*card),
            format!("{} discards {card}", name(*player)),
        ),
        Event::Exchanged { player, card, into } => (
            Some(*player),
            Some(*card),
            format!("{} exchanges {card} for {into}", name(*player)),
        ),
        Event::TopDecked { player, card } => (
            Some(*player),
            *card,
            format!(
                "{} puts {} onto their deck",
                name(*player),
                card.map_or("a card".to_string(), |c| c.to_string())
            ),
        ),
        Event::SetAside { player, card } => (
            Some(*player),
            Some(*card),
            format!("{} sets aside {card}", name(*player)),
        ),
        Event::Revealed { player, card } => (
            Some(*player),
            Some(*card),
            format!("{} reveals {card}", name(*player)),
        ),
        Event::RevealedHand { player, cards } => {
            let list: Vec<String> = cards.iter().map(|c| c.to_string()).collect();
            let list = if list.is_empty() {
                "nothing".to_string()
            } else {
                list.join(", ")
            };
            (
                Some(*player),
                None,
                format!("{} reveals their hand: {list}", name(*player)),
            )
        }
        Event::Drew { player, count } => (
            Some(*player),
            None,
            format!(
                "{} draws {}",
                name(*player),
                amount(*count as i64, "card", "cards")
            ),
        ),
        Event::Shuffled { player } => (Some(*player), None, format!("{} shuffles", name(*player))),
        Event::Received { player, card } => (
            Some(*player),
            Some(*card),
            format!("{} receives {card}", name(*player)),
        ),
        Event::Rotated { player, pile } => (
            Some(*player),
            None,
            format!(
                "{} rotates the {} pile",
                name(*player),
                game.pile(*pile).card
            ),
        ),
        Event::Moved {
            player,
            from,
            to,
            cards,
            count,
            bottom,
            under,
        } => {
            let place = (*from, *to, *bottom, *under);
            let text = put_text(game, *player, place, cards, *count, cx);
            let card = (*count == 1).then(|| cards.first().copied()).flatten();
            (Some(*player), card, format!("{} {text}", name(*player)))
        }
        Event::Looked { player, count } => {
            let top = match count {
                1 => "the top card".to_string(),
                n => format!("the top {n} cards"),
            };
            (
                Some(*player),
                None,
                format!("{} looks at {top} of their deck", name(*player)),
            )
        }
        Event::Counter {
            player,
            pile,
            counter,
            delta,
        } => (
            *player,
            None,
            counter_text(game, (*player, *pile), *counter, *delta, cx),
        ),
        Event::TokenMoved {
            player,
            token,
            pile,
        } => {
            let token = token_text(*token);
            let text = match pile {
                Some(id) => format!(
                    "{} puts their {token} token on the {} pile",
                    name(*player),
                    game.pile(*id).card
                ),
                None => format!("{} takes their {token} token", name(*player)),
            };
            (Some(*player), None, text)
        }
        Event::Marker { player, marker, on } => {
            use dominion_engine::Marker as M;
            let text = match (marker, on) {
                (M::MinusCard, true) => "takes the -1 Card token",
                (M::MinusCard, false) => "removes their -1 Card token",
                (M::MinusCoin, true) => "takes the -$1 token",
                (M::MinusCoin, false) => "removes their -$1 token",
                (M::Journey, true) => "turns their Journey token face up",
                (M::Journey, false) => "turns their Journey token face down",
            };
            (Some(*player), None, format!("{} {text}", name(*player)))
        }
        Event::Returned { player, card } => (
            Some(*player),
            Some(*card),
            format!("{} returns {card}", name(*player)),
        ),
        Event::Resolved { player, card } => (
            Some(*player),
            Some(*card),
            format!("{}'s {card} resolves", name(*player)),
        ),
        Event::ResolvedFor { player, card } => (
            Some(*player),
            Some(*card),
            format!("{card} resolves for {}", name(*player)),
        ),
        Event::Bonus {
            player,
            actions,
            buys,
            coins,
        } => {
            let mut parts = vec![];
            if *actions > 0 {
                parts.push(format!("+{}", amount(*actions as i32, "Action", "Actions")));
            }
            if *buys > 0 {
                parts.push(format!("+{}", amount(*buys as i32, "Buy", "Buys")));
            }
            if *coins > 0 {
                parts.push(format!("+${coins}"));
            }
            (
                Some(*player),
                None,
                format!("{} gets {}", name(*player), parts.join(", ")),
            )
        }
        Event::Unaffected { player, attack, by } => (
            Some(*player),
            Some(*by),
            format!("{} is unaffected by {attack} ({by})", name(*player)),
        ),
        Event::ReturnedToAction { player } => (
            Some(*player),
            None,
            format!("{} returns to their Action phase", name(*player)),
        ),
        Event::Called { player, card } => (
            Some(*player),
            Some(*card),
            format!("{} calls {card}", name(*player)),
        ),
        Event::PileAdded {
            pile,
            count,
            supply,
        } => {
            let pv = game.pile(*pile);
            let cards = amount(*count as i32, "card", "cards");
            let text = if pv.hidden {
                format!("The {} deck joins the game face down ({cards})", pv.card)
            } else if *supply {
                format!("The {} pile joins the Supply ({cards})", pv.card)
            } else {
                format!(
                    "The {} pile joins the game outside the Supply ({cards})",
                    pv.card
                )
            };
            (None, Some(pv.card), text)
        }
        Event::PileRemoved { pile } => {
            let card = game.pile(*pile).card;
            (
                None,
                Some(card),
                format!("The {card} pile is removed from the game"),
            )
        }
        Event::Added { card, to } => {
            let text = match to {
                None => format!("{card} joins the game"),
                Some(zone) => {
                    let nobody = PlayerId(u8::MAX);
                    format!("{card} is put into {}", place(game, *zone, nobody, cx))
                }
            };
            (None, Some(*card), text)
        }
        Event::Noted { note } => (note.player, note.card, note_text(game, note, cx)),
    };
    let kind = kebab(
        format!("{event:?}")
            .split([' ', '{', '('])
            .next()
            .unwrap_or("event"),
    );
    LogEntry {
        seq,
        kind,
        player: player.map(|p| p.0),
        card: card.map(|c| c.name().to_string()),
        text,
    }
}

fn log(game: &Game, cx: &Context<'_>) -> Vec<LogEntry> {
    game.log()
        .iter()
        .enumerate()
        .skip(cx.log_from)
        .map(|(i, e)| log_entry(i, e, game, cx))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::named;

    #[test]
    fn a_chosen_label_is_announced_in_the_third_person() {
        for (label, said) in [
            ("Put Silver into your hand", "to put Silver into their hand"),
            ("+1 Card and +1 Action", "+1 Card and +1 Action"),
            (
                "At the start of your next turn",
                "at the start of their next turn",
            ),
            (
                "Take the extra turn from Mission",
                "to take the extra turn from Mission",
            ),
            ("Gold", "Gold"),
            ("You gain it", "that they gain it"),
            ("Your choice", "their choice"),
            (
                "2 (how many go on your deck?)",
                "2 (how many go on their deck?)",
            ),
        ] {
            assert_eq!(super::announced(label), said);
        }
    }

    #[test]
    fn engine_text_names_players_by_name() {
        let names = ["Ann".to_string(), "Ben".to_string()];
        assert_eq!(named("P2 attacks you", &names), "Ben attacks you");
        assert_eq!(
            named("discard P1's Copper, P2's Estate?", &names),
            "discard Ann's Copper, Ben's Estate?"
        );
        for text in ["Transmute ($0P, 8 left)", "P3 gains it", "P", "Pawn", "1P2"] {
            assert_eq!(named(text, &names), text);
        }
    }
}
