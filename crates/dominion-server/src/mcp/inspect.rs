//! Deep game inspection tools for MCP: `game_transcript`, `game_watch`, and
//! `game_recording`.

use dominion_agent::recording::{self, Encoding};
use dominion_protocol::api::SeatView;
use dominion_protocol::events::{CounterName, Event, What};
use dominion_protocol::transcript::{
    TranscriptEntry, TranscriptKind, UsageLedger, UsageTotals, usage_totals,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

const DEFAULT_TRANSCRIPT_LIMIT: usize = 200;
const MAX_TRANSCRIPT_LIMIT: usize = 1000;
const DEFAULT_RECORDING_LIMIT: usize = 200;
const MAX_RECORDING_LIMIT: usize = 1000;

/// Which transcript entries `game_transcript` includes.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptView {
    /// Model notes (`plan`, `why`, `standing`, `read`, `reasoning`, `message`,
    /// `evaluation`, `asked`, `answered`), moves (`action`), and status, anchored by turn
    /// headers. Best default for analyzing why agents played as they did.
    #[default]
    Notes,
    /// Only strategic thinking (`plan`, `why`, `standing`, `read`, `reasoning`, `message`,
    /// `evaluation`, `asked`, `answered`) anchored by turn headers, omitting move labels.
    Thinking,
    /// Every transcript entry kind, including raw tool calls, tool results, prompts, and
    /// game log lines.
    Full,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptParams {
    /// Game id (Arena id like `g751`, or official `dominion.games` id like `dominion.games-12345`).
    pub game: String,
    /// Filter to one seat index (0-based). Omit for all seats.
    pub seat: Option<u8>,
    /// Preset filter: `notes` (default), `thinking`, or `full`. Ignored when `kinds` is set.
    #[serde(default)]
    pub view: TranscriptView,
    /// Explicit list of transcript kinds to include (e.g. `["plan","why","reasoning"]`).
    /// Overrides `view` when provided.
    pub kinds: Option<Vec<TranscriptKind>>,
    /// Include token counts and priced USD costs per seat/model (default false).
    #[serde(default)]
    pub include_usage: bool,
    /// Resume after this sequence number (0 or omitted starts from the beginning).
    #[serde(default)]
    pub after: u64,
    /// Maximum assembled blocks to return (default 200, max 1000).
    pub limit: Option<usize>,
    /// Seat token, needed only for a private Arena game.
    pub token: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WatchParams {
    /// Game id to inspect.
    pub game: String,
    /// Replay step (number of answers applied) in a finished game. Omit for the live or
    /// final board state.
    pub step: Option<usize>,
    /// View the board from this seat's knowledge perspective instead of omniscient
    /// spectator view.
    pub as_seat: Option<u8>,
    /// Include log entries from this seq onward (default 0; omit for the full log).
    pub log_from: Option<usize>,
}

/// How `game_recording` presents a finished game's `dominion/events@1` stream.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecordingMode {
    /// One compact digest per turn: plays, choices, passes, trashes, buys, gains, VP/coffers/debt
    /// changes, plus setup and final result. Best default for reading a whole game.
    #[default]
    Turns,
    /// Filtered event list omitting noisy `ask`, `answer`, `phase`, `resolve`, `derived`,
    /// `effect-end`, and `keeping` events.
    Summary,
    /// Every raw `dominion/events@1` event in order.
    Full,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordingParams {
    /// Finished game id.
    pub game: String,
    /// Output format: `turns` (default), `summary`, or `full`. Ignored for filtering when
    /// `types` is given (unless `mode` is `turns`).
    #[serde(default)]
    pub mode: RecordingMode,
    /// Include only turns >= this turn number (each player's turn count, 1-based).
    pub turn_from: Option<u32>,
    /// Include only turns <= this turn number.
    pub turn_to: Option<u32>,
    /// Include only turns taken by this seat index (0-based).
    pub player: Option<u8>,
    /// Explicit `dominion/events@1` event `type` names to keep (e.g. `["turn","play","buy","gain","trash","counter","game-end"]`).
    pub types: Option<Vec<String>>,
    /// Pagination offset into the filtered list (default 0).
    #[serde(default)]
    pub offset: usize,
    /// Maximum items to return (default 200, max 1000).
    pub limit: Option<usize>,
    /// Seat token, needed only for a private game.
    pub token: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct AssembledBlock {
    sequence: u64,
    seat: u8,
    agent: String,
    kind: TranscriptKind,
    block: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    turn: Option<String>,
    text: String,
}

fn kind_included(
    kind: TranscriptKind,
    view: TranscriptView,
    explicit: Option<&[TranscriptKind]>,
) -> bool {
    if let Some(list) = explicit {
        return list.contains(&kind);
    }
    match view {
        TranscriptView::Full => true,
        TranscriptView::Notes => matches!(
            kind,
            TranscriptKind::Plan
                | TranscriptKind::Why
                | TranscriptKind::Standing
                | TranscriptKind::Read
                | TranscriptKind::Reasoning
                | TranscriptKind::Message
                | TranscriptKind::Action
                | TranscriptKind::Evaluation
                | TranscriptKind::Asked
                | TranscriptKind::Answered
                | TranscriptKind::Status
        ),
        TranscriptView::Thinking => matches!(
            kind,
            TranscriptKind::Plan
                | TranscriptKind::Why
                | TranscriptKind::Standing
                | TranscriptKind::Read
                | TranscriptKind::Reasoning
                | TranscriptKind::Message
                | TranscriptKind::Evaluation
                | TranscriptKind::Asked
                | TranscriptKind::Answered
        ),
    }
}

/// Whether `db.transcript(..., notes = true)` can satisfy this query without scanning raw
/// call/result rows.
pub fn transcript_db_notes_only(p: &TranscriptParams) -> bool {
    if p.include_usage {
        return false;
    }
    let needs_non_note = |k: TranscriptKind| !TranscriptKind::FOR_NOTES.contains(&k);
    match &p.kinds {
        Some(list) => !list.iter().copied().any(needs_non_note),
        None => false, // Reasoning and Status are not in FOR_NOTES.
    }
}

pub fn render_transcript(
    game: &str,
    entries: &[TranscriptEntry],
    p: &TranscriptParams,
    next_cursor: u64,
    more_pages: bool,
    only_seat: Option<u8>,
) -> (Value, String) {
    let limit = p
        .limit
        .unwrap_or(DEFAULT_TRANSCRIPT_LIMIT)
        .clamp(1, MAX_TRANSCRIPT_LIMIT);
    let effective_seat = only_seat.or(p.seat);
    let mut blocks: Vec<AssembledBlock> = Vec::new();
    let mut by_key: HashMap<(u8, String, String), usize> = HashMap::new();
    let mut cur_turn: Option<String> = None;
    let mut ledger = UsageLedger::default();
    let mut last_seq = p.after;
    let mut truncated = false;

    for entry in entries {
        if let Some(s) = effective_seat
            && entry.seat != s
        {
            if entry.activity.kind == TranscriptKind::Game
                && entry.activity.text.contains("starts turn")
            {
                cur_turn = Some(entry.activity.text.trim().to_string());
            }
            continue;
        }
        if p.include_usage && !entry.activity.usage.is_empty() {
            ledger.add(
                entry.seat,
                &entry.activity.attempt,
                entry.activity.kind,
                entry.activity.offset,
                entry.activity.usage.clone(),
            );
        }
        if entry.activity.kind == TranscriptKind::Game
            && entry.activity.text.contains("starts turn")
        {
            cur_turn = Some(entry.activity.text.trim().to_string());
        }
        if !kind_included(entry.activity.kind, p.view, p.kinds.as_deref()) {
            last_seq = entry.sequence;
            continue;
        }
        let key = (
            entry.seat,
            entry.activity.attempt.clone(),
            entry.activity.block.clone(),
        );
        if let Some(&idx) = by_key.get(&key) {
            if entry.activity.append {
                blocks[idx].text.push_str(&entry.activity.text);
            } else {
                blocks[idx].text = entry.activity.text.clone();
            }
            blocks[idx].sequence = entry.sequence;
            last_seq = entry.sequence;
        } else {
            if blocks.len() >= limit {
                truncated = true;
                break;
            }
            let idx = blocks.len();
            blocks.push(AssembledBlock {
                sequence: entry.sequence,
                seat: entry.seat,
                agent: entry.agent.clone(),
                kind: entry.activity.kind,
                block: entry.activity.block.clone(),
                turn: cur_turn.clone(),
                text: entry.activity.text.clone(),
            });
            by_key.insert(key, idx);
            last_seq = entry.sequence;
        }
    }

    let more = truncated || more_pages;
    let next = if truncated { last_seq } else { next_cursor };

    let mut text = String::new();
    let _ = writeln!(
        text,
        "TRANSCRIPT {game} ({} blocks{})",
        blocks.len(),
        if more {
            format!(", more after {next}")
        } else {
            String::new()
        }
    );
    let mut printed_turn: Option<&str> = None;
    for b in &blocks {
        if b.turn.as_deref() != printed_turn
            && let Some(t) = b.turn.as_deref()
        {
            let _ = writeln!(text, "\n=== {t} ===");
            printed_turn = Some(t);
        }
        let kind_label = format!("{:?}", b.kind).to_uppercase();
        let body = b.text.trim();
        let _ = writeln!(text, "[P{} {} | {kind_label}] {body}", b.seat, b.agent);
    }

    let usage_json = if p.include_usage {
        let seats = ledger.summaries();
        let totals: UsageTotals = usage_totals(&seats, effective_seat);
        if !seats.is_empty() {
            text.push_str("\nUSAGE\n");
            for s in &seats {
                let cost = s
                    .totals
                    .cost()
                    .map(|m| format!(" ${:.4}", m as f64 / 1_000_000.0))
                    .unwrap_or_default();
                let _ = writeln!(
                    text,
                    "  seat {} {} ({}): in={} cached={} write={} out={} reasoning={}{cost}",
                    s.seat,
                    s.role.label(),
                    s.model,
                    s.totals.uncached,
                    s.totals.cached,
                    s.totals.written,
                    s.totals.output,
                    s.totals.reasoning
                );
            }
        }
        Some(json!({ "seats": seats, "totals": totals }))
    } else {
        None
    };

    let mut value = json!({
        "game": game,
        "blocks": blocks,
        "next": next,
        "more": more,
    });
    if let Some(usage) = usage_json {
        value["usage"] = usage;
    }
    (value, text)
}

pub fn render_watch(watched: &SeatView) -> (Value, String) {
    let mut text = dominion_agent::text::render(&watched.view);
    if !watched.table.players.is_empty() {
        text.push_str("\n\nSPECTATOR TABLE");
        for pt in &watched.table.players {
            let i = usize::from(pt.seat);
            let name = watched
                .view
                .you
                .as_ref()
                .filter(|y| y.index == pt.seat)
                .map(|y| y.name.as_str())
                .or_else(|| {
                    watched
                        .view
                        .opponents
                        .iter()
                        .find(|o| o.index == pt.seat)
                        .map(|o| o.name.as_str())
                })
                .unwrap_or("?");
            let name = watched.meta.seat_display_name(pt.seat, name);
            let _ = write!(text, "\n  P{i} {name}:");
            if !pt.in_play.is_empty() {
                let played: Vec<&str> = pt.in_play.iter().map(|c| c.card.as_str()).collect();
                let _ = write!(text, " play=[{}]", played.join(", "));
            }
            if let Some(top) = &pt.discard_top {
                let _ = write!(text, " discard_top={top}");
            }
            if let Some(score) = &pt.score
                && !score.is_empty()
            {
                let score_parts: Vec<String> = score
                    .iter()
                    .map(|s| {
                        if s.count > 0 {
                            format!("{}×{} ({:+})", s.count, s.card, s.vp)
                        } else {
                            format!("{} ({:+})", s.card, s.vp)
                        }
                    })
                    .collect();
                let _ = write!(text, " | vp: {}", score_parts.join(", "));
            }
        }
    }
    if let Some(replay) = &watched.replay {
        let _ = write!(text, "\n\nREPLAY step {}/{}", replay.step, replay.steps);
        if !replay.turns.is_empty() {
            let turns: Vec<String> = replay
                .turns
                .iter()
                .map(|t| format!("T{} P{}@{}", t.turn, t.player, t.step))
                .collect();
            let _ = write!(text, "\n  turns: {}", turns.join(", "));
        }
    }
    let value = serde_json::to_value(watched).expect("SeatView serializes");
    (value, text)
}

fn event_type_name(what: &What) -> &'static str {
    match what {
        What::Setup(_) => "setup",
        What::Play(_) => "play",
        What::Buy { .. } => "buy",
        What::Resolve { .. } => "resolve",
        What::Name { .. } => "name",
        What::Way { .. } => "way",
        What::Unaffected { .. } => "unaffected",
        What::Call { .. } => "call",
        What::Choose(_) => "choose",
        What::TurnSkipped { .. } => "turn-skipped",
        What::Draw(_) => "draw",
        What::Discard(_) => "discard",
        What::Gain(_) => "gain",
        What::Trash(_) => "trash",
        What::Topdeck(_) => "topdeck",
        What::Bottomdeck(_) => "bottomdeck",
        What::Insert(_) => "insert",
        What::Reveal(_) => "reveal",
        What::Look(_) => "look",
        What::SetAside(_) => "set-aside",
        What::Exile(_) => "exile",
        What::Put(_) => "put",
        What::Return(_) => "return",
        What::Exchange(_) => "exchange",
        What::Pass(_) => "pass",
        What::Shuffle(_) => "shuffle",
        What::Rotate(_) => "rotate",
        What::Add { .. } => "add",
        What::Rename { .. } => "rename",
        What::Turn(_) => "turn",
        What::Phase { .. } => "phase",
        What::Counter(_) => "counter",
        What::GameEnd(_) => "game-end",
        What::Effect(_) => "effect",
        What::EffectChange(_) => "effect-change",
        What::EffectEnd { .. } => "effect-end",
        What::ExtraTurn(_) => "extra-turn",
        What::ExtraTurnRemoved { .. } => "extra-turn-removed",
        What::TurnEnd { .. } => "turn-end",
        What::GameEnding(_) => "game-ending",
        What::Take(_) => "take",
        What::Receive { .. } => "receive",
        What::Token { .. } => "token",
        What::Holding { .. } => "holding",
        What::Pile(_) => "pile",
        What::Landscape { .. } => "landscape",
        What::Notes { .. } => "notes",
        What::Derived { .. } => "derived",
        What::Ask(_) => "ask",
        What::Answer(_) => "answer",
        What::Chance(_) => "chance",
        What::Face { .. } => "face",
        What::Kept { .. } => "kept",
        What::Show(_) => "show",
        What::Mix { .. } => "mix",
    }
}

fn is_summary_event(what: &What) -> bool {
    match what {
        What::Ask(_)
        | What::Answer(_)
        | What::Phase { .. }
        | What::Resolve { .. }
        | What::Derived { .. }
        | What::EffectEnd { .. }
        | What::Kept { .. } => false,
        What::Counter(c) => matches!(
            c.counter.name,
            CounterName::VpTokens
                | CounterName::Coffers
                | CounterName::Debt
                | CounterName::Villagers
                | CounterName::Favors
                | CounterName::Sun
        ),
        _ => true,
    }
}

#[derive(Serialize)]
struct TurnDigest {
    turn: u32,
    player: u8,
    name: String,
    plays: Vec<String>,
    buys: Vec<String>,
    gains: Vec<String>,
    trashes: Vec<String>,
    passes: Vec<String>,
    choices: Vec<String>,
    vp_delta: BTreeMap<u8, i64>,
    coffers_delta: BTreeMap<u8, i64>,
    debt_delta: BTreeMap<u8, i64>,
}

pub fn render_recording(
    game: &str,
    encoding: Encoding,
    bytes: &[u8],
    p: &RecordingParams,
) -> Result<(Value, String), String> {
    let rec = recording::read(encoding, bytes, None)?;
    let limit = p
        .limit
        .unwrap_or(DEFAULT_RECORDING_LIMIT)
        .clamp(1, MAX_RECORDING_LIMIT);

    let mut seats: Vec<String> = Vec::new();
    let mut kingdom: Vec<String> = Vec::new();
    let mut landscapes: Vec<String> = Vec::new();
    let mut end_summary: Option<Value> = None;
    for ev in &rec.events {
        match &ev.what {
            What::Setup(s) => {
                seats = s.seats.clone();
                kingdom = s.kingdom.clone();
                landscapes = s.landscapes.clone();
            }
            What::GameEnd(e) => {
                end_summary = Some(serde_json::to_value(e).unwrap_or(Value::Null));
            }
            _ => {}
        }
    }

    if matches!(p.mode, RecordingMode::Turns) && p.types.is_none() {
        let mut digests: Vec<TurnDigest> = Vec::new();
        let mut cur: Option<TurnDigest> = None;
        for ev in &rec.events {
            match &ev.what {
                What::Turn(t) => {
                    if let Some(d) = cur.take() {
                        digests.push(d);
                    }
                    let name = seats
                        .get(usize::from(t.player))
                        .cloned()
                        .unwrap_or_else(|| format!("P{}", t.player));
                    cur = Some(TurnDigest {
                        turn: t.number,
                        player: t.player,
                        name,
                        plays: vec![],
                        buys: vec![],
                        gains: vec![],
                        trashes: vec![],
                        passes: vec![],
                        choices: vec![],
                        vp_delta: BTreeMap::new(),
                        coffers_delta: BTreeMap::new(),
                        debt_delta: BTreeMap::new(),
                    });
                }
                What::Play(pl) => {
                    if let Some(d) = cur.as_mut() {
                        d.plays.push(pl.card.to_string());
                    }
                }
                What::Buy { card, .. } => {
                    if let Some(d) = cur.as_mut() {
                        d.buys.push(card.clone());
                    }
                }
                What::Gain(m) => {
                    if let Some(d) = cur.as_mut() {
                        for c in &m.cards {
                            if let Some(owner) = m.player
                                && owner != d.player
                            {
                                d.gains.push(format!("P{owner}:{c}"));
                            } else {
                                d.gains.push(c.to_string());
                            }
                        }
                    }
                }
                What::Trash(m) => {
                    if let Some(d) = cur.as_mut() {
                        for c in &m.cards {
                            d.trashes.push(c.to_string());
                        }
                    }
                }
                What::Pass(m) => {
                    if let Some(d) = cur.as_mut() {
                        let who = m
                            .player
                            .map(|pl| format!("P{pl}"))
                            .unwrap_or_else(|| "?".into());
                        let cards: Vec<String> = m.cards.iter().map(ToString::to_string).collect();
                        d.passes.push(format!("{who}:{}", cards.join(",")));
                    }
                }
                What::Choose(ch) => {
                    if let Some(d) = cur.as_mut() {
                        let src = ch.source.as_deref().unwrap_or("?");
                        d.choices.push(format!("{src}:{}", ch.choices.join("/")));
                    }
                }
                What::Counter(c) => {
                    if let Some(d) = cur.as_mut() {
                        let pl = match c.counter.of {
                            dominion_protocol::events::CounterOf::Seat(pl) => pl,
                            _ => d.player,
                        };
                        match c.counter.name {
                            CounterName::VpTokens => {
                                *d.vp_delta.entry(pl).or_default() += c.delta;
                            }
                            CounterName::Coffers => {
                                *d.coffers_delta.entry(pl).or_default() += c.delta;
                            }
                            CounterName::Debt => {
                                *d.debt_delta.entry(pl).or_default() += c.delta;
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(d) = cur.take() {
            digests.push(d);
        }

        let filtered: Vec<TurnDigest> = digests
            .into_iter()
            .filter(|d| p.turn_from.is_none_or(|f| d.turn >= f))
            .filter(|d| p.turn_to.is_none_or(|t| d.turn <= t))
            .filter(|d| p.player.is_none_or(|pl| d.player == pl))
            .collect();
        let total = filtered.len();
        let page: Vec<TurnDigest> = filtered.into_iter().skip(p.offset).take(limit).collect();
        let more = p.offset + page.len() < total;

        let mut text = String::new();
        let _ = writeln!(text, "RECORDING {game} (turns {}/{total})", page.len());
        if !seats.is_empty() {
            let _ = writeln!(text, "  seats: {}", seats.join(", "));
        }
        if !kingdom.is_empty() {
            let _ = writeln!(text, "  kingdom: {}", kingdom.join(", "));
        }
        if !landscapes.is_empty() {
            let _ = writeln!(text, "  landscapes: {}", landscapes.join(", "));
        }
        for d in &page {
            let _ = writeln!(text, "\nT{} (P{} {}):", d.turn, d.player, d.name);
            if !d.plays.is_empty() {
                let _ = writeln!(text, "  play: {}", d.plays.join(", "));
            }
            if !d.choices.is_empty() {
                let _ = writeln!(text, "  choose: {}", d.choices.join(", "));
            }
            if !d.passes.is_empty() {
                let _ = writeln!(text, "  pass: {}", d.passes.join(", "));
            }
            if !d.trashes.is_empty() {
                let _ = writeln!(text, "  trash: {}", d.trashes.join(", "));
            }
            if !d.buys.is_empty() {
                let _ = writeln!(text, "  buy: {}", d.buys.join(", "));
            }
            if !d.gains.is_empty() {
                let _ = writeln!(text, "  gain: {}", d.gains.join(", "));
            }
            let vp: Vec<String> = d
                .vp_delta
                .iter()
                .filter(|&(_, &v)| v != 0)
                .map(|(pl, v)| format!("P{pl} {v:+}"))
                .collect();
            if !vp.is_empty() {
                let _ = writeln!(text, "  vp tokens: {}", vp.join(", "));
            }
        }
        if let Some(end) = &end_summary {
            let _ = writeln!(text, "\nGAME END: {end}");
        }
        let value = json!({
            "game": game,
            "seats": seats,
            "kingdom": kingdom,
            "landscapes": landscapes,
            "turns": page,
            "total": total,
            "offset": p.offset,
            "more": more,
            "game_end": end_summary,
        });
        return Ok((value, text));
    }

    // Event-list mode (`summary` or `full`, or explicit `types`).
    let mut cur_turn: Option<(u32, u8)> = None;
    let mut filtered: Vec<&Event> = Vec::new();
    for ev in &rec.events {
        if let What::Turn(t) = &ev.what {
            cur_turn = Some((t.number, t.player));
        }
        let is_meta = matches!(ev.what, What::Setup(_) | What::GameEnd(_));
        if !is_meta {
            if let Some((turn, pl)) = cur_turn {
                if p.turn_from.is_some_and(|f| turn < f)
                    || p.turn_to.is_some_and(|t| turn > t)
                    || p.player.is_some_and(|wanted| pl != wanted)
                {
                    continue;
                }
            } else if p.turn_from.is_some() || p.turn_to.is_some() || p.player.is_some() {
                continue;
            }
        }
        let keep = match &p.types {
            Some(types) => {
                let name = event_type_name(&ev.what);
                types.iter().any(|t| t.eq_ignore_ascii_case(name))
            }
            None => match p.mode {
                RecordingMode::Full => true,
                RecordingMode::Summary | RecordingMode::Turns => is_summary_event(&ev.what),
            },
        };
        if keep {
            filtered.push(ev);
        }
    }
    let total = filtered.len();
    let page: Vec<&Event> = filtered.into_iter().skip(p.offset).take(limit).collect();
    let more = p.offset + page.len() < total;
    let mut text = String::new();
    let _ = writeln!(
        text,
        "RECORDING {game} (events {}-{}/{total}{})",
        p.offset,
        p.offset + page.len(),
        if more { ", more" } else { "" }
    );
    for ev in &page {
        let line = serde_json::to_string(ev).unwrap_or_default();
        let _ = writeln!(text, "{line}");
    }
    let value = json!({
        "game": game,
        "header": rec.header,
        "events": page,
        "total": total,
        "offset": p.offset,
        "more": more,
    });
    Ok((value, text))
}
