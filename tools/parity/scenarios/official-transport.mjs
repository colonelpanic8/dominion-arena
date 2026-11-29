// What the dominion.games transport carries beyond a seat's table: the score page after
// the game, a game watched, the cards their client lacks, and the questions it asks as one
// that the engine asks as two.
export const OFFICIAL_TRANSPORT = [
  {
    name: 'game-end-score',
    about: 'the score page after the end notice: three piles empty',
    spec: { kingdom: ['Cellar', 'Chapel', 'Workshop', 'Remodel', 'Pawn', 'Courtier', 'Sentry', 'Moat', 'Militia', 'Village'] },
    steps: ['turns 20 Curse, Estate, Cellar'],
    after: ['turns 60 Curse, Estate, Cellar'],
    show: [{ button: 'Ok' }],
  },
  {
    name: 'resigned-score',
    about: 'the score page after Bob resigned',
    spec: { kingdom: ['Village', 'Smithy', 'Market', 'Moat', 'Militia', 'Cellar', 'Festival', 'Laboratory', 'Workshop', 'Remodel'] },
    steps: ['turns 6 Gold, Laboratory, Silver'],
    after: ['resign Bob'],
    show: [{ button: 'Ok' }],
  },
  {
    name: 'first-edition-refused',
    about: "first-edition cards their client doesn't have: its lobby refuses the game",
    spec: { kingdom: ['Adventurer', 'Chancellor', 'Feast', 'Spy', 'Thief', 'Woodcutter', 'Coppersmith', 'Great Hall', 'Saboteur', 'Tribute'] },
    steps: [],
    refused: 'Error setting up the kingdom.',
  },
  {
    name: 'spectator-midgame',
    about: 'a game watched without a seat: every hand face up',
    spec: { kingdom: ['Village', 'Smithy', 'Market', 'Moat', 'Militia', 'Cellar', 'Festival', 'Laboratory', 'Workshop', 'Remodel'] },
    steps: ['turns 6 Gold, Laboratory, Silver'],
    watch: true,
  },
  {
    name: 'scepter-replay',
    about: "Scepter's replay of a card in play beside its +$2, asked as one question",
    spec: { kingdom: ['Scepter', 'Village', 'Smithy', 'Market', 'Cellar', 'Militia', 'Moat', 'Laboratory', 'Festival', 'Workshop'] },
    steps: ['until Alice Scepter+Village: Scepter, Village, Silver', 'play Village', 'play Scepter'],
  },
  {
    name: 'transport-exile',
    about: "Transport's exile of an Action pile, picked with its choice",
    spec: {
      kingdom: ['Village', 'Smithy', 'Market', 'Cellar', 'Militia', 'Moat', 'Laboratory', 'Festival', 'Workshop', 'Remodel'],
      landscapes: ['Transport'],
    },
    steps: ['until Alice Copper+Copper+Copper: Silver', 'treasures', 'buy Transport'],
  },
  {
    name: 'watchtower-reaction',
    about: "Watchtower's reaction to a gain, an ability for trashing it and one for topdecking it",
    spec: { kingdom: ['Watchtower', 'Workshop', 'Village', 'Smithy', 'Market', 'Cellar', 'Militia', 'Moat', 'Laboratory', 'Festival'] },
    steps: ['until Alice Workshop+Watchtower: Workshop, Watchtower, Silver', 'play Workshop', 'pick Silver'],
  },
  {
    name: 'asceticism-trash',
    about: "Asceticism's $ paid asked as the cards it trashes",
    spec: {
      kingdom: ['Village', 'Smithy', 'Market', 'Cellar', 'Militia', 'Moat', 'Laboratory', 'Festival', 'Workshop', 'Remodel'],
      landscapes: ['Asceticism'],
    },
    steps: ['until Alice Silver+Silver+Estate: Silver', 'treasures', 'buy Asceticism'],
  },
];
