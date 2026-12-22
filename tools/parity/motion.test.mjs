// Run after building the server and client, in the parity shell.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import path from 'node:path';
import test from 'node:test';
import { Arena } from './arena.mjs';
import { Driver } from './drive.mjs';

const { chromium } = createRequire(import.meta.url)('playwright-core');

async function setup(t, action, { threePlayers = false, extra = 'Remodel', landscapes = [] } = {}) {
  const arena = await Arena.start({
    binary: path.resolve('target/debug/dominion'),
    webDir: path.resolve(process.env.DOMINION_WEB_DIR ?? 'target/web-client'),
    assetsDir: process.env.DOMINION_ASSETS ?? '/var/cache/dominion/assets',
    log: 'target/motion.log',
    webAnimations: true,
    seed: 1,
  });
  t.after(() => arena.stop());
  const browser = await chromium.launch();
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const host = await arena.register('Maple', 'motion-test-1');
  const guest = await arena.register('Rowan', 'motion-test-2');
  const third = threePlayers && await arena.register('Ash', 'motion-test-3');
  const game = await arena.startGame(host, third ? [guest, third] : [guest], {
    kingdom: ['Village', 'Smithy', 'Market', 'Cellar', 'Militia', 'Moat', 'Laboratory', 'Workshop', extra, action],
    landscapes,
    shelters: false,
  });
  const [name, value] = host.split('=');
  await page.context().addCookies([{ name, value, url: arena.url }]);
  return { arena, page, host, guest, third, game };
}

test('autoplay moves a stack once and cleanup respects reduced motion', async (t) => {
  const { arena, page, game } = await setup(t, 'Chapel');
  await page.goto(`${arena.url}/game/${game}`);
  await page.locator('[data-action=start-game]').click();

  // Observe the whole transition, including short-lived duplicate cards between frames.
  await page.evaluate(() => {
    window.peak = 0;
    new MutationObserver(() => {
      window.peak = Math.max(window.peak, document.querySelectorAll('.dt-ghost').length);
    }).observe(document.querySelector('.dt-root'), { childList: true });
  });
  await page.locator('[data-action=play-treasures]').click();
  const stack = page.locator('.dt-play [data-name=Copper]');
  await stack.locator('.dt-count').filter({ hasText: /^5$/ }).waitFor();
  await page.locator('.dt-ghost').waitFor({ state: 'detached' });
  assert.equal(await page.evaluate(() => window.peak), 1);
  assert.equal(await stack.evaluate(el => getComputedStyle(el).opacity), '1');

  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.evaluate(() => { window.peak = 0; });
  await page.locator('.dt-target[data-name=Village]').click();
  await page.locator('.dt-hand [data-name=Estate]').waitFor();
  assert.equal(await page.evaluate(() => window.peak), 0);
});

test('a fast live play waits for its draw and catches up between updates', async (t) => {
  const { arena, page, game, host, guest } = await setup(t, 'Cavalry');
  const driver = new Driver(arena, game, { Maple: host, Rowan: guest });
  await driver.init();
  await driver.run(['until Maple Horse: Cavalry']);
  await page.goto(`${arena.url}/game/${game}`);
  await page.locator('.dt-hand [data-name=Horse]').waitFor();

  // This Horse draws a Copper. Play it while the draw is pending.
  await page.evaluate(() => {
    const a = window.__dtAnim;
    const play = a.play;
    a.play = (...args) => {
      const draw = a.q.find(m => m.to === 'hand:0' && m.target?.dataset.name === 'Copper');
      play(...args);
      if (!draw) return;
      const fly = a.q.find(m => m.to === 'inplay:0' && m.source === draw.target);
      if (fly) window.handoff = {
        startsAfterDraw: fly.start >= draw.end,
        hidden: getComputedStyle(fly.ghost).visibility === 'hidden',
        delay: fly.ghost.getAnimations().at(-1).effect.getTiming().delay,
      };
    };
  });
  await driver.run(['play Horse']);
  await page.waitForFunction(() => window.__dtAnim.q.some(m => m.to === 'hand:0'));
  await driver.run(['end', 'play Copper']);
  await page.waitForFunction(() => window.handoff);
  const handoff = await page.evaluate(() => window.handoff);
  assert.ok(handoff.startsAfterDraw && handoff.hidden);
  assert.ok(handoff.delay <= 501, 'at most one regular move of previous animations');
  await page.evaluate(() => window.__dtAnim.idle());
  assert.equal(await page.locator('.dt-ghost').count(), 0);
});

test('replay shows one Horse through play, draw and return before advancing', async (t) => {
  const { arena, page, game, host, guest } = await setup(t, 'Cavalry');
  const driver = new Driver(arena, game, { Maple: host, Rowan: guest });
  await driver.init();
  await driver.run(['until Maple Horse: Cavalry', 'play Horse', 'default', 'resign Rowan']);
  const { json } = await arena.api('GET', `/games/${game}/watch?step=0`, undefined, host);
  const start = json.replay.steps - 2;
  await page.goto(`${arena.url}/game/${game}/replay`);
  await page.locator('.replay-slider').fill(String(start));
  await page.locator('.dt-hand [data-name=Horse]').waitFor();
  await page.locator('[data-replay=play]').click();
  await page.waitForFunction(() => window.__dtAnim.q.some(m => m.to === 'inplay:0'));
  const result = await page.evaluate(async () => {
    const moves = window.__dtAnim.q;
    const play = moves.find(m => m.to === 'inplay:0').ghost;
    const returning = moves.find(m => m.from === 'inplay:0');
    const back = returning.ghost;
    const slot = document.querySelector('.dt-play-next').getBoundingClientRect();
    const land = new DOMMatrix(play.getAnimations().at(-1).effect.getKeyframes().at(-1).transform);
    const leave = new DOMMatrix(back.getAnimations().at(-1).effect.getKeyframes()[0].transform);
    const joined = Math.abs(land.e + play.offsetWidth / 2 - slot.left - slot.width / 2) < 1
      && Math.abs(land.f + play.offsetHeight / 2 - slot.top - slot.height / 2) < 1
      && land.e === leave.e && land.f === leave.f && land.a === leave.a;
    const pile = returning.target.getBoundingClientRect();
    const end = new DOMMatrix(back.getAnimations().at(-1).effect.getKeyframes().at(-1).transform);
    const atPile = Math.abs(end.e + back.offsetWidth / 2 - pile.left - pile.width / 2) < 1
      && Math.abs(end.f + back.offsetHeight / 2 - pile.top - pile.height / 2) < 1;
    const visible = el => getComputedStyle(el).visibility === 'visible' && Number(getComputedStyle(el).opacity) > 0;
    const flying = [visible(play), visible(back)];
    const returned = Promise.all(back.getAnimations().map(a => a.finished)).then(() => true, () => false);
    await Promise.all(play.getAnimations().map(a => a.finished));
    const holding = visible(back);
    return { flying, holding, joined, atPile, returned: await returned };
  });
  assert.deepEqual(result, { flying: [true, false], holding: true, joined: true, atPile: true, returned: true });
  await page.locator(`[data-replay-step="${start + 2}"]`).waitFor();
});

test('opponent plays match the hand orientation and hidden draws land on separate backs', async (t) => {
  const { arena, page, game, host, guest } = await setup(t, 'Chapel');
  const driver = new Driver(arena, game, { Maple: host, Rowan: guest });
  await driver.init();
  await driver.run(['turns 3 Silver', 'resign Rowan']);
  const { json } = await arena.api('GET', `/games/${game}/watch?step=0`, undefined, host);
  const [, opponent, next] = json.replay.turns;
  await page.goto(`${arena.url}/game/${game}/replay`);
  const slider = page.locator('.replay-slider');
  await slider.fill(String(opponent.step));
  await page.locator('.dt-play[data-player="1"]').waitFor();
  await page.locator('[data-replay=next]').click();
  await page.waitForFunction(() => window.__dtAnim.q.some(m => m.from === 'hand:1'));
  const upright = await page.evaluate(() => {
    const play = window.__dtAnim.q.find(m => m.from === 'hand:1');
    const first = play.ghost.getAnimations()[0].effect.getKeyframes()[0];
    return new DOMMatrix(first.transform).a > 0;
  });
  assert.ok(upright, 'a face-up Copper should start upright');

  await slider.fill(String(next.step - 1));
  await page.locator('[data-watch-as] button').nth(1).click();
  await page.locator('.dt-opp-hand .dt-turned').first().waitFor();
  await page.locator('[data-replay=next]').click();
  await page.waitForFunction(() => window.__dtAnim.q.some(m => m.to === 'hand:1'));
  const draws = await page.evaluate(() => {
    const moves = window.__dtAnim.q.filter(m => m.to === 'hand:1');
    const cleanup = window.__dtAnim.q.filter(m => m.key === 'inplay:1>discard:1');
    const clears = Math.max(...cleanup.map(m => m.ghost.getAnimations().at(-1).effect.getComputedTiming().endTime));
    const slide = document.querySelector('.dt-kpile').getAnimations().find(a =>
      a.effect.getKeyframes().some(k => k.transform));
    const layers = [document.querySelector('.dt-opp-hand'), ...moves.map(m => m.ghost)]
      .map(el => Number(getComputedStyle(el).zIndex));
    return {
      fanned: layers.slice(1).every((z, i) => z < layers[i]),
      waitsForCleanup: clears > 0 && slide?.effect.getTiming().delay >= clears - 1,
      slots: new Set(moves.map(m => m.target)).size,
      hidden: moves.every(m => m.target?.classList.contains('dt-turned') && getComputedStyle(m.target).opacity === '0'),
      faces: moves.some(m => m.ghost.textContent.trim()),
    };
  });
  assert.deepEqual(draws, { fanned: true, waitsForCleanup: true, slots: 5, hidden: true, faces: false });
});

test('cleanup sends a draw to its owner when the next opponent takes the hand area', async (t) => {
  const { arena, page, game, host, guest, third } = await setup(t, 'Chapel', { threePlayers: true });
  const driver = new Driver(arena, game, { Maple: host, Rowan: guest, Ash: third });
  await driver.init();
  await driver.run(['turns 3 Silver', 'resign Ash']);
  const { json } = await arena.api('GET', `/games/${game}/watch?step=0`, undefined, host);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`${arena.url}/game/${game}/replay`);
  await page.locator('.replay-slider').fill(String(json.replay.turns[2].step - 1));
  await page.locator('.dt-play[data-player="1"] .dt-slot').first().waitFor();
  await page.locator('[data-replay=next]').click();
  await page.waitForFunction(() => window.__dtAnim.q.some(m => m.to === 'hand:1'));
  const result = await page.evaluate(() => {
    const moves = window.__dtAnim.q;
    const draws = moves.filter(m => m.to === 'hand:1');
    const hand = document.querySelector('.dt-opp-hand');
    const bar = document.querySelector('[data-anchor="player:1"]').getBoundingClientRect();
    const ghost = draws[0].ghost;
    const last = ghost.getAnimations().at(-1).effect.getKeyframes().at(-1);
    const end = new DOMMatrix(last.transform);
    return {
      hand: hand.dataset.anchor,
      waiting: getComputedStyle(hand).opacity === '0',
      count: draws.map(m => m.count),
      atBar: Math.abs(end.e + ghost.offsetWidth / 2 - bar.left - bar.width / 2) < 1
        && Math.abs(end.f + ghost.offsetHeight / 2 - bar.top - bar.height / 2) < 1,
    };
  });
  assert.deepEqual(result, { hand: 'hand:2', waiting: true, count: [5], atBar: true });
  await page.evaluate(() => window.__dtAnim.idle());
  assert.equal(await page.locator('.dt-opp-hand').evaluate(el => getComputedStyle(el).opacity), '1');
});

test('Cavalry gains two Horses together after it lands, and a resize clears the flight', async (t) => {
  const { arena, page, game, host, guest } = await setup(t, 'Cavalry');
  const driver = new Driver(arena, game, { Maple: host, Rowan: guest });
  await driver.init();
  await driver.run(['until Maple Cavalry: Cavalry', 'play Cavalry', 'default', 'resign Rowan']);
  const { json } = await arena.api('GET', `/games/${game}/watch?step=0`, undefined, host);
  await page.goto(`${arena.url}/game/${game}/replay`);
  await page.locator('.replay-slider').fill(String(json.replay.steps - 2));
  await page.locator('.dt-hand [data-name=Cavalry]').waitFor();
  await page.locator('[data-replay=next]').click();
  await page.waitForFunction(() => window.__dtAnim.q.some(m => m.to === 'discard:0'));
  const gains = await page.evaluate(() => {
    const moves = window.__dtAnim.q.filter(m => m.to === 'discard:0');
    return moves.map(m => ({
      badge: m.ghost.querySelector('.dt-ghost-n')?.textContent,
      visibility: getComputedStyle(m.ghost).visibility,
    }));
  });
  assert.deepEqual(gains, [{ badge: '×2', visibility: 'hidden' }]);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForFunction(() => document.querySelector('.dt-play').getBoundingClientRect().right <= innerWidth);
  assert.equal(await page.locator('.dt-ghost').count(), 0);
  assert.equal(await page.locator('.dt-play [data-name=Cavalry]').evaluate(el => getComputedStyle(el).opacity), '1');
});

test('a Guardian put on the deck by Progress leaves the slot where it arrived', async (t) => {
  const { arena, page, game, host, guest } = await setup(t, 'Guardian', {
    extra: 'Mountain Shrine', landscapes: ['Progress'],
  });
  const driver = new Driver(arena, game, { Maple: host, Rowan: guest });
  await driver.init();
  await driver.run(['debts']);
  await driver.until(d => d.name === 'Maple' && d.view.landscapes.some(l => l.card === 'Progress' && l.active)
    && d.decision.options.some(o => o.action === 'buy' && o.card === 'Guardian'), ['Mountain Shrine']);
  await driver.run(['buy Guardian', 'default', 'resign Rowan']);
  const { json } = await arena.api('GET', `/games/${game}/watch?step=0`, undefined, host);
  const start = json.replay.steps - 2;
  await page.goto(`${arena.url}/game/${game}/replay`);
  await page.locator('.replay-slider').fill(String(start));
  await page.locator(`[data-replay-step="${start}"]`).waitFor();
  await page.locator('[data-replay=next]').click();
  await page.waitForFunction(() => window.__dtAnim.q.some(m => m.key === 'hand:0>deck:0'));
  const result = await page.evaluate(() => {
    const moves = window.__dtAnim.q;
    const gain = moves.find(m => m.from.startsWith('pile:') && m.target?.dataset.name === 'Guardian');
    const topdeck = moves.find(m => m.key === 'hand:0>deck:0');
    const redraw = moves.find(m => m.key === 'deck:0>hand:0' && m.target === gain.target);
    const transform = (m, i) => m.ghost.getAnimations().at(-1).effect.getKeyframes().at(i).transform;
    return {
      joined: transform(gain, -1) === transform(topdeck, 0),
      hidden: getComputedStyle(topdeck.ghost).visibility === 'hidden',
      ordered: gain.end <= topdeck.start && topdeck.end <= redraw.start,
    };
  });
  assert.deepEqual(result, { joined: true, hidden: true, ordered: true });
});

test('a replay can move cards after the log was updated, even after a seek to an identical board', async (t) => {
  const { arena, page, game, host, guest } = await setup(t, 'Chapel');
  const driver = new Driver(arena, game, { Maple: host, Rowan: guest });
  await driver.init();
  await driver.run(['play Copper', 'play Copper', 'play Copper', 'resign Rowan']);

  // Official replays deliver log messages and zone changes in separate frames.
  // Steps 0 and 2 still show the opening hand. The next two change only the board.
  await page.route('**/api/online/replays/**', async route => {
    const step = Number(new URL(route.request().url()).searchParams.get('step'));
    const { json } = await arena.api('GET', `/games/${game}/watch?step=${Math.max(0, step - 2)}&as=0`, undefined, host);
    json.version = step;
    json.replay = { ...json.replay, step, steps: 4, seat: 0 };
    json.view.sinceLastDecision = step ? [{ seq: 0, type: 'official-play-treasures-for', player: 0, text: 'Maple plays 2 Copper.' }] : [];
    await route.fulfill({ json });
  });
  await page.goto(`${arena.url}/game/dominion.games-motion/replay`);
  await page.locator('.replay-slider').fill('2');
  await page.locator('.dt-log-line').filter({ hasText: /plays 2/ }).first().waitFor();
  for (const n of [1, 2]) {
    await page.locator('[data-replay=next]').click();
    await page.waitForFunction(count => window.__dtAnim.q.some(m =>
      m.key === 'hand:0>inplay:0' && m.target?.dataset.name === 'Copper'
      && Number(m.target.dataset.stackSize || 1) === count), n);
  }
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.locator('.dt-ghost').waitFor({ state: 'detached' });
  assert.equal(await page.locator('.dt-play [data-name=Copper]').evaluate(el => getComputedStyle(el).opacity), '1');
});

test('a batch of plays keeps the two Copper stacks on opposite sides of Silver', async (t) => {
  const { arena, page, game, host, guest } = await setup(t, 'Chapel');
  const driver = new Driver(arena, game, { Maple: host, Rowan: guest });
  await driver.init();
  await driver.run(['until Maple Silver+Copper+Copper+Copper: Silver', 'play Copper', 'play Copper', 'play Silver', 'play Copper', 'default', 'resign Rowan']);
  const { json } = await arena.api('GET', `/games/${game}/watch?step=0`, undefined, host);
  const start = json.replay.steps - 5;
  // Deliver four plays at once, as a live update can.
  await page.route('**/api/games/*/watch?**', route => {
    const url = new URL(route.request().url());
    if (Number(url.searchParams.get('step')) === start + 1) url.searchParams.set('step', start + 4);
    return route.continue({ url: url.toString() });
  });
  await page.goto(`${arena.url}/game/${game}/replay`);
  await page.locator('.replay-slider').fill(String(start));
  await page.locator('.dt-hand [data-name=Silver]').waitFor();
  await page.locator('[data-replay=next]').click();
  await page.waitForFunction(() => window.__dtAnim.q.some(m => m.to === 'inplay:0'));
  const stacks = await page.evaluate(() => {
    const cards = [...document.querySelectorAll('.dt-play .dt-slot')];
    return window.__dtAnim.q.map(m => [m.target.dataset.name, cards.indexOf(m.target), m.count]);
  });
  assert.deepEqual(stacks, [['Copper', 0, 2], ['Silver', 1, 1], ['Copper', 2, 1]]);
});
