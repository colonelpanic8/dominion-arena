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

async function originalAnswer(page, { story, type, target }) {
  const question = await page.waitForFunction(({ story, type }) => {
    const game = angular.element(document.body).injector().get('game');
    const leaves = (question) => question.subquestions?.flatMap(leaves) ?? [question];
    return game.questionModel.openQuestions.flatMap(leaves).find((q) =>
      (!story || q.story.questionId === QuestionIds[story]) && q.type === QuestionTypes[type]
    );
  }, { story, type });
  await question.evaluate((q, target) => {
    if (target === undefined) {
      q.answerDone();
      return;
    }
    const index = q.content.elements.findIndex((element) => {
      if (q.content instanceof QuestionCardModeElements) return element === CardModes[target];
      if (q.content instanceof QuestionAbilityElements) return element.name === AbilityNames[target];
      return q.game.state.cards[element.id ?? element].cardName.name === target;
    });
    if (index < 0 || !q.canAccept(index)) throw new Error(`original question rejects ${target}`);
    q.answer(index);
    if (q.game.questionModel.openQuestions.length) q.answerDone();
  }, target);
  await question.dispose();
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
  {
    name: 'transport-tax',
    about: 'Tax selects a Supply zone and adds two Debt to it',
    spec: {
      kingdom: ['Village', 'Smithy', 'Market', 'Cellar', 'Militia', 'Moat', 'Laboratory', 'Workshop', 'Remodel', 'Chapel'],
      landscapes: ['Tax'],
    },
    steps: ['treasures', 'buy Tax'],
    async answerOnOfficial(page, driver) {
      const before = await driver.deciding();
      await card(page, 'theirs', 'Village', 0, 'left');
      const next = await afterAnswer(driver, before);
      assert.equal(next.view.supply.find((p) => p.card === 'Village').tokens.debt, 3);
    },
  },
  {
    name: 'transport-quest',
    about: 'Quest chooses the Attack branch and discards an Attack for Gold',
    spec: {
      kingdom: ['Militia', 'Moat', 'Village', 'Smithy', 'Market', 'Cellar', 'Bureaucrat', 'Laboratory', 'Workshop', 'Remodel'],
      landscapes: ['Quest'],
    },
    steps: ['until Alice Militia+Bureaucrat: Militia, Bureaucrat, Silver', 'end', 'buy Quest'],
    async answerOnOfficial(page, driver) {
      const before = await driver.deciding();
      await originalAnswer(page, { story: 'QUEST_MODE', type: 'CHOOSE_MODE', target: 'QUEST_ATTACK' });
      const discard = await afterAnswer(driver, before);
      assert.equal(discard.decision.purpose, 'discard');
      await originalAnswer(page, { story: 'QUEST_ATTACK', type: 'DISCARD', target: 'Militia' });
      const next = await afterAnswer(driver, discard);
      const { view } = await driver.arena.view(driver.game, driver.seats.Alice);
      assert.equal(view.you.owned.known.Gold, 1);
      assert.equal(view.you.hand.known.Militia ?? 0, (before.view.you.hand.known.Militia ?? 0) - 1);
      assert.equal(next.decision.kind, 'turn');
    },
  },
  {
    name: 'transport-rated',
    about: 'a rated table accepts original-client moves and records a rated result',
    spec: {
      kingdom: ['Village', 'Smithy', 'Market', 'Cellar', 'Militia', 'Moat', 'Laboratory', 'Workshop', 'Remodel', 'Chapel'],
      rated: true,
    },
    steps: [],
    async answerOnOfficial(page, driver) {
      const before = await driver.deciding();
      await originalAnswer(page, { story: 'GAME_MAY_PLAY_TREASURES', type: 'PLAY', target: 'Copper' });
      await afterAnswer(driver, before);
      await driver.step('resign Bob');
      await page.waitForFunction(() => {
        const game = angular.element(document.body).injector().get('game');
        return game.metaGameModel?.gameResult?.playerResults.length === 2;
      });
      const { json } = await driver.arena.api('GET', '/history');
      assert.equal(json.games.find((g) => g.id === driver.game)?.rated, true);
    },
  },
  {
    name: 'transport-farmhands',
    about: 'gaining Farmhands sets a Treasure aside and plays it at the next turn’s start',
    spec: {
      kingdom: ['Farmhands', 'Workshop', 'Village', 'Smithy', 'Market', 'Cellar', 'Militia', 'Moat', 'Laboratory', 'Remodel'],
    },
    steps: ['until Alice Workshop+Copper+Silver: Workshop, Silver', 'play Workshop', 'pick Farmhands'],
    async answerOnOfficial(page, driver) {
      const before = await driver.deciding();
      await originalAnswer(page, { type: 'RESOLVE_ABILITY', target: 'FARMHANDS_SET_ASIDE' });
      const setAside = await afterAnswer(driver, before);
      await originalAnswer(page, { story: 'FARMHANDS', type: 'SET_ASIDE', target: 'Silver' });
      const next = await afterAnswer(driver, setAside);
      assert.equal(next.view.you.hand.known.Silver ?? 0, (setAside.view.you.hand.known.Silver ?? 0) - 1);
      await driver.run(['turn', 'turn']);
      const { view } = await driver.arena.view(driver.game, driver.seats.Alice);
      assert.equal(view.you.inPlay.known.Silver, 1);
    },
  },
  {
    name: 'transport-faithful-hound',
    about: 'Faithful Hound reacts from a multi-card discard and returns to hand',
    spec: {
      kingdom: ['Faithful Hound', 'Cellar', 'Village', 'Smithy', 'Market', 'Militia', 'Moat', 'Laboratory', 'Workshop', 'Remodel'],
    },
    steps: ['until Alice Cellar+Faithful Hound+Copper: Cellar, Faithful Hound, Silver', 'play Cellar', 'pick Faithful Hound, Copper'],
    async answerOnOfficial(page, driver) {
      const before = await driver.deciding();
      await originalAnswer(page, { type: 'RESOLVE_ABILITY', target: 'FAITHFUL_HOUND' });
      await afterAnswer(driver, before);
      const { view } = await driver.arena.view(driver.game, driver.seats.Alice);
      assert.equal(view.you.otherZones.setAside.known['Faithful Hound'], 1);
      await driver.step('turn');
      const { view: later } = await driver.arena.view(driver.game, driver.seats.Alice);
      assert.ok(later.you.hand.known['Faithful Hound'] > 0);
    },
  },
  {
    name: 'transport-riverboat',
    about: 'Riverboat names and plays its setup card in a start-of-turn ability choice',
    spec: {
      kingdom: ['Riverboat', 'Caravan', 'Village', 'Smithy', 'Market', 'Cellar', 'Militia', 'Moat', 'Laboratory', 'Remodel'],
    },
    steps: ['until Alice Riverboat+Caravan: Riverboat, Caravan, Silver', 'play Riverboat', 'play Caravan', 'turn', 'act', 'end'],
    async answerOnOfficial(page, driver) {
      const before = await driver.deciding();
      assert.equal(before.name, 'Alice');
      const setup = before.view.notes.find((n) => n.source === 'Riverboat' && n.setup === 'set-aside');
      assert.ok(setup?.card);
      await originalAnswer(page, { type: 'RESOLVE_ABILITY', target: 'RIVERBOAT' });
      const next = await afterAnswer(driver, before);
      assert.ok(next.view.sinceLastDecision.some((e) => e.type === 'played' && e.card === setup.card));
    },
  },
  {
    name: 'transport-inheritance',
    about: 'Inheritance sets aside an Action and the original client plays it through an Estate',
    spec: {
      kingdom: ['Village', 'Smithy', 'Market', 'Cellar', 'Militia', 'Moat', 'Laboratory', 'Workshop', 'Remodel', 'Chapel'],
      landscapes: ['Inheritance'],
    },
    steps: [
      async (driver) => driver.until((d) => d.name === 'Alice' && d.decision.options.some(
        (o) => o.action === 'buy-landscape' && o.card === 'Inheritance'), ['Gold', 'Silver']),
      'buy Inheritance',
    ],
    async answerOnOfficial(page, driver) {
      const before = await driver.deciding();
      await originalAnswer(page, { story: 'INHERITANCE', type: 'SET_ASIDE', target: 'Village' });
      await afterAnswer(driver, before);
      await driver.until((d) => d.name === 'Alice' && d.decision.phase === 'action'
        && d.decision.options.some((o) => o.action === 'play' && o.card === 'Estate'), ['Silver']);
      const estate = await driver.deciding();
      assert.equal(estate.view.you.otherZones.setAside.known.Village, 1);
      await originalAnswer(page, { story: 'GAME_ACTION_PHASE', type: 'PLAY', target: 'Estate' });
      const next = await afterAnswer(driver, estate);
      assert.equal(next.view.you.inPlay.known.Estate, 1);
      assert.equal(next.view.you.hand.count, estate.view.you.hand.count);
    },
  },
];
