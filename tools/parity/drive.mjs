// Steers a game to a scenario's position through the HTTP API, as its seats.
//
// Steps, each answered by whichever seat is deciding:
//   "play X"      play X from hand            "buy X"     buy X (a card, Event, ...)
//   "treasures"   play every Treasure in hand  "end"       end the current phase
//   "pick X, Y"   choose the options naming X and Y (a card or words of the label)
//   "none"        choose nothing               "default"   the least the decision allows
//   "turn A, B"   a whole turn: Actions, Treasures, then the first of A, B, ... it can
//                 buy, answering anything asked on the way with "default"
//   "turns N A, B"  N turns of "turn A, B"
//   "spree N A, B"  N turns buying as many of A, B, ... as each can, in that order
//   "act"         play Actions, then Treasures, and stop before buying
//   "villages"    from now on, turns play the Actions giving the most +Actions first
//   "nights"      from now on, turns play Night cards in the Night phase
//   "debts"       from now on, turns pay off what Debt they can before buying
//   "prefer X, Y" from now on, answer other questions with the options naming X or Y
//                 where there are any ("prefer" alone: the least again)
//   "until P X+Y & Q Z: A, B"  turns of "turn A, B" until P (Alice or Bob) starts a
//                 turn holding X and Y, while Q holds Z
//   "resign P"    P (a player's name) resigns
//   "turns" and "spree" stop early when the game ends
// A step may also be a function of the driver.
export class Driver {
  constructor(arena, game, seats) {
    this.arena = arena;
    this.game = game;
    this.seats = seats; // name -> session cookie
    this.prefer = [];
  }

  async init() {
    const { json } = await this.arena.api('GET', '/cards');
    this.types = new Map(json.map((c) => [c.name, c.types]));
    this.piles = new Map(json.filter((c) => c.pile).map((c) => [c.name, c.pile]));
    this.actions = new Map(json.map((c) => [c.name, Number(/\+(\d+) Actions?/.exec(c.text)?.[1] ?? 0)]));
  }

  /// `card` is `name`, or with `byPile` a card of the split or mixed pile named `name`
  /// (Augurs, Castles).
  isOf(card, name) {
    return card === name || (this.byPile && this.piles.get(card) === name);
  }

  is(card, type) {
    return (this.types.get(card) ?? []).includes(type);
  }

  async deciding() {
    for (const [name, cookie] of Object.entries(this.seats)) {
      const { view } = await this.arena.view(this.game, cookie);
      if (view.decision) return { name, cookie, view, decision: view.decision };
    }
    return null;
  }

  async answer(d, indices) {
    await this.arena.answer(this.game, d.cookie, { decision: d.decision.id, indices });
  }

  async fallback(d) {
    const dec = d.decision;
    if (dec.kind === 'turn') {
      const end = dec.options.find((o) => o.action === 'end-phase');
      if (end) return this.answer(d, [end.index]);
    }
    if (dec.nameAny) {
      return this.arena.answer(this.game, d.cookie, { decision: dec.id, name: 'Copper' });
    }
    const n = Math.max(0, dec.min ?? 0);
    const opts = dec.options ?? [];
    const liked = this.prefer.flatMap((want) => opts.filter((o) => names(o, want)));
    if (liked.length) {
      const max = dec.max ?? opts.length;
      const picked = [...new Set(liked)].slice(0, max);
      for (const o of opts) if (picked.length < n && !picked.includes(o)) picked.push(o);
      return this.answer(d, picked.map((o) => o.index));
    }
    return this.answer(d, opts.slice(0, n).map((o) => o.index));
  }

  async run(steps) {
    for (const step of steps) await this.step(step);
  }

  async step(step) {
    if (typeof step === 'function') return step(this);
    const [verb, ...rest] = step.split(' ');
    const arg = rest.join(' ');
    if (verb === 'resign') {
      return this.arena.api('POST', `/games/${encodeURIComponent(this.game)}/resign`, {}, this.seats[arg]);
    }
    const list = arg ? arg.split(',').map((s) => s.trim()).filter(Boolean) : [];
    const d = await this.deciding();
    if (!d && (verb === 'turns' || verb === 'spree')) return;
    if (!d) throw new Error(`"${step}": nobody is deciding`);
    const opts = d.decision.options ?? [];
    const find = (pred, what) => {
      const o = opts.find(pred);
      if (!o) throw new Error(`"${step}": ${d.name} has no option to ${what} (${opts.map((o) => o.label).join(' | ')})`);
      return o;
    };
    switch (verb) {
      case 'play':
        return this.answer(d, [find((o) => o.action === 'play' && o.card === arg, `play ${arg}`).index]);
      case 'buy':
        return this.answer(d, [find((o) => buying(o) && o.card === arg, `buy ${arg}`).index]);
      case 'end':
        return this.answer(d, [find((o) => o.action === 'end-phase', 'end the phase').index]);
      case 'treasures':
        return this.treasures(d.name);
      case 'pick': {
        const picked = list.map((want) => find((o) => names(o, want), `pick ${want}`).index);
        return this.answer(d, picked);
      }
      case 'none':
        return this.answer(d, []);
      case 'default':
        return this.fallback(d);
      case 'turn':
        return this.turn(list);
      case 'turns':
      case 'spree': {
        const [n, ...first] = arg.split(' ');
        const buys = first.join(' ').split(',').map((s) => s.trim()).filter(Boolean);
        for (let i = 0; i < Number(n) && (await this.deciding()); i++) await this.turn(buys, verb === 'spree');
        return;
      }
      case 'until':
        return this.untilHolding(arg);
      case 'act':
        return this.act();
      case 'villages':
        this.villagesFirst = true;
        return;
      case 'nights':
        this.nights = true;
        return;
      case 'debts':
        this.debts = true;
        return;
      case 'prefer':
        this.prefer = list;
        return;
      default:
        throw new Error(`unknown step "${step}"`);
    }
  }

  async treasures(who) {
    for (;;) {
      const d = await this.deciding();
      if (!d || d.name !== who || d.decision.kind !== 'turn') return;
      const o = d.decision.options.find((o) => o.action === 'play' && this.is(o.card, 'Treasure'));
      if (!o) return;
      await this.answer(d, [o.index]);
    }
  }

  async holds(who, cards) {
    const { view } = await this.arena.view(this.game, this.seats[who]);
    const hand = { ...(view.you?.hand?.known ?? {}) };
    return cards.every((c) => (hand[c] = (hand[c] ?? 0) - 1) >= 0);
  }

  async untilHolding(arg) {
    const [cond, buyList = ''] = arg.split(':');
    const groups = cond.split('&').map((g) => {
      const [who, cards] = g.trim().split(/ (.*)/);
      return { who, cards: cards.split('+').map((s) => s.trim()) };
    });
    const buys = buyList.split(',').map((s) => s.trim()).filter(Boolean);
    for (let i = 0; i < 80; i++) {
      const d = await this.deciding();
      if (!d) throw new Error(`until ${arg}: nobody is deciding`);
      if (d.name === groups[0].who && d.decision.kind === 'turn') {
        let all = true;
        for (const g of groups) all &&= await this.holds(g.who, g.cards);
        if (all) return;
      }
      await this.turn(buys);
    }
    throw new Error(`until ${arg}: never happened`);
  }

  /// Plays the deciding seat's Actions, then its Treasures, and stops before it buys.
  async act() {
    return this.turn([], false, (d) => d.decision.phase === 'buy' && !d.decision.options.some((o) => o.action === 'play' && this.is(o.card, 'Treasure')));
  }

  /// Turns of "turn A, B" (or "spree") until `stop` holds before an answer of a turn, at
  /// most `limit` turns.
  async until(stop, buys, { spree = false, limit = 100, any = false } = {}) {
    for (let i = 0; i < limit; i++) if (await this.turn(buys, spree, stop, any)) return;
    throw new Error(`no position met the condition in ${limit} turns`);
  }

  /// One turn of whoever is deciding now. Returns true if `stop` stopped it: at a turn's
  /// moves, or with `any` at any decision.
  async turn(buys, spree = false, stop = null, any = false) {
    const first = await this.deciding();
    if (!first) throw new Error('turn: nobody is deciding');
    const who = first.name;
    const turnNo = first.view.turn?.number;
    for (let guard = 0; guard < 200; guard++) {
      const d = await this.deciding();
      if (!d) return false;
      if (d.name !== who && d.decision.kind === 'turn') return false;
      if (d.name === who && d.decision.kind === 'turn' && d.view.turn?.number !== turnNo) return false;
      if (stop && (any || d.decision.kind === 'turn') && stop(d)) return true;
      if (d.decision.kind !== 'turn') {
        await this.fallback(d);
        continue;
      }
      const opts = d.decision.options;
      const actions = opts.filter((o) => o.action === 'play' && this.is(o.card, 'Action'));
      const action = this.villagesFirst
        ? actions.reduce((best, o) => (best && this.actions.get(best.card) >= this.actions.get(o.card) ? best : o), null)
        : actions[0];
      if (d.decision.phase === 'action' && action) {
        await this.answer(d, [action.index]);
        continue;
      }
      const treasure = opts.find((o) => o.action === 'play' && this.is(o.card, 'Treasure'));
      if (d.decision.phase === 'buy' && treasure) {
        await this.answer(d, [treasure.index]);
        continue;
      }
      // All the Debt the $ covers, in one answer.
      const debt = this.debts && d.decision.phase === 'buy'
        && opts.filter((o) => o.action === 'pay-debt').sort((a, b) => b.value - a.value)[0];
      if (debt) {
        await this.answer(d, [debt.index]);
        continue;
      }
      const night = this.nights && opts.find((o) => o.action === 'play' && this.is(o.card, 'Night'));
      if (d.decision.phase === 'night' && night) {
        await this.answer(d, [night.index]);
        continue;
      }
      const buy = d.decision.phase === 'buy' && buys.map((b) => opts.find((o) => buying(o) && this.isOf(o.card, b))).find(Boolean);
      if (buy) {
        await this.answer(d, [buy.index]);
        if (!spree) buys = [];
        continue;
      }
      await this.fallback(d);
    }
    throw new Error(`turn of ${who} did not end`);
  }
}

function names(o, want) {
  return o.card === want || (o.label ?? '').toLowerCase().includes(want.toLowerCase());
}

function buying(o) {
  return o.action === 'buy' || o.action === 'buy-landscape';
}
