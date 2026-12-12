// Run after building the server and client, in the parity shell.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import path from 'node:path';
import test from 'node:test';
import { Arena } from './arena.mjs';

const { chromium } = createRequire(import.meta.url)('playwright-core');

test('autoplay moves a stack once and cleanup respects reduced motion', async (t) => {
  const arena = await Arena.start({
    binary: path.resolve('target/debug/dominion'),
    webDir: path.resolve(process.env.DOMINION_WEB_DIR ?? 'target/web-client'),
    assetsDir: process.env.DOMINION_ASSETS ?? '/var/cache/dominion/assets',
    catalog: process.env.DOMINION_OFFICIAL_BODY ?? '/var/cache/dominion/online/body-2.3.7.js',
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
  const game = await arena.startGame(host, [guest], {
    kingdom: ['Village', 'Smithy', 'Market', 'Cellar', 'Militia', 'Moat', 'Laboratory', 'Workshop', 'Remodel', 'Chapel'],
    shelters: false,
  });
  const [name, value] = host.split('=');
  await page.context().addCookies([{ name, value, url: arena.url }]);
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
