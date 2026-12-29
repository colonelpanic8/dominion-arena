# Testing rulings with scenarios

A scenario stages a position, plays steps from it as any seat, and checks what should then
be so. It needs no Rust, account or hosted game, and the same scenario always plays out the
same way.

```toml
name = "Moat can be revealed to an Attack, and then its player is unaffected"
source = "Moat's card text"

[p1]
hand = ["Militia"]

[p2]
hand = ["Moat", "Copper x4"]

[[steps]]
do = "p1: play Militia"
[steps.expect]
asked = "p2"
offers = ["Moat"]

[[steps]]
do = "p2: pick Moat"
[steps.expect]
coins = 2
p2.hand = ["Moat", "Copper x4"]
```

## Running one

- **Over MCP**, with nothing to install: the `run_scenario` tool takes the same fields as
  JSON. Production's server is `https://dominion-arena.duckdns.org/mcp`
  (`claude mcp add --transport http dominion <url>`).
- **From the terminal:** `dominion scenario FILE...`, or
  `cargo run -p dominion-server -- scenario FILE...`. A directory runs every scenario under
  it and `-` reads standard input. `--json` prints whole reports, and `--states` shows the
  table after every step.
- **As a regression test:** put the file in [`data/rulings`](../data/rulings). `cargo test
  -p dominion-server --test rulings` runs them all, and so does CI.

The report has each step's log, the whole table afterwards (hidden cards too) and the open
question with its options. To explore, leave out `expect`, look at the report, and run it
again with more steps.

| Result | Meaning |
| --- | --- |
| `passed` | Every `expect` held. |
| `failed` | Something wasn't as expected. `problems` says what. |
| `stopped` | A step couldn't be done, so the rest wasn't tried. |
| `engine_error` | The engine panicked, which is a bug whatever the ruling. |
| `unchecked` | Every step was done, and nothing was checked. |

## The position

- `p1` to `p6` have `hand`, `deck` and `discard` (both top first), `in_play`, `mats`
  (`tavern`, `island`, `native-village`, `exile`), `vp_tokens`, `coffers`, `villagers`,
  `favors`, `debt`, `projects` and `artifacts`. Give a player any cards and they own exactly
  those. Give none and they have the hand and deck the seed deals.
- `kingdom` can have any number of piles. Those of staged cards are added for you.
  `landscapes`, `setup` (a Bane, a Trait's pile, the Black Market deck), `colonies` and
  `shelters` work as in any game.
- Piles hold what a game would leave them: copies beyond what players start with come off
  their pile. `piles = { Province = 1 }` leaves fewer. `trash`, `boons` and `hexes` (the next
  ones, in order) can be set too.
- `turn`, `phase` (`action`, `buy` or `night`), `actions`, `buys`, `coins` and `potions` say
  where the turn is. It goes on from there: nothing that happens at the start of a turn does.
- Cards in `in_play` have no effect underway. To have a Duration's or an Attack's lasting
  effect, play the card in a step.
- `seed` decides shuffles. Name enough of the deck that none happens, or check only what
  doesn't depend on the order.

## Steps

A step is text, or a table of `do`, `refused` and `expect`. The text is a seat and what it
does, separated by `;`. Without a seat it is whoever must decide.

- `play A, B x2`, `play A as Way of the Ox`, `treasures`, `buy A`, `pay N` (Debt),
  `coffers N`, `villagers N`, `end` (the Action phase), `next` (the turn).
- `pick A, B` answers any question by card, option text or option number, in order. `pick
  none` chooses nothing, and `name CARD` names a card.
- Questions with only one possible answer are answered for you, and a phase with nothing to
  do ends by itself.
- `refused = true` is for a step that must turn out impossible.

## Checks

Only what `expect` gives is checked.

- `asked` (a seat, or `none` once the game is over), `prompt`, `offers` and `not_offers`
  check the open question. Many rules bugs are a choice that wrongly does or doesn't come up.
- `p1` to `p6` check `hand`, `deck`, `deck_top`, `discard`, `in_play`, `set_aside`, `mats`,
  `hand_size`, `deck_size`, `owns` (`{ Curse = 0 }`), `vp` and tokens. Lists must match
  exactly, in any order but the deck's.
- `turn`, `phase`, `actions`, `buys`, `coins`, `potions`, `trash` and `piles` check the table.
- `log` and `not_log` look for text in the lines the step added.

Take what you expect from the official text and rulings, and say where in `source`. What
the engine or dominion.games does is not evidence of what is right.
