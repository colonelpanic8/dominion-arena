import assert from 'node:assert/strict';

const attack = {
  spec: {
    kingdom: ['Wishing Well', 'Masquerade', 'Courtier', 'Lurker', 'Torturer', 'Secret Passage', 'Masterpiece', 'Doctor', 'Graverobber', 'Amulet'],
  },
  steps: ['until Bob Torturer: Torturer, Silver', 'play Torturer'],
};

function answerTorturer(discard) {
  return async (driver) => {
    const victim = await driver.deciding();
    assert.equal(victim.name, 'Alice');
    assert.equal(victim.decision.source, 'Torturer');
    const hand = victim.view.you.hand;
    const option = victim.decision.options.find((o) => o.action === 'mode' && o.value === (discard ? 0 : 1));
    const answer = { decision: victim.decision.id, indices: [option.index] };
    if (discard) {
      answer.torturerDiscard = Object.entries(hand.known)
        .flatMap(([card, count]) => Array(count).fill(card))
        .slice(0, 2);
    }
    const { view } = await driver.arena.answer(driver.game, victim.cookie, answer);
    assert.equal(view.decision, null);
    assert.equal(view.you.hand.count, hand.count + (discard ? -2 : 1));
    if (!discard) {
      assert.equal(view.you.hand.known.Curse, (hand.known.Curse ?? 0) + 1);
    }
  };
}

export const TABLE_6 = [
  {
    ...attack,
    name: 'torturer-discard-branch',
    about: 'Torturer resolved by discarding two cards in one answer',
    after: [answerTorturer(true)],
  },
  {
    ...attack,
    name: 'torturer-curse-branch',
    about: 'Torturer resolved by gaining a Curse to the hand',
    after: [answerTorturer(false)],
  },
  {
    name: 'oracle-off-turn-reveal',
    about: "Alice's revealed cards while Bob decides whether to discard them",
    spec: {
      kingdom: ['Cartographer', 'Crossroads', 'Oracle', 'Noble Brigand', "Witch's Hut", "Fool's Gold", 'Guard Dog', 'Trail', 'Weaver', 'Inn'],
    },
    steps: [
      'until Bob Oracle: Oracle, Silver',
      'play Oracle',
      'pick Discard',
      async (driver) => {
        const { name, decision } = await driver.deciding();
        assert.equal(name, 'Bob');
        assert.equal(decision.source, 'Oracle');
        const { view } = await driver.arena.view(driver.game, driver.seats.Alice);
        assert.equal(view.decision, null);
        assert.equal(view.you.otherZones.looking?.order.length, 2);
      },
    ],
  },
];
