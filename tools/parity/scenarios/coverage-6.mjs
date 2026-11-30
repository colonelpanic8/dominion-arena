import assert from 'node:assert/strict';

const BASE = ['Village', 'Smithy', 'Market', 'Moat', 'Militia', 'Cellar', 'Chapel', 'Festival', 'Workshop', 'Laboratory'];

function scenario(name, landscapes, steps, adds = []) {
  const kingdom = [...new Set([...adds, ...BASE])].slice(0, 10);
  return { name: `coverage-6-${name}`, spec: { kingdom, landscapes }, steps };
}

async function alice(d) {
  return d.arena.view(d.game, d.seats.Alice);
}

async function log(d) {
  const { json } = await d.arena.api('GET', `/games/${encodeURIComponent(d.game)}/view?logFrom=0`, undefined, d.seats.Alice);
  return json.view.sinceLastDecision;
}

function landscape(view, card) {
  const entry = view.landscapes.find((l) => l.card === card);
  assert.ok(entry, `${card} is on the table`);
  return entry;
}

function pile(view, card) {
  const entry = view.supply.find((p) => p.card === card);
  assert.ok(entry, `${card} is in the Supply`);
  return entry;
}

function slug(card) {
  return card.toLowerCase().replaceAll("'", '').replaceAll(' ', '-');
}

const PROPHECIES = [
  'Approaching Army', 'Biding Time', 'Bureaucracy', 'Divine Wind', 'Flourishing Trade',
  'Growth', 'Harsh Winter', 'Kind Emperor', 'Progress', 'Rapid Expansion', 'Sickness',
];

function prophecy(card) {
  return scenario(`prophecy-${slug(card)}`, [card], [
    async (d) => {
      const opening = (await alice(d)).view;
      const before = landscape(opening, card);
      assert.ok(before.suns > 0);
      assert.equal(before.active, false);
      await d.until((x) => x.name === 'Alice' && landscape(x.view, card).active, ['Poet', 'Rustic Village', 'Silver'], { limit: 36 });
      const { view } = await alice(d);
      assert.equal(landscape(view, card).suns, 0);
      if (card === 'Divine Wind') assert.notDeepEqual(view.game.kingdom, opening.game.kingdom);
      if (card === 'Flourishing Trade') assert.equal(pile(view, 'Province').cost.coins, 7);
    },
  ], ['Poet', 'Rustic Village']);
}

const ALLIES = [
  "Architects' Guild", 'Circle of Witches', 'City-state', 'Coastal Haven', "Crafters' Guild",
  'Island Folk', 'League of Bankers', 'League of Shopkeepers', 'Market Towns',
  'Mountain Folk', 'Peaceful Cult', 'Plateau Shepherds',
];

const TRAITS = ['Cheap', 'Fated', 'Fawning', 'Friendly', 'Inherited', 'Patient', 'Pious', 'Tireless'];

function trait(card) {
  return scenario(`trait-${slug(card)}`, [card], [
    async (d) => {
      const opening = (await alice(d)).view;
      const attached = opening.supply.find((p) => p.traits?.includes(card));
      assert.ok(attached, `${card} is attached to a Supply pile`);
      const name = attached.card;

      if (card === 'Cheap') {
        const { json } = await d.arena.api('GET', '/cards');
        assert.equal(attached.cost.coins, json.find((c) => c.name === name).cost.coins - 1);
        return;
      }
      if (card === 'Inherited') {
        while ((await d.deciding())?.decision.source === card) await d.step('pick Estate');
        const { view } = await alice(d);
        assert.equal(view.you.owned.known[name], 1);
        assert.equal(view.you.owned.known.Estate, 2);
        return;
      }
      if (card === 'Fawning') {
        await d.until((x) => x.name === 'Alice' && x.decision.options.some((o) => o.action === 'buy' && o.card === 'Province'), ['Gold', 'Silver']);
        await d.step('buy Province');
        const entries = await log(d);
        const province = entries.findIndex((e) => e.card === 'Province' && e.type === 'gained');
        assert.ok(province >= 0 && entries.slice(province + 1).some((e) => e.type === 'gained' && e.card === name), `${card} gains ${name}`);
        return;
      }
      if (card === 'Tireless') {
        await d.run([`until Alice ${name}: ${name}, Silver`, `play ${name}`, 'turn']);
        const moves = (await log(d)).filter((e) => e.player === opening.seat && e.card === name);
        assert.deepEqual(moves.slice(-2).map((e) => e.type), ['set-aside', 'top-decked']);
        return;
      }

      const fallback = d.fallback.bind(d);
      d.prefer = [card];
      d.fallback = async (x) => {
        const option = x.decision.options.find((o) => o.action === 'select' && (o.card === name || card === 'Pious' && o.card === 'Estate'));
        if (x.decision.source === card && option) return d.answer(x, [option.index]);
        return fallback(x);
      };
      try {
        if (card === 'Friendly' || card === 'Patient') {
          await d.step(`until Alice ${name}: ${name}, Silver`);
          while ((await d.deciding())?.decision.phase === 'action') await d.step('end');
          await d.turn([]);
        } else {
          await d.run([`turns 8 ${name}, Silver`]);
        }
      } finally {
        d.fallback = fallback;
      }
      const entries = await log(d);
      const effect = { Fated: 'revealed', Friendly: 'discarded', Patient: 'set-aside', Pious: 'trashed' }[card];
      const affected = card === 'Pious' ? 'Estate' : name;
      assert.ok(entries.some((e) => e.type === 'resolved' && e.card === card), `${card} resolved`);
      assert.ok(entries.some((e) => e.type === effect && e.card === affected), `${affected} was ${effect} by ${card}`);
    },
  ]);
}

function ally(card) {
  if (card === 'Plateau Shepherds') {
    return {
      ...scenario(`ally-${slug(card)}`, [card], ['turn Moat'], ['Underling', 'Importer']),
      after: ['resign Bob', (d) => scoreParts(d, [card])],
      show: [{ button: 'Ok' }],
    };
  }
  return scenario(`ally-${slug(card)}`, [card], [
    async (d) => {
      const start = (await alice(d)).view;
      assert.equal(landscape(start, card).kind, 'ally');
      assert.equal(start.you.tokens.favors, 5);

      // Prefer this Ally's trigger and select an eligible card when the ability follows
      // up with a choice. Leave other optional decisions to the usual responder.
      const fallback = d.fallback.bind(d);
      d.prefer = [card];
      d.fallback = async (x) => {
        const option = x.decision.options.find((o) => o.card && o.card !== card && o.action === 'select');
        if (x.decision.source === card && option && x.decision.min === 0) return d.answer(x, [option.index]);
        return fallback(x);
      };
      try {
        if (card === 'Market Towns') {
          await d.step('until Alice Underling: Underling, Silver');
          await d.step('end');
          await d.fallback(await d.deciding());
          await d.fallback(await d.deciding());
        } else if (card === 'Circle of Witches' || card === 'League of Shopkeepers') {
          await d.run(['until Alice Underling: Underling, Silver', 'play Underling']);
          const next = await d.deciding();
          if (next.decision.kind !== 'turn') await d.fallback(next);
        } else {
          await d.run(['turns 6 Underling, Village, Silver']);
        }
      } finally {
        d.fallback = fallback;
      }

      const entries = await log(d);
      assert.ok(entries.some((e) => e.card === card && e.type === 'resolved'), `${card} resolved`);
      if (!card.startsWith('League of')) {
        assert.ok(entries.some((e) => e.player === start.seat && /spends .*Favor/.test(e.text)), `${card} spent Favors`);
      }
    },
  ], ['Underling', 'Importer']);
}

const SCORE_LANDMARKS = ['Bandit Fort', 'Fountain', 'Keep', 'Museum', 'Obelisk', 'Orchard', 'Palace', 'Tower', 'Triumphal Arch', 'Wall', 'Wolf Den'];

async function scoreParts(d, expected) {
  const { view, table } = await alice(d);
  assert.equal(view.game.running, false);
  const parts = table.players.find((p) => p.seat === view.seat).score;
  for (const card of expected) assert.ok(parts.find((p) => p.card === card)?.vp, `${card} has a nonzero score line`);
}

// Arena can play Inheritance, but the official snapshot rejects its Estate token.
export const INHERITANCE_COVERAGE = scenario('inheritance', ['Inheritance'], [
  async (d) => {
    await d.until((x) => x.name === 'Alice' && x.decision.options.some((o) => o.action === 'buy-landscape' && o.card === 'Inheritance'), ['Gold', 'Silver']);
  },
  'buy Inheritance', 'pick Village',
  async (d) => {
    const { view } = await alice(d);
    assert.ok(view.notes?.some((n) => n.source === 'Inheritance' && n.card === 'Village' && n.player === view.seat));
    assert.equal(view.you.otherZones.setAside.known.Village, 1);
  },
]);

export const COVERAGE_6 = [
  scenario('landmark-tokens', ['Aqueduct', 'Arena', 'Basilica', 'Colonnade', 'Tomb'], [
    async (d) => {
      const { view } = await alice(d);
      assert.equal(pile(view, 'Silver').tokens.vp, 8);
      assert.equal(landscape(view, 'Aqueduct').vp, 0);
    },
    'turn Silver', 'turn',
    async (d) => {
      const { view } = await alice(d);
      assert.equal(pile(view, 'Silver').tokens.vp, 7);
      assert.equal(landscape(view, 'Aqueduct').vp, 1);
    },
    'turn Estate',
    async (d) => {
      const { view } = await alice(d);
      assert.equal(landscape(view, 'Aqueduct').vp, 0);
      assert.ok(view.you.tokens?.vpTokens >= 1);
    },
    'prefer Arena, Estate', 'turns 4 Chapel, Village', 'turns 14 Village, Silver',
    async (d) => {
      const { view } = await alice(d);
      assert.ok(landscape(view, 'Arena').vp < 12, 'an Action was discarded to Arena');
      assert.ok(view.trash.known.Estate > 0, 'trashing an Estate scores with Tomb');
      assert.ok(landscape(view, 'Colonnade').vp < 12, 'a matching Action in play claims Colonnade VP');
      assert.ok(landscape(view, 'Basilica').vp < 12, 'a gain with money remaining claims Basilica VP');
      assert.ok((await log(d)).some((e) => e.card === 'Tomb' && e.type === 'resolved'));
    },
  ]),
  {
    ...scenario('landmark-scores', SCORE_LANDMARKS, [
      'villages',
      async (d) => {
        const opening = (await alice(d)).view;
        const obelisk = opening.notes.find((n) => n.source === 'Obelisk').pile;
        await d.until((x) => x.name === 'Alice' && x.decision.options.some((o) => o.action === 'buy' && o.card === 'Gold'), ['Silver']);
        await d.step('buy Gold');
        await d.until((x) => x.name === 'Alice' && x.decision.options.some((o) => o.action === 'buy' && o.card === obelisk), ['Silver']);
        await d.step(`buy ${obelisk}`);
      },
      'turns 22 Village, Moat, Copper', 'turns 6 Copper',
    ]),
    after: ['resign Bob', (d) => scoreParts(d, SCORE_LANDMARKS)],
    show: [{ button: 'Ok' }],
  },
  scenario('mountain-pass', ['Mountain Pass'], [
    async (d) => {
      await d.until((x) => x.name === 'Alice' && x.decision.options.some((o) => o.action === 'buy' && o.card === 'Province'), ['Gold', 'Silver']);
    },
    'buy Province', 'pick 1', 'pick 2',
    async (d) => {
      const { view } = await alice(d);
      assert.equal(view.you.tokens?.debt, 2);
      assert.equal(view.you.tokens?.vpTokens, 8);
    },
  ]),
  {
    ...scenario('event-only-buy', ['Mission', 'Borrow'], [
      async (d) => {
        await d.until((x) => x.name === 'Alice' && x.decision.options.some((o) => o.action === 'buy-landscape' && o.card === 'Mission'), ['Silver']);
      },
      'buy Mission',
      async (d) => {
        await d.until((x) => x.name === 'Alice' && x.view.turn.extra === 'Mission' && x.decision.phase === 'buy', [], { limit: 3 });
      },
      async (d) => {
        const { view } = await alice(d);
        assert.equal(view.turn.extra, 'Mission');
        assert.equal(view.decision.phase, 'buy');
        assert.ok(view.decision.options.some((o) => o.action === 'buy-landscape' && o.card === 'Borrow'));
        assert.ok(view.decision.options.every((o) => o.action !== 'buy'));
      },
    ]),
    verify: [
      'buy Borrow',
      async (d) => assert.ok((await log(d)).some((e) => e.type === 'bought-landscape' && e.card === 'Borrow')),
    ],
  },
  scenario('way-of-the-mouse', ['Way of the Mouse'], [
    'until Alice Village: Village, Silver', 'play Village', 'pick Way of the Mouse',
    async (d) => {
      const { view } = await alice(d);
      assert.ok(view.notes?.some((n) => n.source === 'Way of the Mouse' && n.setup === 'set-aside' && n.card));
      assert.ok((await log(d)).some((e) => e.type === 'used-way' && e.card === 'Way of the Mouse'));
    },
  ]),
  ...PROPHECIES.map(prophecy),
  ...ALLIES.map(ally),
  ...TRAITS.map(trait),
];
