import assert from 'node:assert/strict';

const kingdom = ['Cellar', 'Chapel', 'Workshop', 'Tunnel', 'Trader', 'Market Square', 'Village', 'Smithy', 'Market', 'Laboratory'];

function reacting(card) {
  return async (driver) => {
    const { name, decision } = await driver.deciding();
    assert.equal(name, 'Alice');
    assert.ok(decision.options.some((o) => o.action === 'trigger' && o.card === card));
  };
}

export const REACTION_PREVIEWS = [
  {
    name: 'trader-reaction',
    about: 'Trader reacts to an Estate gained with Workshop',
    spec: { kingdom },
    steps: ['until Alice Workshop+Trader: Workshop, Trader, Silver', 'play Workshop', 'pick Estate', reacting('Trader')],
  },
  {
    name: 'market-square-reaction',
    about: 'Market Square reacts to a Copper trashed with Chapel',
    spec: { kingdom },
    steps: ['until Alice Chapel+Market Square+Copper: Chapel, Market Square, Silver', 'play Chapel', 'pick Copper', reacting('Market Square')],
  },
  {
    name: 'tunnel-reaction',
    about: 'Tunnel reacts to being discarded with a Copper by Cellar',
    spec: { kingdom },
    steps: ['until Alice Cellar+Tunnel+Copper: Cellar, Tunnel, Silver', 'play Cellar', 'pick Tunnel, Copper', reacting('Tunnel')],
  },
];
