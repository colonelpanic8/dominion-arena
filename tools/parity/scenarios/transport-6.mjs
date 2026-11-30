import assert from 'node:assert/strict';
import { playAsking } from '../scenarios.mjs';
import { card } from '../windows.mjs';

async function afterAnswer(driver, before) {
  for (let i = 0; i < 100; i++) {
    const next = await driver.deciding();
    if (next?.decision.id !== before.decision.id) return next;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`the original client did not answer: ${before.decision.prompt}`);
}

export const TRANSPORT_6 = [
  {
    name: 'transport-rice-broker',
    about: 'Rice Broker trashes a Treasure and draws two cards',
    spec: {
      kingdom: ['Rice Broker', 'Village', 'Smithy', 'Market', 'Cellar', 'Militia', 'Moat', 'Laboratory', 'Workshop', 'Remodel'],
    },
    steps: [playAsking('Rice Broker', ['Rice Broker', 'Silver'])],
    async answerOnOfficial(page, driver) {
      const before = await driver.deciding();
      assert.ok(before.decision.options.some((o) => o.card === 'Copper'));
      await card(page, 'theirs', 'Copper', 0, 'left', true);
      const next = await afterAnswer(driver, before);
      assert.equal(next.decision.kind, 'turn');
      assert.equal(next.view.you.hand.count, before.view.you.hand.count + 1);
    },
  },
];
