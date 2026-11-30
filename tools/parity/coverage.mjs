#!/usr/bin/env node
// What each scenario's steps actually do with its cards: plays `steps`, `after`, and any
// Arena-only `verify` steps, then tallies the game's whole log by entry type and card.
//
//   node tools/parity/coverage.mjs --only base-play,intrigue-play [--json out.json]
//
// Prints, per scenario, the cards played and bought, the landscapes used and every other
// entry type naming a card, then the kingdom and landscape cards it never played or bought.
import fs from 'node:fs';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { Arena } from './arena.mjs';
import { Driver } from './drive.mjs';
import { SCENARIOS } from './scenarios.mjs';
import { COVERAGE_6, INHERITANCE_COVERAGE } from './scenarios/coverage-6.mjs';

const root = path.resolve(path.dirname(new URL(import.meta.url).pathname), '../..');
const cacheHome = process.env.XDG_CACHE_HOME ?? path.join(process.env.HOME, '.cache');
const { values: opts } = parseArgs({
  options: {
    only: { type: 'string' },
    json: { type: 'string' },
    seed: { type: 'string', default: '1' },
    jobs: { type: 'string', default: '4' },
    catalog: { type: 'string', default: process.env.DOMINION_OFFICIAL_BODY ?? path.join(cacheHome, 'dominion/online/body-2.3.7.js') },
    assets: { type: 'string', default: process.env.DOMINION_ASSETS ?? path.join(cacheHome, 'dominion/assets') },
    binary: { type: 'string', default: path.join(root, 'target/debug/dominion') },
  },
});

const all = [...SCENARIOS, INHERITANCE_COVERAGE];
const asserted = new Set([...COVERAGE_6, INHERITANCE_COVERAGE].map((s) => s.name));
const scenarios = opts.only ? all.filter((s) => opts.only.split(',').includes(s.name)) : all;
// Entry types that count as a card being used.
const USED = ['played', 'bought', 'bought-landscape', 'used-way'];
const PLAYERS = ['Alice', 'Bob', 'Carol', 'Dave', 'Erin', 'Frank'];

async function cover(scenario) {
  const log = path.join(fs.mkdtempSync(path.join(process.env.TMPDIR ?? '/tmp', 'coverage-')), 'server.log');
  const arena = await Arena.start({
    binary: opts.binary,
    webDir: root,
    assetsDir: opts.assets,
    catalog: opts.catalog,
    seed: Number(opts.seed),
    log,
  });
  try {
    const players = (scenario.names ?? PLAYERS).slice(0, scenario.players ?? 2);
    const seats = {};
    for (const name of players) seats[name] = await arena.register(name, 'coverage-password');
    const [alice, ...guests] = Object.values(seats);
    const game = await arena.startGame(alice, guests, scenario.spec);
    const driver = new Driver(arena, game, seats);
    await driver.init();
    let error;
    try {
      await driver.run([...scenario.steps, ...(scenario.after ?? []), ...(scenario.verify ?? [])]);
    } catch (e) {
      error = String(e.message ?? e);
    }
    const { json } = await arena.api('GET', `/games/${encodeURIComponent(game)}/view?logFrom=0`, undefined, alice);
    const entries = json.view.sinceLastDecision ?? [];
    const byType = {};
    for (const e of entries) {
      if (!e.card) continue;
      ((byType[e.type] ??= {})[e.card] ??= 0);
      byType[e.type][e.card]++;
    }
    const { json: cards } = await arena.api('GET', '/cards');
    const kind = new Map(cards.map((c) => [c.name, c.kind]));
    const pileOf = new Map(cards.filter((c) => c.pile).map((c) => [c.name, c.pile]));
    const used = new Set();
    for (const t of USED) for (const c of Object.keys(byType[t] ?? {})) used.add(pileOf.get(c) ?? c).add(c);
    // An Ally used is its ability resolved.
    for (const c of Object.keys(byType.resolved ?? {})) if (kind.get(c) === 'ally') used.add(c);
    const listed = [...(scenario.spec.kingdom ?? []), ...(scenario.spec.landscapes ?? [])];
    const unused = listed.filter((c) => !used.has(c));
    return { name: scenario.name, error, turn: json.view.turn?.number, entries: entries.length, byType, unused, kinds: Object.fromEntries(listed.map((c) => [c, kind.get(c)])) };
  } finally {
    await arena.stop();
  }
}

const results = [];
const queue = [...scenarios];
await Promise.all(
  Array.from({ length: Number(opts.jobs) }, async () => {
    for (let s; (s = queue.shift()); ) {
      const r = await cover(s).catch((e) => ({ name: s.name, error: String(e.stack ?? e) }));
      results.push(r);
      const fmt = (t) => Object.entries(r.byType?.[t] ?? {}).map(([c, n]) => (n > 1 ? `${c}×${n}` : c)).join(', ');
      const lines = [`== ${r.name} (turn ${r.turn}, ${r.entries} entries)${r.error ? `  ERROR ${r.error.split('\n')[0]}` : ''}`];
      if (r.byType) {
        for (const t of USED) lines.push(`  ${t}: ${fmt(t)}`);
        for (const t of Object.keys(r.byType).filter((t) => !USED.includes(t)).sort()) lines.push(`  ${t}: ${fmt(t)}`);
        lines.push(`  NOT played or bought: ${r.unused.map((c) => `${c} (${r.kinds[c]})`).join(', ')}`);
      }
      console.log(lines.join('\n'));
    }
  }),
);
if (opts.json) fs.writeFileSync(opts.json, JSON.stringify(results, null, 1));
if (results.some((r) => r.error && asserted.has(r.name))) process.exitCode = 1;
