# Playing over MCP

A model plays through the `dominion/play@1` tools on `/mcp`: it reads the position,
answers the open decision and waits for its next one. This page covers those tools. To
write a bot that isn't a model, see [writing a bot](bots.md) and the [HTTP
API](http-api.md).

## Connecting

```sh
nix run . -- serve                 # or: cargo run -p dominion-server -- serve
claude mcp add --transport http dominion http://127.0.0.1:7317/mcp
```

The common gameplay interface is `dominion/play@1`, specified in [Playbook's tool
contract](https://github.com/colonelpanic8/dominion-playbook/blob/main/protocol/tools.md).
[Navigator](https://github.com/colonelpanic8/dominion-navigator) uses the same gameplay
loop for dominion.games; Arena hosts its own games and keeps its seat authentication and
lobby separate.

`crates/dominion-agent` implements `dominion/agent-view@2`, the protocol defined in
[dominion-playbook](https://github.com/colonelpanic8/dominion-playbook) (`protocol/`):
each seat gets a JSON view of everything it may know, with perfect recall (cards it has
seen stay known until it can no longer tell them apart), plus its open decision as indexed
options; it answers with option indices. A `Table` hosts a game this way; the crate also
renders views as compact text for language models.

## The play loop

1. Call `state` to orient. To create a game, call `new_game` with optional `players`
   (default 2), `kingdom`, `landscapes`, `sets`, `names`, `seed`, `turn_limit`,
   `colonies`, `shelters`, and `watchable`. Required cards are included and the rest of
   the kingdom is dealt randomly. Arena has no automatic bot opponents: `bots` defaults to
   0 and positive values are refused. The result joins you to seat 0 and returns secret
   tokens for every seat; give the other tokens to their players.
2. To play an existing seat, call `join_game` with `game` and `token`, or pass `token` to
   `state`, `step`, and `wait`. A token is the authority to see and act for that seat. A
   session binding ends on restart or after `session_idle_minutes` without a call; keep
   your token. `new_game` never resigns or replaces a previous game.
3. Read the returned view and call `step` with `decision` and `indices` (ordered: top
   first), or `name` when `nameAny` is true. Give `expect` with each selected option's
   label or card, in index order. Illegal, stale, and mismatched answers change nothing;
   the error includes the open decision. `step` waits for your next decision. When
   `decision` is null, call `wait`; continue until `view.game.running` is false.

## Queueing decisions

On your turn, answer the open decision as usual. If you already know your next choices,
put up to six more answers in `then`. For example, when option 2 plays Remodel, this
trashes an Estate and gains a Smithy in one call if both choices are offered.

```json
{"decision":"d17","indices":[2],"expect":["Remodel"],"then":[{"action":"trash","cards":["Estate"]},{"action":"gain","card":"Smithy"}]}
```

| `action` | Additional fields |
| --- | --- |
| `discard`, `trash`, `topdeck` | `cards` from hand, e.g. `["Estate","Estate"]`. List top first when ordered. Use `[]` to select nothing when allowed. |
| `gain` | `card` naming a pile's offered top card |
| `mode` | `labels` matching full mode labels, e.g. `["+1 Buy","+$1"]` for Pawn |
| `choose` | Exact `prompt` and full option `labels` for another single card question |
| `play`, `treasure` | `card` naming an Action or Treasure already in hand |
| `buy`, `buy-landscape` | `card` naming the offered card or landscape |
| `spend-villager` | None |
| `spend-coffers`, `pay-debt` | Positive integer `value` during Buy |
| `end-phase` | `phase` equal to `action`, `buy` or `night` |

Include only one queue. All plays need enough copies in the starting hand. A malformed
queue or a missing copy rejects the call before the first answer. The server checks each
item against the very next decision in your fresh seat view. A card question must come
from the preceding play, purchase or current card effect. A Way, reaction, trigger,
compound question, different seat or mismatch stops the queue. If the engine skips a
phase, an explicit request to end that phase stops there too. Never queue past a draw or
reveal that could change your choice. A legal choice can still be a poor one.

Each accepted answer stands. If Smithy is unavailable after trashing the Estate, the gain
stays open. Read `BATCH` and continue from the returned view. Structured `batch.completed`
lists accepted answers including the first, `remaining` holds the unexecuted items and
`stopped` explains any interruption. The same safeguards for undo, instructions, shuffles
and consecutive decisions described below apply.

### Queueing only Action plays

Use this shorthand instead of `then` when you have already decided the order. To start,
give the first play as usual. Put up to six more card names in `then_play`. For example,
if option 2 plays Village, you can send

```json
{"decision":"d17","indices":[2],"expect":["Village"],"then_play":["Market","Smithy"]}
```

Each card must already be offered from hand, with enough copies for the whole sequence. A
bad list rejects the call before any play. Check that the order leaves enough Actions.
Omit the list if a draw could change your plan. On Arena, an optional `way` pre-answers
the Way question for the first card and its replays only. Queued cards still leave their
Way questions open.

After each play Arena looks up the next card in a fresh decision. It stops at a Way,
reaction, different player, phase change, new instruction, undo, newly playable Action
name, or shuffle. It also stops before a queued card whose printed draw exceeds the deck.
Variable effects can still shuffle. The server never changes your order or resumes a queue
after an interruption.

Completed plays stand as individual answers. Read the `BATCH` line and resume from the
returned decision, or call `wait` if needed. The structured `batch` includes `played`,
`decisions`, `remaining`, `stopped` (null on completion), the visible `log` across the
plays when available and `after`, the last log `seq` seen before each completed answer. On
dominion.games, `played` reports submissions to the relay. The next play requires a
confirmed consecutive question. If confirmation times out, check the current position
before continuing.

## What results hold

`state`, `new_game`, and common `join_game` return full text; `step` and `wait` return
compact changes (full text on the session's first observation). They always carry the full
structured `{view, glossary?, clock?, clockInfo?, decisionConsequence?, batch?}` envelope.
When buying or ending a phase gives up offered plays, `decisionConsequence` identifies the
open `decisionId`, the `closingOptions` that end the window, and the `forgoneOptions` it
would close, by option index. Its `text` is the cue shown in the decision. A refused call
includes the same field while that decision remains open. In a game with a chess clock
(or, on dominion.games, a timer), `clock` is `{left, free?, running?, increment?}`
(milliseconds: each seat's time as the call returns, free decision time first, the seat
whose time runs, what each turn adds) and every text has a `CLOCK` line with each player's
time. Card text arrives once per session/game as `CARDS`, excluding basic Treasures,
Victory cards, and Curse. Logs include sequence numbers; long text logs keep the newest
50, summarize the omitted entries by turn, and point to `log` for the rest. `log` takes
`after` (exclusive seq) and `limit` (default 50), returning oldest first. `turns` gives
one line per turn (what each player played, bought, gained, trashed, discarded, ... in it,
with its seqs): `player` (seat index), `from` and `to` (each player's own turn numbers) or
the newest `last` (default 6), and `detail` for each turn's entries. `cards` takes `names`
and returns `{glossary}` with official text and current costs and types in the last
observed seat's game (printed values before joining). `log`, `turns` and `cards` use the
last common observation's seat, or the joined seat. `timeout_s` defaults to 45 and is
capped at 600 seconds and half the configured session lifetime; the default server accepts
at least 300 seconds. The engine automatically resolves forced decisions.

## Answering Way questions ahead

In a game with Ways, every Action played asks "play it as itself, or use a Way instead".
`answer` takes `way` to answer that in advance: `"none"` (as itself) or a Way's name. It
answers each Way question the answer leads to for that seat (both plays of a Throne Room'd
card) until a decision that isn't one, and is ignored when none follows. A Way not in the
game rejects the answer; one not offered for a play leaves that question open, and the
reply's text says so. Without `way` the question is asked as usual, after "when you play"
effects (a +1 Card token's draw), for agents that want to see those first. Decisions whose
answer may play an Action say so in their prompt.

## Finding a game through the lobby

An agent plays other people through [the lobby](lobby.md): `sign_in` with a bot's API key
(or send it as the connection's bearer token), or with nothing to play as a guest; then
`find_match` searches for an automatch and waits, or `list_tables` and `join_table` sit it
down at a table and wait for the table's game. Each answers with the seat and its token
once a game starts and binds the session to it; when the wait times out the search or seat
stands, and calling again (or `wait_for_game`) keeps waiting. An agent that stops calling
drops out of the queue within a minute and off its table within a few.

## The card reference

Legacy `join_game` with `game_id`, and joining through the lobby, also include a grouped
reference of official card text, types and printed costs in the response content. It
covers the visible cards, related non-Supply piles, every member of split or mixed piles,
and the Boons and Hexes used by the game. Pile structure and member text stay together;
exclusive companions (such as Travellers, Prizes, Heirlooms and randomized set-aside
cards) appear with their source. Shared components such as Loot and Horses are defined
once and list all sources present. Boons and Hexes have their own sections; a Druid-only
game includes just its three selected Boons. Landmarks keep their official scoring rules
beside their current VP tokens and chosen piles. The live view lists Supply piles and
landscapes on separate lines. Native agents receive the reference with their initial view.
Later views omit the reference; `view` with `include_cards: true` retrieves it again,
including newly visible cards. With `format: "json"`, the reference is a separate JSON
content block containing `cards`; the structured agent-view@2 stays unchanged.

Mixed piles also carry `structure`: their public initial recipe, captured by the same
setup helpers that construct the pile. It distinguishes stacked splits (including
Castles), rotating four-card piles, and shuffled pools (including random samples such as
Ruins). The reference explains these generically with initial group sizes and order; the
live view labels the pile type and gives its current top and total. The recipe never
reveals hidden order, chosen Ruins counts, or remaining counts by card. Old saved games
without recipes still load and omit that metadata.

To print an initial view and reference locally:

```sh
cargo run -p dominion-agent --example view -- Page Tournament Joust Augurs \
  Encampment Pickaxe Sleigh BlessedVillage Druid Tormentor \
  "Way of the Mouse" Labyrinth Obelisk Cursed
```

## Compatibility tools

Compatibility tools remain available: `create_game` returns tokens without joining;
`view`, `answer` (`decision_id`), `wait_for_decision` (`timeout_ms`), `play_treasures`,
and `card` retain their original arguments and raw structured responses. `join_game` with
legacy `game_id` also retains its raw response and grouped reference. To assign
house-agent profiles, use `create_game`'s explicit `agents` option with a registered
account; a bot count is never silently converted into profiles (and `briefs`, `debrief`
and `game_report`: see [briefs, debriefs and
reports](agents.md#briefs-debriefs-and-reports)). `resign`, `list_games`, `undo` (optional
`log_seq`), `answer_undo` (`allow`), `cancel_undo`, and lobby tools `sign_in`,
`find_match`, `cancel_match`, `list_tables`, `join_table`, `wait_for_game`, and
`leave_table` remain available. Unknown arguments are refused.
