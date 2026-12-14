# Writing a partial policy

Each two-player case runs locally. The deciding role receives its own
`dominion/agent-view@2` as `s`, with legal options and public history.
Give two Rhai scripts in `play.policies`, one per role. The script runs from
the start at each real choice, in a fresh scope. Use exact card names.
An omitted policy pair asks at the first choice.

```rhai
if s.kind == "turn" && s.phase == "buy" {
    let treasure = s.play(["Gold", "Silver", "Copper"]);
    if treasure >= 0 { return treasure; }
    if s.coins >= 5 { return ask("first big buy"); }
}
```

## Answer or ask

- Return an offered zero-based index, an array of distinct indices in the
  requested order, or `name("Estate")` for a free name. Use `[]` to select
  zero cards when allowed. A separate None option needs its own index.
- `()`, falling off the end, or `-1` asks for help under a generated label.
  Use `ask("opening")` for a shared gap or `stop("shuffle")` for an intentional
  endpoint. Either can be resumed. An illegal answer or runtime error leaves
  the position open and marks the case invalid.
- `play.rules` adds one override per role, newest first. Give an empty string
  for an unchanged role. In an override only `()` falls through. A fresh
  `policies` pair replaces the base and clears old overrides.
- `play.breakpoint` runs before each decision. Return true or a string label
  to pause there, false or `()` to keep going. Breakpoints do not carry to
  children. On a fork, `first` must answer once and takes precedence over the
  breakpoint. Each fragment has its own scope.

## Read the position

- `s.seat` is the physical seat (0 starts), `s.role` follows a policy across
  swaps, `s.mine` indicates the active player is you, `s.turn` is the active
  turn number. `s.turns` and `s.other_turns` count turns started.
- `s.phase`, `s.actions`, `s.coins`, `s.buys`, `s.potions`, `s.bought` refer
  to the active turn. Your resources are `s.coffers`, `s.villagers`, `s.debt`.
  `s.vp` and `s.enemy_vp` are `()` if unavailable.
- `s.hand_size`, `s.deck_size`, `s.discard_size`, `s.other_hand_size`.
  For known counts use `s.hand("Copper")`, `s.deck(card)`, `s.discard(card)`,
  `s.in_play(card)`, `s.owned(card)`, `s.enemy(card)`, `s.trash(card)`.
  Zero known copies can coexist with unknown cards.
- `s.pile(card)` gives supply count by pile name or visible top, or -1 when
  missing. `s.empty` counts empty supply piles. `s.artifact(card)`,
  `s.enemy_artifact(card)`, `s.project(card)`, `s.enemy_project(card)` return bools.
- Public event history includes `s.last_play`, `s.last_gain`, `s.last_trash`,
  `s.other_gain`, `s.other_buy` (empty string before the event), counts via
  `s.gains(card)`, `s.enemy_gains(card)`, `s.plays(card)`, `s.enemy_plays(card)`,
  and the active turn number of a first gain via `s.first_gain(card)` and
  `s.enemy_first_gain(card)` (0 before the gain). Plays include Ways.
- `s.view()` is the full seat view as a Rhai map, including uncertain zones,
  decision groups and the log since this seat's previous answer. Optional
  keys can be absent. Inspect one case with `full: true` to see the field names.

## Match the offered decision

- `s.kind`, `s.purpose`, `s.source`, `s.prompt`, `s.min`, `s.max`, `s.len`.
  Check the actual prompt, including choices made on the other player's turn.
- `s.play(card)`, `s.buy(card)`, `s.pick(card)` accept a name or a priority
  array. They choose the first match, or -1. Buy includes landscapes. Pick
  matches a card under any action. `s.take(["Curse","Estate","Copper"],2)`
  takes up to two matching options, including distinct copies of the same card.
- `s.act("end-phase")`, `s.act("spend-coffers",2)`, `s.opt("trigger","Sheepdog")`,
  `s.label("Discard 2")` match action, action and value, action and card,
  or label substring. They return the first matching index or -1.
- Read an option with `s.action(i)`, `s.card(i)`, `s.zone(i)`, `s.text(i)`,
  `s.value(i)`, `s.cost(i)`. Missing values are empty strings, `()` for the
  numeric value and -1 for cost. Cost is the coin component only.

## Use the results

Start with a few deals. Read `pending_decisions`, then `inspect` a representative
case. Use `resume` with a new name and `play.rules` to extend a group. Use
`timeline` to find an earlier decision's `at`, then `fork` twice with the
same parent, case, at, samples and sample_seed, changing just `first`.
`compare` follows a role, default 0. A batch with `complete: true` has saved
every case, including any unresolved choices. Only normal game endings score.

For trusted local experiments only. Scripts have no file, shell, network,
module or model API. Source is limited to 64 KiB and 16 overrides per role,
with 25,000 operations per fragment. The researcher can inspect both players'
private decisions. Keep journals private and use a fresh holdout after tuning.

## Audit recorded choices

`audit` evaluates `when` as a boolean at every recorded answer from the
deciding seat's view. In addition to `s`, the query sees `picks` (the chosen
indices, an array) and `named` (the free card name or an empty string).
For example, `s.buys == 0 && picks.len() == 1 && s.action(picks[0]) == "spend-coffers"`
finds possible wasted Coffers. Limit to one policy with `role`. Count all
matching decisions using `matches`, or the first per case using `positions`.
Page using `from` and `count`. Give `fork` the returned list of `{case,at}`
as `positions` to rewind a whole batch to the first match in each case.
Omit `case`, `at` and `group` when using `positions`.
