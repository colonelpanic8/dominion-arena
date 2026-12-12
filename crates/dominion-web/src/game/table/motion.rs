//! Cards seen moving, as dominion.games moves them. Just before a new view is applied
//! the page notes where every zone and card is ([`before_change`]); once the table shows
//! the new view, the moves [inferred](crate::game::moves) between the two boards play
//! as ghost cards, each in the way its destination shows arrivals: a played card flies
//! to its slot, a drawn card fades in at its slot in the hand, a bought or gained card
//! rises from its pile and fades, a discarded card sinks out of the hand or slides off
//! the play row, a trashed card tilts and drops, a card looked at turns over into the
//! window showing it. Speed and pauses follow the Animation Type setting's numbers for
//! each kind of move, and live moves queue across changes as dominion.games queues them: on
//! the two slowest, moves along different routes wait for each other. Shuffles aren't
//! shown. Copies travelling between the same stacks share a counted ghost. Ghosts
//! ignore the pointer.

use super::super::moves::{self, Ghost, Loc};
use crate::app::Settings;
use crate::card::{CardBack, CardSize, CardView};
use crate::game::GameCtx;
use crate::game::board::Board;
use crate::platform;
use dioxus::prelude::*;
use dominion_protocol::api::AnimationSpeed;
use std::cell::RefCell;
use std::rc::Rc;

/// More moves than this arriving together are summarised, one ghost per pair of places.
const MAX_GHOSTS: usize = 60;

/// How a kind of move is shown: highlighted (held longer, blocking what follows), normal
/// or minimal (a short fade near the destination); its speed and pause in ms.
type Style = (&'static str, u32, u32);

/// The kinds of moves, as dominion.games classes them. Cards change hands when they are
/// gained, trashed or returned to a pile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// A player's cards changing hands outside their turn (a Curse from a Witch).
    OffTurn = 0,
    /// Another player's cards changing hands on their turn.
    TheirsChanging = 1,
    /// Your cards changing hands on your turn, other than gains (a trash).
    Changing = 2,
    /// Cards taken off a deck to look at or reveal.
    Reveal = 3,
    /// Your gains on your turn.
    Gain = 4,
    Regular = 5,
}

/// Each preset's style for each [`Class`] (by its number), and whether moves along
/// different routes may overlap.
fn preset(speed: AnimationSpeed) -> Option<([Style; 7], bool)> {
    const H: &str = "h";
    const N: &str = "n";
    const M: &str = "m";
    Some(match speed {
        AnimationSpeed::Slow => (
            [
                (H, 350, 800),
                (N, 350, 800),
                (H, 300, 400),
                (H, 350, 0),
                (N, 300, 400),
                (N, 300, 200),
                (N, 200, 0),
            ],
            false,
        ),
        AnimationSpeed::Standard => (
            [
                (H, 350, 750),
                (N, 350, 750),
                (N, 300, 400),
                (H, 350, 0),
                (N, 300, 200),
                (N, 300, 200),
                (N, 200, 0),
            ],
            false,
        ),
        AnimationSpeed::Sprightly => (
            [
                (H, 350, 500),
                (N, 350, 500),
                (N, 300, 0),
                (N, 350, 0),
                (N, 300, 0),
                (N, 300, 150),
                (N, 200, 0),
            ],
            true,
        ),
        AnimationSpeed::Swift => (
            [
                (H, 300, 450),
                (N, 300, 450),
                (N, 200, 0),
                (N, 300, 0),
                (N, 200, 0),
                (M, 250, 150),
                (M, 200, 0),
            ],
            true,
        ),
        AnimationSpeed::Speedy => (
            [
                (H, 300, 300),
                (M, 300, 300),
                (M, 200, 0),
                (M, 300, 0),
                (M, 200, 0),
                (M, 200, 100),
                (M, 200, 0),
            ],
            true,
        ),
        AnimationSpeed::None => return None,
    })
}

fn class_of(g: &Ghost, you: Option<u8>) -> Class {
    if matches!(&g.to, Loc::Mat(_, k) if k == "looking") {
        return Class::Reveal;
    }
    let changing = |l: &Loc| matches!(l, Loc::Pile(_) | Loc::Trash);
    if !changing(&g.from) && !changing(&g.to) {
        return Class::Regular;
    }
    let owner = g.to.owner().or(g.from.owner());
    if owner.is_some() && owner != g.turn {
        Class::OffTurn
    } else if owner != you {
        Class::TheirsChanging
    } else if matches!(g.from, Loc::Pile(_)) {
        Class::Gain
    } else {
        Class::Changing
    }
}

const ANIM_JS: &str = r#"
(() => {
  window.__dtAnim?.dispose();
  const A = window.__dtAnim = { q: [], enabled: true };
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  const shifts = new Set();
  const active = new Map();
  const animate = (el, frames, timing, move = null) => {
    const animation = el.animate(frames, timing);
    active.set(animation, move);
    const done = () => {
      active.delete(animation);
      shifts.delete(animation);
      if (move) {
        move.ghost.remove();
        A.q = A.q.filter(m => m !== move);
      }
    };
    animation.finished.then(done, done);
    return animation;
  };
  A.reset = () => {
    for (const [animation, move] of active) {
      animation.cancel();
      move?.ghost.remove();
    }
    active.clear();
    shifts.clear();
    A.q = [];
    A.snap = null;
  };
  // Pixel coordinates are valid only for the viewport in which they were measured.
  const events = new AbortController();
  const options = { signal: events.signal };
  window.addEventListener('resize', A.reset, options);
  document.addEventListener('visibilitychange', A.reset, options);
  reduced.addEventListener('change', A.reset, options);
  A.dispose = () => {
    events.abort();
    A.reset();
    delete window.__dtAnim;
  };
  A.setEnabled = on => {
    A.enabled = !!on;
    if (!A.enabled) A.reset();
  };
  A.hasSnap = () => !!A.snap;
  A.idle = () => Promise.allSettled([...active.keys()].map(a => a.finished));
  const W = 200, RATIO = 994 / 630;
  const SMOOTH = 'cubic-bezier(.25,.25,.25,1)', EASE_IN = 'cubic-bezier(0,.3,.7,1)';
  const esc = s => CSS.escape(s);
  const isWin = el => el.classList.contains('dt-window');
  // Play order can split copies of a name into several differently sized stacks.
  const stackSize = el => el.classList.contains('dt-slot') && el.dataset.name ? Number(el.dataset.stackSize) || 1 : 1;
  const copyAt = (slots, i) => {
    for (const slot of slots) {
      if (i < slot.count) return slot;
      i -= slot.count;
    }
    return slots.at(-1);
  };
  A.snapshot = () => {
    if (!A.enabled || reduced.matches || document.hidden || !document.querySelector('.dt-root')) {
      A.reset();
      return;
    }
    const anchors = {};
    for (const el of document.querySelectorAll('[data-anchor]')) {
      const k = el.dataset.anchor;
      // An open window showing a zone stands for it rather than its tab.
      if (anchors[k] && (anchors[k].win || !isWin(el))) continue;
      const cards = {};
      const backs = [];
      const named = [...el.querySelectorAll('.dt-c[data-name]')];
      if (el.matches('.dt-c[data-name]')) named.unshift(el);
      for (const c of named) {
        const n = c.dataset.name;
        const r = c.getBoundingClientRect();
        if (n) (cards[n] ??= []).push({ el: c, r, count: stackSize(c) });
        else if (c.classList.contains('dt-turned')) backs.push({ el: c, r });
      }
      const next = el.querySelector('.dt-play-next')?.getBoundingClientRect();
      anchors[k] = { r: el.getBoundingClientRect(), cards, backs, next, win: isWin(el) };
    }
    const slots = new Map();
    for (const el of document.querySelectorAll('.dt-hand > .dt-slot, .dt-opp-hand > .dt-slot, .dt-play > .dt-slot, .dt-supply > .dt-c')) {
      slots.set(el, el.getBoundingClientRect());
    }
    A.snap = { anchors, slots };
  };
  const kind = k => (k || '').split(':')[0];
  const seat = k => { const m = /^[a-z]+:(\d+)/.exec(k); return m ? m[1] : null; };
  const buildAnchorIndex = () => {
    const map = new Map();
    for (const el of document.querySelectorAll('[data-anchor]')) {
      const k = el.dataset.anchor;
      const prev = map.get(k);
      if (!prev) {
        map.set(k, { first: el, best: el });
      } else if (!isWin(prev.best) && isWin(el)) {
        prev.best = el;
      }
    }
    return map;
  };
  const liveAnchor = (index, k) => index.get(k)?.first || null;
  const nowAnchor = (index, k) => {
    const entry = index.get(k);
    if (entry) return entry.best;
    const s = seat(k);
    return s != null ? (index.get('player:' + s)?.first || null) : null;
  };
  const fit = r => Math.min(r.width, r.height / RATIO);
  // The transform drawing the ghost (W wide, scaled to w about its centre) centred on r,
  // moved by dx, dy.
  const at = (r, w, dx = 0, dy = 0, extra = '') => {
    const s = w / W;
    return `translate(${r.left + r.width / 2 - W / 2 + dx}px, ${r.top + r.height / 2 - W * RATIO / 2 + dy}px) scale(${s}) ${extra}`;
  };
  const flat = 'rotate(0deg) rotateY(0deg)';
  const edge = 'rotate(-10deg) rotateY(90deg)';
  // Keyframes and duration for one move, by where it goes and comes from. `win` is the
  // open window it arrives in (the i-th of n arriving there), `back` that it is drawn
  // face down until it turns over (at `faceAt` ms).
  const script = (g, st, r0, w0, r1, w1, opp, win, inverted, toBar) => {
    const [type, S, D] = st;
    const h0 = w0 * RATIO;
    const from = kind(g.from), to = kind(g.to);
    if (win && r1) {
      if (type === 'h' && g.card) {
        const d = win.i * D * 0.3 / Math.max(1, 0.3 * win.n);
        const t1 = 0.6 * S, t2 = 1.2 * S, ms = d + t1 + t2 + D;
        return { frames: [
          { transform: at(r0, w0, 0, 0, flat), offset: 0 },
          { transform: at(r0, w0, 0, 0, flat), offset: d / ms, easing: SMOOTH },
          { transform: at(r1, w1, -0.5 * w1, 0, edge), offset: (d + t1) / ms, easing: SMOOTH },
          { transform: at(r1, w1, 0, 0, flat), offset: (d + t1 + t2) / ms },
          { transform: at(r1, w1, 0, 0, flat), offset: 1 },
        ], ms, landed: true, faceAt: d + t1 };
      }
      if (type === 'n' && g.card) {
        return { frames: [
          { transform: at(r1, w1, -0.5 * w1, 0, edge), easing: SMOOTH },
          { transform: at(r1, w1, 0, 0, flat) },
        ], ms: S, landed: true };
      }
      const t1 = 0.6 * S, ms = t1 + D;
      return { frames: [
        { transform: at(r1, w1, -0.5 * w1), opacity: 0, easing: SMOOTH },
        { transform: at(r1, w1), opacity: 1, offset: t1 / ms },
        { transform: at(r1, w1), opacity: 1 },
      ], ms, landed: true };
    }
    if (toBar && r1) {
      return { frames: [
        { transform: at(r0, w0), opacity: 0 },
        { transform: at(r0, w0), opacity: 1, offset: 0.15, easing: SMOOTH },
        { transform: at(r1, w1), opacity: 0 },
      ], ms: S + 0.2 * D };
    }
    if (to === 'pile') {
      // A return can end at a narrow non-Supply strip. Shrink into the
      // actual pile, even when the card's stay in play was only temporary.
      const end = r1 ? at(r1, Math.min(w0, fit(r1))) : at(r0, w0 * 0.6);
      return { frames: [
        { transform: at(r0, w0), opacity: 1, easing: SMOOTH },
        { transform: end, opacity: 0 },
      ], ms: type === 'm' ? S : 1.3 * S };
    }
    if (type === 'm' && r1) {
      const mx = r0.left + (r1.left - r0.left) * 0.8, my = r0.top + (r1.top - r0.top) * 0.8;
      const mid = { left: mx, top: my, width: r1.width, height: r1.height };
      return { frames: [{ transform: at(mid, w1), opacity: 0, easing: SMOOTH }, { transform: at(r1, w1), opacity: 1 }], ms: S, landed: true };
    }
    if (to === 'hand' && r1) {
      const h1 = w1 * RATIO;
      const dy = opp ? -0.4 * h1 : 0.4 * h1;
      return { frames: [{ transform: at(r1, w1, -0.2 * w1, dy), opacity: 0, easing: SMOOTH }, { transform: at(r1, w1), opacity: 1 }], ms: S + 0.2 * D, landed: true };
    }
    if (from === 'pile') {
      if (type === 'h') {
        return { frames: [
          { transform: at(r0, w0), opacity: 1, easing: SMOOTH },
          { transform: at(r0, w0 * 1.2, 0, -0.4 * h0), opacity: 1, offset: 0.25 },
          { transform: at(r0, w0 * 1.2, 0, -0.4 * h0), opacity: 1, offset: 0.75, easing: SMOOTH },
          { transform: at(r0, w0 * 1.2, 0, -0.6 * h0), opacity: 0 },
        ], ms: 0.8 * S + D + S };
      }
      const t1 = 0.8 * S, t2 = 0.5 * S;
      return { frames: [
        { transform: at(r0, w0), opacity: 1, easing: SMOOTH },
        { transform: at(r0, w0 * 1.1, 0, -0.4 * h0), opacity: 1, offset: t1 / (t1 + t2), easing: SMOOTH },
        { transform: at(r0, w0 * 1.1, 0, -0.6 * h0), opacity: 0 },
      ], ms: t1 + t2 };
    }
    if (to === 'trash') {
      const a = (Math.random() * 40 - 20).toFixed(1);
      const t1 = 0.8 * S, t2 = 1.2 * S;
      return { frames: [
        { transform: at(r0, w0, 0, 0, 'rotate(0deg)'), opacity: 1, easing: SMOOTH },
        { transform: at(r0, w0, 0, 0.1 * h0, `rotate(${a}deg)`), opacity: 1, offset: t1 / (t1 + t2), easing: EASE_IN },
        { transform: at(r0, w0, 0, 0.3 * h0, `rotate(${a / 2}deg)`), opacity: 0 },
      ], ms: t1 + t2 };
    }
    if (to === 'discard' && from === 'hand') {
      return { frames: [
        { transform: at(r0, w0), opacity: 1, easing: EASE_IN },
        { transform: at(r0, w0 * 0.6, 0, 0.9 * h0), opacity: 0 },
      ], ms: 0.7 * S };
    }
    if (to === 'discard') {
      return { frames: [
        { transform: at(r0, w0), opacity: 1, easing: EASE_IN },
        { transform: at(r0, w0, -0.3 * w0, 0), opacity: 0 },
      ], ms: 0.7 * S };
    }
    if (!r1 || to === 'deck' || to === 'zone') {
      const dy = r0.top < 0 ? 0.6 * h0 : -0.6 * h0;
      return { frames: [
        { transform: at(r0, w0), opacity: 1, easing: SMOOTH },
        { transform: at(r0, w0, 0, dy), opacity: 0 },
      ], ms: S };
    }
    const spin = inverted && from === 'hand' ? 'rotate(180deg)' : 'rotate(0deg)';
    const fly = 1.5 * S, hold = (type === 'h' ? 0.5 : 0.2) * D;
    return { frames: [
      { transform: at(r0, w0, 0, 0, spin), opacity: 1, easing: SMOOTH },
      { transform: at(r1, w1, 0, 0, 'rotate(0deg)'), opacity: 1, offset: fly / (fly + hold) },
      { transform: at(r1, w1, 0, 0, 'rotate(0deg)'), opacity: 1 },
    ], ms: fly + hold, landed: true };
  };
  // When a move may start, as dominion.games' AnimationDirector queues them: after every
  // highlighted move before it; on the slow presets after every earlier move along
  // another route, on the others after earlier moves bringing cards to where it takes
  // one from; and never before an earlier move taking cards from where it brings one.
  const when = (t0, g, concurrent) => {
    const key = g.from + '>' + g.to;
    let t = t0;
    for (const m of A.q) {
      if (m.hl || (concurrent ? m.to === g.from : m.key !== key)) t = Math.max(t, m.end);
      if (m.from === g.to) t = Math.max(t, m.start);
    }
    return t;
  };
  // Live turns can arrive faster than a single flight. Leave at most one
  // regular move of backlog, keeping all delays and handoffs in proportion.
  const catchUp = (now, budget) => {
    const remaining = A.q.reduce((ms, m) => Math.max(ms, m.end - now), 0);
    if (remaining <= budget) return;
    const scale = budget / remaining;
    for (const anim of active.keys()) anim.playbackRate /= scale;
    for (const m of A.q) {
      m.start = now + (m.start - now) * scale;
      m.end = now + (m.end - now) * scale;
    }
  };
  // Keep a landing attached to its slot if a later live update moves the
  // hand or compresses the play row while the card is still travelling.
  const follow = (m, now, relayout, render) => {
    if (!m.slot || !m.target?.isConnected) return;
    const r = m.target.getBoundingClientRect();
    const x = r.left - m.slot.left, y = r.top - m.slot.top;
    if (Math.abs(x) < 1 && Math.abs(y) < 1) return;
    m.dx = (m.dx || 0) + x;
    m.dy = (m.dy || 0) + y;
    m.slot = r;
    const before = getComputedStyle(m.ghost).translate;
    const after = m.dx + 'px ' + m.dy + 'px';
    render.push(() => {
      m.shift?.cancel();
      m.ghost.style.translate = after;
      m.shift = animate(m.ghost, [{ translate: before }, { translate: after }],
        { duration: Math.min(relayout, m.end - now), easing: SMOOTH });
    });
  };
  // A full row puts its last card against the right edge. Use the same
  // spacing as a row with one more slot while a temporary card is there.
  const makeRoom = (arrival, end, relayout, render) => {
    const { row, slot, start } = arrival;
    if (!row?.classList.contains('dt-play')) return;
    const cards = row.querySelectorAll(':scope > .dt-slot');
    if (cards.length < 2) return;
    const left = cards[0].getBoundingClientRect().left;
    const stride = (slot.left - left) / cards.length;
    const hold = end - start;
    const duration = hold + relayout;
    cards.forEach((el, i) => {
      const dx = left + i * stride - el.getBoundingClientRect().left;
      if (dx > -1) return;
      const translate = dx + 'px 0';
      render.push(() => shifts.add(animate(el, [
        { translate: 'none', easing: SMOOTH },
        { translate, offset: Math.min(relayout, hold) / duration },
        { translate, offset: hold / duration, easing: SMOOTH },
        { translate: 'none' },
      ], { delay: start, duration })));
    });
  };
  // A card taken off a deck to look at that no window showed, and then moved on, is seen
  // going straight from the deck.
  const unlook = (ghosts, snap, index) => {
    const shown = k => (snap.anchors[k] && snap.anchors[k].win) || isWin(nowAnchor(index, k) || document.body);
    const out = [];
    ghosts.forEach(g => {
      if (kind(g.from) === 'zone' && g.from.endsWith(':looking') && !shown(g.from)) {
        const i = out.findIndex(h => h.to === g.from && !h.on && (!h.card || !g.card || h.card === g.card));
        if (i >= 0) {
          const h = out.splice(i, 1)[0];
          out.push(Object.assign({}, g, { from: h.from, card: g.card || h.card, on: true }));
          return;
        }
      }
      out.push(g);
    });
    return out;
  };
  const showCount = ({ ghost, count }) => {
    if (count < 2) return;
    const badge = ghost.querySelector('.dt-ghost-n') || document.createElement('span');
    badge.className = 'dt-ghost-n';
    badge.textContent = '×' + count;
    if (!badge.parentNode) ghost.appendChild(badge);
  };
  A.play = (all, styles, concurrent, you) => {
    const snap = A.snap;
    A.snap = null;
    if (!A.enabled || !snap || reduced.matches || document.hidden || !styles) return;
    if (typeof all === 'string') all = JSON.parse(all);
    if (typeof styles === 'string') styles = JSON.parse(styles);
    // snapshot() captured the visible positions mid-flight. Measure targets without
    // the previous transforms and finish all layout reads before starting new ones.
    for (const shift of shifts) shift.cancel();
    shifts.clear();
    const render = [];
    const anchorIndex = buildAnchorIndex();
    const ghosts = unlook(all, snap, anchorIndex);
    const t0 = performance.now();
    A.q = A.q.filter(m => m.end > t0);
    const relayout = styles[6][1];
    catchUp(t0, styles[5][1] + styles[5][2]);
    const arrivals = new Map(A.q.filter(m => m.slot).map(m => [m.target, m]));
    const targets = new Map();
    const row = document.querySelector('.dt-play');
    let kingdomMoves = false;
    for (const [el, r0] of snap.slots) {
      if (!el.isConnected) continue;
      const r1 = el.getBoundingClientRect();
      if (!(r1.width > 0)) continue;
      const dx = r0.left + r0.width / 2 - r1.left - r1.width / 2, dy = r0.top + r0.height / 2 - r1.top - r1.height / 2;
      const sx = r0.width / r1.width, sy = r0.height / r1.height;
      if (Math.abs(dx) < 1 && Math.abs(dy) < 1 && Math.abs(sx - 1) < 0.01 && Math.abs(sy - 1) < 0.01) continue;
      const supply = el.parentElement.classList.contains('dt-supply');
      kingdomMoves ||= supply;
      render.push(() => {
        // A reused slot can hold a completely new stack after Clean-up.
        if (targets.has(el)) return;
        const incoming = arrivals.get(el);
        const duration = incoming ? Math.min(relayout, incoming.end - t0) : relayout;
        shifts.add(animate(el, [
          { transform: `translate(${dx}px, ${dy}px) scale(${sx}, ${sy})` }, { transform: 'none' },
        ], { duration, delay: supply ? clearRow : 0, fill: 'backwards', easing: SMOOTH }));
      });
    }
    const pool = document.getElementById('dt-ghost-pool');
    if (!pool) return;
    const root = document.querySelector('.dt-root') || document.body;
    const poolBack = pool.querySelector('[data-ghost-back]');
    const poolFaces = new Map();
    for (const el of pool.querySelectorAll('[data-ghost]')) {
      poolFaces.set(el.dataset.ghost, el);
    }
    const into = {}, going = {};
    for (const g of ghosts) {
      into[g.to] = (into[g.to] || 0) + 1;
      if (g.card) going[g.from + '|' + g.card] = (going[g.from + '|' + g.card] || 0) + 1;
    }
    const seen = {}, left = {}, landed = {};
    const passing = new Map();
    let group = null;
    ghosts.forEach(g => {
      const st = styles[g.cls];
      const src = snap.anchors[g.from] || (seat(g.from) != null && snap.anchors['player:' + seat(g.from)]);
      const live = liveAnchor(anchorIndex, g.to);
      const dest = nowAnchor(anchorIndex, g.to);
      if (!src) return;
      const key = g.from + '>' + g.to;
      // With three or more players the next player's hand can take over
      // the same space. Send a single counted draw to the owner's bar.
      const toBar = !live && dest && kind(g.to) === 'hand';
      if (toBar && kind(g.from) === 'deck') {
        if (group?.key === key) {
          group.count += g.count;
          return;
        }
        g = { ...g, card: null };
      }
      // Copies of a card leave from each of their places in turn, and arrive at the last
      // ones of their name there.
      const copies = g.card && src.cards[g.card];
      const leaving = g.from + '|' + g.card;
      const from1 = copies && copyAt(copies, left[leaving] = (left[leaving] ?? -1) + 1);
      const arrival = passing.get(g.from + '|' + g.card);
      // Face-down hands have individual slots, with no association between a
      // position and a card name. Keep the leftmost backs when the hand shrinks.
      const back = kind(g.from) === 'hand' && src.backs.length ? src.backs.pop() : null;
      const source = (from1 || back)?.el;
      const incoming = arrivals.get(source);
      const r0 = arrival?.slot || incoming?.slot || from1?.r || back?.r || src.next || src.r;
      const w0 = r0 === src.r ? fit(r0) : r0.width;
      const sel = g.card ? `.dt-c[data-name="${esc(g.card)}"]` : null;
      const backs = dest?.classList.contains('dt-opp-hand') && dest.querySelectorAll('.dt-turned');
      const hidden = !!backs?.length;
      const there = hidden ? backs : dest && sel ? (dest.matches(sel) ? [dest] : [...dest.querySelectorAll(sel)]) : [];
      const landing = hidden ? g.to : g.to + '|' + g.card;
      const k = landed[landing] = (landed[landing] ?? -1) + 1;
      const was = snap.anchors[g.to];
      // The copies there before that stay: the cards after them are new.
      const previous = was?.cards[g.card]?.reduce((n, c) => n + c.count, 0) || 0;
      const stay = Math.max(0, hidden ? there.length - into[g.to] : previous - (going[landing] || 0));
      const slots = Array.from(there, el => ({ el, count: stackSize(el) }));
      const destCard = copyAt(slots, stay + k)?.el || null;
      const fresh = destCard && (!stay || copyAt(slots, stay - 1)?.el !== destCard);
      // Horse and other cards that immediately leave play need the same slot on both legs.
      const slot = !destCard && kind(g.to) === 'inplay'
        && (dest?.querySelector('.dt-play-next')?.getBoundingClientRect() || was?.next);
      const old = !live && !toBar && snap.anchors[g.to];
      const r1raw = slot || old?.r || (destCard || dest)?.getBoundingClientRect();
      const r1 = r1raw && r1raw.width > 0 && r1raw.bottom > 0 && r1raw.top < innerHeight ? r1raw : null;
      const w1 = r1 ? (destCard || slot ? r1.width : fit(r1)) : w0;
      if (!(w0 > 0)) return;
      const opp = seat(g.to) != null && seat(g.to) !== String(you) && kind(g.to) === 'hand'
        || seat(g.from) != null && seat(g.from) !== String(you) && kind(g.from) === 'hand';
      const i = seen[g.to] = (seen[g.to] ?? -1) + 1;
      const win = dest && isWin(dest) && destCard ? { i, n: into[g.to] } : null;
      // Autoplay sends separate views for identical cards. Coalesce only visible
      // stacks, never distinct slots, hidden cards or individual reveals.
      const gain = kind(g.from) === 'pile' && kind(g.to) === 'discard';
      const stack = g.card && !hidden && !back && !win && !slot && !arrival
        && (gain || [kind(g.from), kind(g.to)].some(k => k === 'hand' || k === 'inplay'));
      if (stack) {
        const last = A.q.at(-1);
        const prior = last?.key === key && A.q.findLast(m => m.start === last.start && m.key === key
          && m.card === g.card && m.source === source && m.target === destCard);
        if (prior) {
          prior.count += g.count;
          if (prior.ghost.isConnected) render.push(() => showCount(prior));
          return;
        }
      }
      const sc = script(g, st, r0, w0, r1, w1, opp, win, !!back, toBar);
      // The cards of one move start together.
      const t = group?.key === key ? group.start : when(t0, g, concurrent);
      const start = t - t0;
      const face = g.card && !hidden ? poolFaces.get(g.card) : poolBack;
      if (!face) return;
      const ghost = face.cloneNode(true);
      ghost.removeAttribute('data-ghost');
      ghost.removeAttribute('data-ghost-back');
      ghost.classList.add('dt-ghost');
      ghost.style.width = W + 'px';
      if (kind(g.to) === 'inplay' || (kind(g.from) === 'inplay' && !sc.landed)) ghost.classList.add('dt-ghost-play');
      // The leftmost backs overlap the next ones. Draw under the kept
      // backs and the corner tabs, even when the whole hand is replaced.
      if (hidden) ghost.style.zIndex = Number(getComputedStyle(dest).zIndex) - 1 - k;
      // Clean-up lists cards by name, but the row overlaps in play order.
      if (kind(g.from) === 'inplay' && kind(g.to) === 'discard' && source?.style.zIndex) {
        ghost.style.zIndex = Math.min(899, Number(source.style.zIndex));
      }
      const move = { key, from: g.from, to: g.to, start: t, end: t + sc.ms, hl: st[0] === 'h',
        card: stack ? g.card : null, source, target: destCard, ghost, count: g.count,
        slot: sc.landed && destCard ? r1 : null };
      if (arrival) {
        makeRoom(arrival, start, relayout, render);
        passing.delete(leaving);
      }
      if (slot && sc.landed) passing.set(landing, { slot, row: dest, start, end: move.end });
      // A gain can enter the hand, leave it and be redrawn in one update.
      if (kind(g.to) === 'hand' && move.slot && fresh && !hidden && going[landing]) {
        passing.set(landing, { slot: move.slot, end: move.end });
      }
      if (gain && g.card) passing.set(landing, { end: move.end });
      group = move;
      A.q.push(move);
      if (sc.landed && fresh) targets.set(destCard, start + sc.ms);
      render.push(() => {
        showCount(move);
        if (sc.faceAt != null && poolBack) {
          const b = poolBack.cloneNode(true);
          b.removeAttribute('data-ghost-back');
          b.style.cssText = 'position:absolute;inset:0;margin:0;';
          ghost.appendChild(b);
          const k = sc.faceAt / sc.ms;
          animate(b, [{ opacity: 1 }, { opacity: 1, offset: k }, { opacity: 0, offset: Math.min(1, k + 0.001) }, { opacity: 0 }],
            { duration: Math.max(1, sc.ms), delay: start, fill: 'both' });
        }
        root.appendChild(ghost);
        // Keep a departing card in place after it arrives. A pile already
        // shows its own face, so hide its ghost until the gain starts.
        const pending = arrival || incoming;
        const hideFor = pending ? pending.end - t0 : kind(g.from) === 'pile' ? start : 0;
        if (hideFor > 0) {
          animate(ghost, [{ visibility: 'hidden' }, { visibility: 'hidden' }], { duration: hideFor });
        }
        animate(ghost, sc.frames, { duration: Math.max(1, sc.ms), delay: start, fill: 'both' }, move);
      });
    });
    for (const [el, move] of arrivals) {
      if (targets.has(el)) move.slot = null;
      else follow(move, t0, relayout, render);
    }
    // At a change of turn the kingdom and play area trade places. Wait
    // for the old cards to leave before sliding piles into their space.
    const clearRow = A.q.reduce((ms, m) => kind(m.from) === 'inplay' && m.from !== row?.dataset.anchor
      ? Math.max(ms, m.end - t0) : ms, 0);
    const hand = document.querySelector('.dt-opp-hand');
    if (hand && !snap.anchors[hand.dataset.anchor]) {
      const clearHand = A.q.reduce((ms, m) => kind(m.from) === 'hand' && !liveAnchor(anchorIndex, m.from)
        ? Math.max(ms, m.end - t0) : ms, 0);
      if (clearHand) shifts.add(animate(hand, [{ opacity: 0 }, { opacity: 1 }],
        { duration: relayout, delay: clearHand, fill: 'backwards' }));
    }
    for (const draw of render) draw();
    if (kingdomMoves && row?.querySelector('.dt-slot')) {
      shifts.add(animate(row, [{ opacity: 0 }, { opacity: 1 }],
        { duration: relayout * 0.3, delay: clearRow + relayout * 0.7, fill: 'backwards' }));
    }
    for (const [el, duration] of targets) {
      animate(el, [{ opacity: 0 }, { opacity: 0, offset: 0.99 }, { opacity: 1 }], { duration });
    }
  };
})();
"#;

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod js {
    use wasm_bindgen::{JsCast, JsValue};

    fn anim_method(name: &str) -> Option<(JsValue, js_sys::Function)> {
        let win = web_sys::window()?;
        let anim = js_sys::Reflect::get(&win, &JsValue::from_str("__dtAnim")).ok()?;
        if anim.is_undefined() || anim.is_null() {
            return None;
        }
        let f = js_sys::Reflect::get(&anim, &JsValue::from_str(name))
            .ok()?
            .dyn_into::<js_sys::Function>()
            .ok()?;
        Some((anim, f))
    }

    pub fn snapshot() {
        if let Some((anim, f)) = anim_method("snapshot") {
            let _ = f.call0(&anim);
        }
    }

    pub fn reset() {
        if let Some((anim, f)) = anim_method("reset") {
            let _ = f.call0(&anim);
        }
    }

    pub async fn wait_for_motion() {
        if let Some((anim, f)) = anim_method("idle")
            && let Ok(value) = f.call0(&anim)
            && let Ok(promise) = value.dyn_into::<js_sys::Promise>()
        {
            let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
        }
    }

    pub fn set_enabled(on: bool) {
        if let Some((anim, f)) = anim_method("setEnabled") {
            let _ = f.call1(&anim, &JsValue::from_bool(on));
        }
    }

    pub fn has_snap() -> bool {
        anim_method("hasSnap")
            .and_then(|(anim, f)| f.call0(&anim).ok())
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    pub fn play(ghosts_json: &str, styles_json: &str, concurrent: bool, you: Option<u8>) {
        if let Some((anim, f)) = anim_method("play") {
            let you_val = you.map_or(JsValue::NULL, |y| JsValue::from_f64(f64::from(y)));
            let _ = f.call4(
                &anim,
                &JsValue::from_str(ghosts_json),
                &JsValue::from_str(styles_json),
                &JsValue::from_bool(concurrent),
                &you_val,
            );
        }
    }
}

#[cfg(not(all(feature = "web", target_arch = "wasm32")))]
mod js {
    pub fn snapshot() {}
    pub fn reset() {}
    pub async fn wait_for_motion() {}
    pub fn set_enabled(_on: bool) {}
    pub fn has_snap() -> bool {
        false
    }
    pub fn play(_ghosts_json: &str, _styles_json: &str, _concurrent: bool, _you: Option<u8>) {}
}

/// Notes where everything is on the table, before a new view changes it.
pub fn before_change() {
    js::snapshot();
}

pub use js::wait_for_motion;

/// Discards motions from the replay position that is about to be replaced.
pub fn reset_motion() {
    js::reset();
}

/// The ghosts of one change and how they move.
#[derive(Clone, Debug, PartialEq)]
pub struct Flight {
    pub seq: u64,
    pub ghosts: Vec<(Ghost, Class)>,
    pub speed: AnimationSpeed,
    /// The seat drawn at the bottom, whose hand isn't an opponent's upside-down one.
    pub you: Option<u8>,
}

#[derive(Default)]
struct Last {
    board: Option<Rc<Board>>,
    game_id: Option<String>,
    log_len: usize,
    seat: Option<u8>,
    seq: u64,
    undos: u64,
    jumps: u64,
}

/// Animates the table's changes; the flight is for [`GhostPool`] to draw its cards.
pub fn use_motion(board: Memo<Option<Rc<Board>>>, game: GameCtx) -> Signal<Option<Flight>> {
    let settings = use_context::<Settings>().0;
    use_hook(|| platform::run_js(ANIM_JS));
    use_drop(|| platform::run_js("window.__dtAnim?.dispose()"));
    use_effect(move || {
        let s = settings.read();
        js::set_enabled(s.web_animations && s.web_animation_speed != AnimationSpeed::None);
    });
    let mut flight = use_signal(|| None::<Flight>);
    let last = use_hook(|| Rc::new(RefCell::new(Last::default())));
    let last_a = last.clone();
    use_effect(move || {
        let b = board.read().clone();
        // A seek or a log rewrite can leave the rendered board unchanged.
        let st = game.state.read();
        let game_id = st.view.as_ref().and_then(|v| v.game.id.as_ref());
        let seat = st.view.as_ref().and_then(|v| v.seat);
        let log_len = st.log.len();
        let undos = st.undos;
        let jumps = st.jumps;
        let mut l = last_a.borrow_mut();
        let s = settings.peek();
        if l.game_id.as_ref() != game_id
            || l.seat != seat
            || l.undos != undos
            || l.jumps != jumps
            || log_len < l.log_len
        {
            reset_motion();
        } else if let (Some(old), Some(new)) = (&l.board, &b)
            // Official replays can update the log before the cards move, or
            // rewrite the last line as each Treasure is added to a stack.
            && (log_len > l.log_len || !Rc::ptr_eq(old, new))
            && s.web_animations
            && s.web_animation_speed != AnimationSpeed::None
            && js::has_snap()
        {
            let (before, added) = st.log.split_at(l.log_len);
            let inf = moves::infer_after(old, new, before.last(), added);
            if !inf.moves.is_empty() {
                // For someone watching, the player drawn where "you" would be.
                let you = new.front().map(|y| y.seat);
                let ghosts = moves::ghosts(&inf.moves, MAX_GHOSTS)
                    .into_iter()
                    .map(|g| {
                        let c = class_of(&g, you);
                        (g, c)
                    })
                    .collect();
                let seq = l.seq + 1;
                l.seq = seq;
                flight.set(Some(Flight {
                    seq,
                    ghosts,
                    speed: s.web_animation_speed,
                    you,
                }));
            }
        }
        l.board = b;
        l.game_id = game_id.cloned();
        l.log_len = log_len;
        l.seat = seat;
        l.undos = undos;
        l.jumps = jumps;
    });
    use_effect(move || {
        let Some(f) = flight.read().clone() else {
            return;
        };
        let Some((styles, concurrent)) = preset(f.speed) else {
            return;
        };
        let ghosts: Vec<serde_json::Value> = f
            .ghosts
            .iter()
            .map(|(g, c)| {
                serde_json::json!({
                    "card": g.card,
                    "from": g.from.anchor(),
                    "to": g.to.anchor(),
                    "count": g.count,
                    "cls": *c as u8,
                })
            })
            .collect();
        let styles: Vec<serde_json::Value> = styles
            .iter()
            .map(|(t, s, d)| serde_json::json!([t, s, d]))
            .collect();
        let json = serde_json::Value::Array(ghosts).to_string();
        let styles = serde_json::Value::Array(styles).to_string();
        js::play(&json, &styles, concurrent, f.you);
    });
    flight
}

/// The faces ghosts are cloned from, out of sight.
#[component]
pub fn GhostPool(flight: Signal<Option<Flight>>) -> Element {
    let flight = flight.read();
    let mut names: Vec<String> = flight
        .iter()
        .flat_map(|f| f.ghosts.iter().filter_map(|(g, _)| g.card.clone()))
        .collect();
    names.sort();
    names.dedup();
    rsx! {
        div { id: "dt-ghost-pool", "aria-hidden": "true",
            div { class: "dt-c dt-full", "data-ghost-back": "1",
                CardBack { size: CardSize::Full }
            }
            for n in names.iter() {
                div { key: "{n}", class: "dt-c dt-full", "data-ghost": "{n}",
                    CardView { name: n.clone(), size: CardSize::Full }
                }
            }
        }
    }
}
