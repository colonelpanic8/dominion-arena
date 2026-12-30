# dominion-engine

A headless rules engine for the deck-building card game
[Dominion](https://www.riograndegames.com/games/dominion/), written in Rust, aiming
to implement every expansion.

Status: every expansion through Rising Sun is implemented, with the promos and the
cards removed in second editions: every Kingdom card, non-Supply card, Event,
Landmark, Project, Way, Ally, Trait, Prophecy, Boon, Hex, State and Artifact. Arcana
is unreleased: its previewed cards are implemented (Settlement, Survey, Lab Rats, Scribe,
Witch's Apprentice with Witch's Tower and Herb Garden; the Learning cards Footman,
Archivist and Potter with their Studies Hunting, Art of Memory and Pottery; Bourg,
Trinkets and Carriage House with Cart; Statue Garden, Frontier and Gallery; Retriever,
Piper and Gambler with its Study Mathematics; the Projects Cairn, Geology, Expertise,
Coinage, Quadrangle, Transportation, Chemistry, Storage, Forestry, Banking and Lecture
Hall), and its other entries are placeholders until their cards are public.

Card data (official text, cost, types) is available without a game:

```rust,ignore
use dominion_engine::{Card, Types};

let card = Card::from_name("Throne Room").unwrap();
println!("{} ({}, {}): {}", card, card.cost().unwrap(), card.types(), card.text());
assert!(card.is(Types::ACTION));
```

The data lives in `data/cards/<set>.json` and is compiled into the `Card` enum.

```rust,ignore
use dominion_engine::{Card, Game, GameConfig};

let mut game = Game::new(GameConfig {
    players: 2,
    kingdom: vec![Card::Smithy, Card::Village],
    seed: 42,
    turn_limit: None,
})?;
while let Some(decision) = game.pending().cloned() {
    let view = game.view(decision.player); // what that seat may see
    let response = my_agent.decide(&view, &decision);
    game.respond(response)?;
}
println!("{:?}", game.outcome());
```

`dominion_engine::play` runs this loop over a set of `Agent`s.

A `Game` can be cloned or serialized at any point, including mid-decision.

## Browser-free official-server play

`dominion online mcp` exposes the common gameplay tools against the official
`dominion.games` server, without Chromium. This experimental, version-pinned
backend supports an exclusive account playing server bots or public human
matchmaking (rated or unrated).
With `online_enabled` and `online_owner` configured, `dominion serve` shares the
connection through `/mcp/online` and the lobby. The owner manages it from the lobby's
Automatch tab (select an agent, start/cancel searches, pause/resume play, resign) and
sees its dominion.games rating on the Account tab. A game keeps the agent it started
with: pausing stops it, and only that agent resumes it. Its seat keeps its job through
a dropped connection, a reconnect and a restart of the server (the job is kept in the
account's state directory as `agent-job.json`), so the same seat plays on from a fresh
snapshot. Resigning (`POST /api/online/{id}/resign` with `{"game": <the running game's
id, as /manage gives it>, "reason": "..."}`) takes the owner signed in as themself: a
bot's API key, the credential to give automation that watches or recovers the account,
is refused. The server logs who resigned which game, from what client, and why. Anyone can watch the running game
from the Tables tab (`/online/<id>`), on the same page as Arena's own games, and read its
agent's transcript, rated or not; each finished game is recorded in Arena's
history for the agent that played it (else the owner), without changing anyone's
rating or tallies here. Each account also records its games as it was told them: every
message its client took, in `<account state>/games/<game>.partial.jsonl` while it is
played and `<game>.jsonl` once it has finished; a message the client refused is kept
there as `rejected`, with why. The history's Replay button plays a
finished one back step by step as that account saw it
(`GET /api/online/replays/{history id}?step=K`, a watcher's `SeatView` with
`replay.seat` set: no other seat's view can be asked for; its log is whole at every
step). A game recorded under an older
dominion.games client is read with that client's card list, from `online_cache_dir`. The
Leaderboard tab's dominion.games pane shows dominion.games' own leaderboard
(`GET /api/online/leaderboard?type=2p|3p|2p-blitz|3p-blitz`, public), asked of the first
connected account (the primary first) at most every 10 minutes; when dominion.games
doesn't answer, the last board read is served with the time it was read. The MCP
tools `official_leaderboard` (that board, filtered by name and paged) and
`official_rating` (a hosted account's `GET /api/online/<id>/rating`) read through the
same caches. Its
account setup, cache, state, reconnect rules, and current limitations are in
[the official-backend guide](crates/dominion-online/README.md). Arena's hosted
engine and existing APIs remain available through `dominion serve`.

## Binary client compatibility

Arena serves the pinned dominion.games 2.3.7 binary layouts using its own accounts,
lobby tables, game rules and records. This is independent of the official-account
client above. Enable the service in the flat settings file:

```toml
official_server_enabled = true
official_server_catalog_file = "/path/to/body-2.3.7.js"
# Required for the original client's host/port-only connection; ordinary HTTP / stays native.
official_server_root_socket = true
# Optional; defaults to $XDG_CONFIG_HOME/dominion/official-preferences.
official_preferences_dir = "/path/to/account-preferences"
# Tests only: also admit cards whose rules aren't reviewed for the transport, so the
# client can draw them; one of their questions ends the connection (default false).
# official_server_unreviewed_cards = true
```

The body must match the pinned SHA-256. The service never downloads a client or logs
in to an official server. A missing/mismatched catalog fails startup; all compatibility
routes are absent when disabled. A complete original graphical distribution is not
bundled. `official_client_assets_dir` currently refuses startup with an explicit missing
launcher error rather than presenting the native web client as the original application.

`/api/official/2.3.7` is the lifecycle WebSocket; the optional `/` alias accepts the same
commands. Both require an allowed same-origin `Origin` and enforce the existing Host
policy. A socket has 15 seconds to authenticate against Arena. It supports the special
probe envelope, password login, Arena session resume/reconnect, new table, joining as a
player, canonical rule edits/readiness, host transfer/removal, chat, completion and a
second game on the same connection. Login credentials and sessions never belong in URLs.
`POST /api/official/launch-code` exchanges existing Arena authentication for a 30-second,
single-use in-memory code usable by LoginWithCode; parent-session revocation revokes it.

Tables use explicit unrated, untimed and undo-off defaults. The original New Table request
can create an editable all-expansion table; compatibility is checked before any game
starts, including starts triggered by native readiness. Every rule change transforms the
latest Arena spec atomically. A table's timer is its chess clock: Reckless, Hasty, Friendly
and Patient are Arena's clocks of those names, and a Custom timer may set only the time at
the start of the game and at the start of each turn (with the client's low-time
thresholds). The client is told each player's time after every change, with the running
one ticking, and a player whose time runs out is shown as timed out. Other timers, undo
policies, live total-VP display, spectator table roles,
automatch and other unmapped rules/operations receive protocol failures. They are not
silently accepted. An account without a seat can watch a table's running game when it
is watchable (Spectate on the Tables tab): every player's hand face up, no questions, its
chat as someone watching; Leave Table goes back to the lobby. The Tables tab counts a
game's watchers (here and on the web client alike), and its table names the signed-in
ones. "Allow spectators: Friends only" lets nobody watch, as Arena keeps no friends. A table using a card the
client lacks (the first-edition cards removed in second editions) is refused with
"Error setting up the kingdom." and the connection stays open. Native-only tables retain their usual policies. Every game uses Hub's
existing transaction, persistence and completion hook; native and binary participants
share seats, chat and records. After restart, retained owned games reconnect using a
read-only detached table context; old lobby membership is not recreated.

`GET /api/official/coverage` returns the machine-readable catalog/semantic/requirement
report. Catalog presence, mapped semantics and exercised behavior are separate facts.
Setup admission and live projection can report gaps; this does not claim whole-expansion
support. An unsupported live state preserves the game for native continuation. Historical
log/event streaming and smooth animation parity remain separate work.

An existing seat can also attach to `/api/games/{id}/official/2.3.7?seat=<u8>` using a
seat token, Arena session or bot API key in `Authorization: Bearer ...`, or an Arena
session cookie. A bearer attachment may omit Origin; cookies require it. This fixed-seat
route keeps its stricter pre-upgrade authorization and capability checks. Its commands
remain AnswerQuestion, ReconnectGame, Resign, Ping and AnimationCompensationAck.

Account, table and game identities are stable, checked namespaces; snapshot card handles
are local to each replacement. A headless AttachedReceiver must use the selected player's
`Snapshot.state.players[seat].player_id`, rather than assuming account IDs equal seat
indices. New sockets restart message counters; question IDs increase across table/game
changes on a persistent socket. Stale answers cannot commit to a new decision or game.
Every command/update rechecks authorization; sessions and bot-key rotation revoke ongoing
access. Messages are bounded to 64 KiB inbound/4 MiB outbound, with bounded sends, heartbeat
checks and shutdown cancellation.

Run focused socket regressions:

```sh
nix develop -c cargo test -p dominion-server --test official_host --test official_lifecycle
```

With the separately obtained pinned body and the locked Node dependencies under
`tools/protocol-proof`, run the original service/model/question consumers against isolated
ephemeral listeners (synthetic accounts only):

```sh
just official-client-proof /path/to/body-2.3.7.js /path/to/evidence
just official-client-proof /path/to/body-2.3.7.js /path/to/mixed-evidence 1
```

The second command uses one original binary consumer and one native HTTP participant.
The fixture exercises original discovery/login/session checks, New Table creation/rule edits/chat,
fresh-client midgame resume, final-score reconnects and two ordinary games.
The report distinguishes original service/model/answer acceptance from full graphical
acceptance; DOM/canvas and Angular mounting are simulated. These tests never contact an
official server, import browser sessions, or download assets. See
[protocol proof tooling](tools/protocol-proof/README.md) for harness details and the exact
missing graphical assets.

## Playing over the agent protocol

`crates/dominion-agent` implements `dominion/agent-view@2`, the protocol defined in
[dominion-playbook](https://github.com/colonelpanic8/dominion-playbook) (`protocol/`): each
seat gets a JSON view of everything it may know, with perfect recall (cards it has seen
stay known until it can no longer tell them apart), plus its open decision as indexed
options; it answers with option indices. A `Table` hosts a game this way; the crate also
renders views as compact text for language models.

The `dominion` binary (`crates/dominion-server`) serves games over MCP (streamable HTTP):

```sh
nix run . -- serve                 # or: cargo run -p dominion-server -- serve
claude mcp add --transport http dominion http://127.0.0.1:7317/mcp
```

The common gameplay interface is `dominion/play@1`, specified in
[Playbook's tool contract](https://github.com/colonelpanic8/dominion-playbook/blob/main/protocol/tools.md).
Navigator uses the same gameplay loop for dominion.games; Arena hosts its own games and
keeps its seat authentication and lobby separate.

1. Call `state` to orient. To create a game, call `new_game` with optional `players`
   (default 2), `kingdom`, `landscapes`, `sets`, `names`, `seed`, `turn_limit`,
   `colonies`, `shelters`, and `watchable`. Required cards are included and the rest of
   the kingdom is dealt randomly. Arena has no automatic bot opponents: `bots` defaults
   to 0 and positive values are refused. The result joins you to seat 0 and returns
   secret tokens for every seat; give the other tokens to their players.
2. To play an existing seat, call `join_game` with `game` and `token`, or pass `token`
   to `state`, `step`, and `wait`. A token is the authority to see and act for that seat.
   A session binding ends on restart or after `session_idle_minutes` without a call;
   keep your token. `new_game` never resigns or replaces a previous game.
3. Read the returned view and call `step` with `decision` and `indices` (ordered: top
   first), or `name` when `nameAny` is true. Give `expect` with each selected option's
   label or card, in index order. Illegal, stale, and mismatched answers change nothing;
   the error includes the open decision. `step` waits for your next decision. When
   `decision` is null, call `wait`; continue until `view.game.running` is false.

**Queue decisions with `step`.** On your turn, answer the open decision as usual.
If you already know your next choices, put up to six more answers in `then`.
For example, when option 2 plays Remodel, this trashes an Estate and gains a Smithy
in one call if both choices are offered.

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

Include only one queue. All plays need enough copies in the starting hand.
A malformed queue or a missing copy rejects the call before the first answer.
The server checks each item against the very next decision in your fresh seat view.
A card question must come from the preceding play, purchase or current card effect.
A Way, reaction, trigger, compound question, different seat or mismatch stops the queue.
If the engine skips a phase, an explicit request to end that phase stops there too.
Never queue past a draw or reveal that could change your choice. A legal choice
can still be a poor one.

Each accepted answer stands. If Smithy is unavailable after trashing the Estate,
the gain stays open. Read `BATCH` and continue from the returned view. Structured
`batch.completed` lists accepted answers including the first, `remaining` holds
the unexecuted items and `stopped` explains any interruption. The same safeguards
for undo, instructions, shuffles and consecutive decisions described below apply.

**Queue only Action plays with `then_play`.** Use this shorthand instead of `then`
when you have already decided the order. To start,
give the first play as usual. Put up to six more card names in `then_play`.
For example, if option 2 plays Village, you can send

```json
{"decision":"d17","indices":[2],"expect":["Village"],"then_play":["Market","Smithy"]}
```

Each card must already be offered from hand, with enough copies for the whole
sequence. A bad list rejects the call before any play. Check that the order
leaves enough Actions. Omit the list if a draw could change your plan. On
Arena, an optional `way` pre-answers the Way question for the first card and
its replays only. Queued cards still leave their Way questions open.

After each play Arena looks up the next card in a fresh decision. It stops at
a Way, reaction, different player, phase change, new instruction, undo, newly
playable Action name, or shuffle. It also stops before a queued card whose
printed draw exceeds the deck. Variable effects can still shuffle. The server
never changes your order or resumes a queue after an interruption.

Completed plays stand as individual answers. Read the `BATCH` line and resume
from the returned decision, or call `wait` if needed. The structured `batch`
includes `played`, `decisions`, `remaining`, `stopped` (null on completion),
the visible `log` across the plays when available and `after`, the last log `seq`
seen before each completed answer. On dominion.games, `played`
reports submissions to the relay. The next play requires a confirmed consecutive
question. If confirmation times out, check the current position before continuing.

`state`, `new_game`, and common `join_game` return full text; `step` and `wait` return
compact changes (full text on the session's first observation). They always carry the
full structured `{view, glossary?, clock?, clockInfo?, decisionConsequence?, batch?}` envelope.
When buying or ending a phase gives up offered plays, `decisionConsequence` identifies
the open `decisionId`, the `closingOptions` that end the window, and the `forgoneOptions`
it would close, by option index. Its `text` is the cue shown in the decision. A refused
call includes the same field while that decision remains open. In a game with a chess clock (or,
on dominion.games, a timer), `clock` is `{left, free?, running?, increment?}` (milliseconds:
each seat's time as the call returns, free decision time first, the seat whose time runs,
what each turn adds) and every text has a `CLOCK` line with each player's time. Card text arrives once per session/game
as `CARDS`, excluding basic Treasures, Victory cards, and Curse. Logs include sequence
numbers; long text logs keep the newest 50, summarize the omitted entries by turn, and
point to `log` for the rest. `log` takes `after` (exclusive seq) and `limit` (default
50), returning oldest first. `turns` gives one line per turn (what each player played,
bought, gained, trashed, discarded, ... in it, with its seqs): `player` (seat index),
`from` and `to` (each player's own turn numbers) or the newest `last` (default 6), and
`detail` for each turn's entries.
`cards` takes `names` and returns `{glossary}` with official text and current costs and
types in the last observed seat's game (printed values before joining). `log`, `turns`
and `cards` use the last common observation's seat, or the joined seat. `timeout_s` defaults
to 45 and is capped at 600 seconds and half the configured session lifetime; the default
server accepts at least 300 seconds. The engine automatically resolves forced decisions.

Compatibility tools remain available: `create_game` returns tokens without joining;
`view`, `answer` (`decision_id`), `wait_for_decision` (`timeout_ms`), `play_treasures`,
and `card` retain their original arguments and raw structured responses. `join_game`
with legacy `game_id` also retains its raw response and grouped reference. To assign
house-agent profiles, use `create_game`'s explicit `agents` option with a registered
account; a bot count is never silently converted into profiles (and `briefs`, `debrief`
and `game_report`: see "Briefs, debriefs and reports"). `resign`, `list_games`,
`undo` (optional `log_seq`), `answer_undo` (`allow`), `cancel_undo`, and lobby tools `sign_in`, `find_match`, `cancel_match`, `list_tables`, `join_table`,
`wait_for_game`, and `leave_table` remain available. Unknown arguments are refused.

Legacy `join_game` with `game_id`, and joining through the lobby, also include a grouped reference of official
card text, types and printed costs in the response content. It covers the visible cards,
related non-Supply piles, every member of split or mixed piles, and the Boons and Hexes
used by the game. Pile structure and member text stay together; exclusive companions
(such as Travellers, Prizes, Heirlooms and randomized set-aside cards) appear with their
source. Shared components such as Loot and Horses are defined once and list all sources
present. Boons and Hexes have their own sections; a Druid-only game includes just its
three selected Boons. Landmarks keep their official scoring rules beside their current
VP tokens and chosen piles. The live view lists Supply piles and landscapes on separate
lines. Native agents receive the reference with their initial view. Later views omit the
reference; `view` with `include_cards: true` retrieves it again, including newly visible
cards. With `format: "json"`, the reference is a separate JSON content block containing
`cards`; the structured agent-view@2 stays unchanged.

Mixed piles also carry `structure`: their public initial recipe, captured by the same
setup helpers that construct the pile. It distinguishes stacked splits (including
Castles), rotating four-card piles, and shuffled pools (including random samples such
as Ruins). The reference explains these generically with initial group sizes and order;
the live view labels the pile type and gives its current top and total. The recipe never
reveals hidden order, chosen Ruins counts, or remaining counts by card. Old saved games
without recipes still load and omit that metadata.

To print an initial view and reference locally:

```sh
cargo run -p dominion-agent --example view -- Page Tournament Joust Augurs \
  Encampment Pickaxe Sleigh BlessedVillage Druid Tormentor \
  "Way of the Mouse" Labyrinth Obelisk Cursed
```

An agent plays other people through the lobby (see "Accounts and the lobby"): `sign_in`
with a bot's API key (or send it as the connection's bearer token), or with nothing to
play as a guest; then `find_match` searches for an automatch and waits, or `list_tables`
and `join_table` sit it down at a table and wait for the table's game. Each answers with
the seat and its token once a game starts and binds the session to it; when the wait
times out the search or seat stands, and calling again (or `wait_for_game`) keeps
waiting. An agent that stops calling drops out of the queue within a minute and off its
table within a few.

In a game with Ways, every Action played asks "play it as itself, or use a Way instead".
`answer` takes `way` to answer that in advance: `"none"` (as itself) or a Way's name. It
answers each Way question the answer leads to for that seat (both plays of a Throne
Room'd card) until a decision that isn't one, and is ignored when none follows. A Way
not in the game rejects the answer; one not offered for a play leaves that question open,
and the reply's text says so. Without `way` the question is asked as usual, after "when
you play" effects (a +1 Card token's draw), for agents that want to see those first.
Decisions whose answer may play an Action say so in their prompt.

Games survive restarts: the server saves each game (with its seat tokens, so the files
are private to you) to `$XDG_STATE_HOME/dominion/games/<id>.json` after every change and
resumes them on startup. Finished games are deleted on a later startup once they are a
week old. One server uses the directory at a time. `--ephemeral` keeps games in memory
only.

The same server has a JSON API under `/api` for browser clients (types in
`crates/dominion-protocol`: `api` and `lobby`). A seat authenticates with its token as
`Authorization: Bearer <token>` (or `?token=` on the event stream), like MCP agents. An
account authenticates with its session: the `dominion_session` cookie that signing in
sets, or the same token (or a bot's API key) as a bearer token. On the game routes a
session stands in for the token of a seat its account plays (`?seat=N` says which, when
it plays several). Errors are `{"error": "..."}` with 400 (bad request), 401 (not signed
in, or a missing or wrong token), 403 (not yours to do; a request another site's page
made), 404 (unknown game, table, player or route), 409 (stale decision, not this seat's,
or it doesn't fit the state of things), 413 (a body over 64 KiB), 422 (invalid answer),
429 (too many lately, with `Retry-After`), 503 (the server is at capacity or a game is
waiting for snapshot recovery) or 500.

| Route | Body | Returns |
| --- | --- | --- |
| `GET /api/cards` | | every card-shaped object as printed |
| `GET /api/presets` | | `[{name, about, cards, kingdom, landscapes}]`: the featured-pool presets (see "Featured pools") |
| `GET /api/settings` | | the web client's settings: `{webAnimations, webAnimationSpeed, webMoveKingdom, webConfirmSingle, webBackground, webSounds, webVolume, bannedCards, registration, guests}`; `bannedCards` is the asker's own list once they have set one |
| `GET /api/version` | | the build the server runs: `{commit, commitTime, started}`: the commit (`-dirty` when built with changes; empty when unknown), its time as `YYYYMMDDHHMMSS` UTC, and when the server started in milliseconds since the Unix epoch |
| `PUT /api/settings/banned-cards` | `["Witch", ...]` | the settings, after replacing the asker's Banned cards list (signed in) |
| `PUT /api/settings/allowed-cards` | `["Base", "Moat", ...]` | the settings, after replacing the asker's Allowed cards list (signed in; a set's name stands for its Kingdom piles and landscapes; `[]` allows every card) |
| `GET /api/games[?id=G][&running=true]` | | the games (only game `G`, only those still running), as `list_games` gives them, with `joined` (per seat, whether its token has been used since the server started), `source` (`direct`, `table`, `automatch`), `rated`, `watchable`, `users` (per seat, the account playing it), `agents` (per seat, the server's agent playing it) and, while it runs, `progress`: `{player, turn, phase, seats}`, the seat whose turn it is, its turn number and phase, and in a watchable game per seat its `vp` if the game ended now and the cards it `owned` by name |
| `GET /api/assessments` | | how the models judge their own games, by game id, in the running games anyone may watch (dominion.games ones too, as `dominion.games-<id>`): per seat with any, `{seat, history: [{turn, standing}], read}`, the last `standing` of each turn, oldest first, and the `read` given with the latest |
| `POST /api/games` | `create_game`'s arguments, including optional `agents` (profile name or `null` per seat) | 201, the game id and tokens for seats without agents |
| `POST /api/deal` | `{players, sets?, kingdom?, fromSets?, removedFrom?, landscapes?, slots?, banned?, featured?, seed?}` | `{kingdom, landscapes, seed}`: the kingdom those rules deal, without creating a game |
| `GET /api/seat` | | `{gameId, seat, name}` of the token |
| `GET /api/games/{id}/view[?logFrom=N]` | | `{view, version, deciding, table, undos, canUndo, undo, meta}`; with `logFrom`, the log from entry N. `table` holds what the graphical table draws beside the view: each player's cards in play in the order played and the top of their discard pile, as far as the seat may see them. `undos` counts the undos done: when it changes, the log may differ from what was held at any entry. `canUndo`: the seat may ask to take back its last answer now. `undo`: `{rule, request?, refusedBy?}`, the game's rule (`off`, `ask`, `free`), the undo waiting to be allowed (`{by, answers, waiting}`: the seat asking, how many answers it takes back, the seats yet to allow it), and the seat that refused the viewer's last request. `meta`: `{source, rated, voided?, watchable, timed, users, connected, forfeitAt?, clock?, watchers, ended?, now}` (`now`: the server's clock, to read `forfeitAt` and `clock` against; `clock`: see "Chess clocks") |
| `POST /api/games/{id}/answer` | `{decision, indices}` or `{decision, name}` | the same, after it |
| `POST /api/games/{id}/undo` | `{logSeq?}` (optional) | the same with the whole log, after asking to take back the seat's last answer, or with `logSeq` the answer that led to that log entry, with every answer after it, every seat's. Under the `free` rule, or when every other seat is played by the server's agents (which allow every undo), it happens at once; under `ask` it waits for the other seats to allow it, and the seat answering withdraws it. The game is replayed from its start to that point, shuffles and all, so it comes back exactly; decision ids are never reused. Every answer is saved with the game, so an undo works across a restart (a request waiting does not survive one). 409 when the seat has nothing to take back or another seat's request is waiting; 403 under `off`, after a resignation, and in any lobby game once it is over |
| `POST /api/games/{id}/undo/allow` | | the same, after the seat allows the undo waiting for it; the undo happens once every seat asked has |
| `POST /api/games/{id}/undo/refuse` | | the same, after the seat refuses the undo waiting for it; the asking seat sees `refusedBy` until it acts again |
| `POST /api/games/{id}/undo/cancel` | | the same, after the seat withdraws its own request |
| `POST /api/games/{id}/resign` | | the same, after the seat has resigned |
| `GET /api/games/{id}/watch[?logFrom=N][&as=S][&step=K]` | | the same shape for someone watching (no account needed; the game must be watchable): no seat or decision; every player’s hand, deck and other owned cards visible. With `as`, what seat `S` knows instead (its view, `spectating`, without its decision). With `step`, a finished game replayed to just after its `K`th answer (`0` is its first decision), with `replay`: the step, how many there are and where each turn starts; the web client's `/game/{id}/replay` (a dominion.games game's from `/api/online/replays/{id}`) |
| `GET /api/games/{id}/recording` | | the game's recorded `dominion/events@1` stream as written, the file `state_dir/<game id>.events.jsonl` or `.events.cbor` beside its snapshot: `application/jsonl` or `application/cbor-seq`. It shows every hidden card and every shuffle's order, so only once the game can no longer change: over, and retired or allowing no undo (409 before; a game made here allows undo, so once it is retired), to its seats, or to anyone if it is watchable (403 otherwise); 404 for a game recorded without one, or whose recording stopped |
| `GET /api/games/{id}/events` | | server-sent `change` events with `{version, chat}`: on connect, after every change (also, within seconds, when a seat connects or leaves or the number watching changes), and when something is said in the game's chat. With a seat it keeps the seat connected; without one, for a watchable game, it is a watcher's |
| `POST /api/auth/register` | `{name, password}` | 201, the account (`Me`), and the session cookie. From a guest's session the guest becomes the account (and keeps its name when `name` is left out) |
| `POST /api/auth/login` | `{name, password}` | the account and the session cookie |
| `POST /api/auth/guest` | `{name?}` | 201, a guest account and its session cookie |
| `POST /api/auth/logout` | | 204; the session is over |
| `GET /api/me` | | `{user: {name, kind, rating?, pools?, owner?}, rating: {rating, deviation, games, official?}, pools?, stats: {games, wins}, bots}`; `rating` is the one in the Wide card pool, `pools` those in the others once they have a game (`[{pool, rating}]`) |
| `PUT /api/me/password` | `{current, new}` | 204; the account's other sessions are over |
| `PUT /api/me/avatar` | a PNG, JPEG or WebP image, at most 64 KB | `Me`; the account's picture (the web client sends the middle square at 256 px) |
| `DELETE /api/me/avatar` | | `Me`, without a picture |
| `GET /api/me/games` | | the seats the account plays, with their tokens |
| `POST /api/me/bots` | `{name}` | 201, `{bot, key}`: a bot and its API key, shown this once |
| `POST /api/me/bots/{name}/key` | | a new key for the bot; the old one stops working |
| `DELETE /api/me/bots/{name}` | | 204 |
| `GET /api/bot/events[?games=N][&players=N][&about=text][&private=true]` | | with a bot's API key, server-sent events: `games` (`{games}`, the seats the bot holds in running games, with their tokens) on connect and whenever they change, and a last `closed` (`{reason}`: `replaced` or `revoked`) when the server ends it. While it is open others may play the bot ([docs/bots.md](docs/bots.md)) |
| `GET /api/lobby` | | `{version, you, online, searching, tables, table, queue, games, house, bots?, official?}`: the lobby as the asker sees it; `bots` lists the players' bots connected now that the asker may play (`{user, offer, playing}`); `official` lists the dominion.games accounts the server keeps connected and their games |
| `GET /api/lobby/events` | | server-sent `change` events with `{version, chat}`; while it is open the account counts as connected |
| `POST /api/tables` | `{spec?, seats?, watch?}` | 201, the new table, hosted by the asker; with `watch` the host watches instead of sitting (the table must allow spectators), and `seats` are all its seats (default two open ones), so the server's agents may fill every one |
| `GET /api/tables/{id}` | | the table: `{id, host, spec, seats, spectators?, hostReady?, game?, lastGame?}`; an agent seat's `by` names who seated it |
| `PUT /api/tables/{id}/spec` | a `TableSpec` | the table, with its new rules (host) |
| `PUT /api/tables/{id}/seats` | `[{"player": name} \| "open" \| {"token": name}, ...]` | the table, with those seats (host) |
| `PUT /api/tables/{id}/seats/{seat}` | `{"agent": name}` \| `"open"` | the table, with one of the server's agents in that open seat (anyone at the table who may seat them), or an agent seat open again (whoever seated it, or the host) |
| `POST /api/tables/{id}/join` | `{seat?}` | the table, with the asker seated (also from watching it) |
| `POST /api/tables/{id}/spectate` | | the table, with the asker watching it: joined from the lobby, or their seat given up (it opens) |
| `POST /api/tables/{id}/ready` | `{ready}` | the table; its `game` once that has started |
| `POST /api/tables/{id}/leave` | | 204 |
| `POST /api/automatch` | `{players?, opponents?, pool?, rated?}` | the search: `{state, since, request, gameId?}` |
| `DELETE /api/automatch` | | 204 |
| `GET /api/chat/{channel}[?after=N]` | | `{messages: [{seq, at, from, kind, text}]}`; channels are `lobby`, `table-<id>` and `game-<id>` |
| `POST /api/chat/{channel}` | `{text}` | 204 |
| `GET /api/users/{name}` | | a player's page: rating, tallies, latest games and `ratingHistory`, what every rated game did to their rating (`{ended, before, after}`, oldest first); both are of the Wide card pool, and `pools` has the others (`[{pool, rating, history}]`) |
| `GET /api/users/{name}/avatar` | | their picture; `UserRef.avatar` is the `v` that versions its URL |
| `GET /api/users/{name}/opponents[?venue=arena\|official][&rated=true]` | | their record against everyone they played, most games together first: `{opponents}`, each a `Matchup` (a win is finishing ahead of them, a loss behind); one of the server's agents that played under more than one model is a `Matchup` for each, its `model` saying which |
| `GET /api/leaderboard[?pool=ID][&limit=N][&offset=N][&only=people\|machines\|agents\|bots][&includeHidden=true][&includeSuperseded=true]` | | Rated accounts ranked within the selected group on one card pool's leaderboard (`wide` unless asked; see "Card pools"). Hidden accounts and superseded models are filtered independently before ranking and paging. The default limit is 50 and the maximum is 200. |
| `GET /api/leaderboard/pools` | | The current catalog, including retired leaderboards. Each pool has a stable `id`, display `name`, `sets`, `may_miss` and `retired` flag. |
| `PUT /api/leaderboard/pools` | `{previous, pool}` | Admin session only. Send the previous catalog and one new or updated pool. A stale catalog returns 409. |
| `GET /api/leaderboard/coverage` | | how much of each expansion the bots and agents with a rating play: `{expansions, players}`, each expansion, Arcana and the promos last, with whether Wide counts it (`counted`) and all its `cards` (`{piles, landscapes}`) and each player with what it `plays` of them, in the same order. It follows Allowed cards lists and what agents exclude, not Banned lists. Hidden accounts are left out |
| `PUT /api/agents/cards` | `{"agent":"TGG Search","excluded":["Arcana"]}` | the list as kept, after replacing the cards and sets one of the server's agents doesn't play (admin only; `[]` plays every card) |
| `PUT /api/leaderboard/visibility` | `{"name":"Opus Coached High","visible":false}` | 204, updates the shared Arena leaderboard for one account (admin only) |
| `GET /api/history[?user=name][&venue=arena\|official][&rated=true][&voided=true][&q=text][&vs=key[&vsModel=model]][&player=name][&style=pattern][&model=model][&boards=json][&before=ended[&afterId=id]][&limit=N]` | | finished games here and on dominion.games, newest first: `{games, next?, nextId?}`; voided games are left out unless `voided=true` (never with `rated=true`), and a voided game has `voided` (when); `q` matches a player, the account behind a seat, an agent's model or program, or a card; `vs` keeps the games against one opponent (a `Matchup`'s `key`), and `vsModel` those where it was played by one model (its `model`; empty for none); `player` those with a seat of that name (a player on dominion.games); continue with `before=next&afterId=nextId` even after an empty page. A timestamp alone skips all games at that millisecond |
| `GET /api/dominion.games/{name}` | | a player on dominion.games as the games recorded here know them: `{name, kept?, games, level?, playedBy, opponents}`; `kept` (`{id, owner}`) for one of the official accounts the server keeps, `playedBy` the agents and people here who played as it (`{seat, games, wins}`), `opponents` their record against each opponent (`Matchup`s). A player's `/api/users/{name}` lists the names they played under there as `officialNames` |

`POST /api/deal` deals the way a dominion.games table does: the required `kingdom` piles
and `landscapes`, one random pile from each set in `fromSets`, then randomizers from
`sets` (default: every released set) shuffled into one stack fill the kingdom up to ten
piles, a landscape going to a free slot that takes its kind (`slots`: `{kinds: ["event",
"landmark", "project", "way", "trait"], optional}`; the default is the rulebook's two: any
kind, then any but Way, both optional; a slot that isn't optional is always filled). Cards
in `banned` are never dealt. Creating a game with the result's `kingdom`, `landscapes` and
`seed` sets up exactly that kingdom, and `sets` alone with a seed deals what
`POST /api/games` deals from those sets with that seed. Cards removed in second editions
are dealt at random only from the sets named in `removedFrom`, of those in `sets` and
`fromSets`.

**Featured pools.** `featured: {preset?, cards?, kingdom?, landscapes?}` deals some of the kingdom
from a pool of cards chosen for it, to play games built around a few cards (a new
expansion's previews, a set to learn). `cards` names Kingdom piles and landscapes that a
slot can be dealt (Events, Landmarks, Projects, Ways, Traits); a set's name stands for
all of its implemented ones but those removed in second editions (`"Arcana"`: the 17
Kingdom cards and 11 Projects previewed so far). After the required cards and `fromSets`, `kingdom`
random piles of the pool (default 3, at most 10) and `landscapes` of its landscapes
(default 1, at most the number of `slots`, each going to a slot that takes it) are dealt
from it, then the rest as usual, so a featured card is never dealt twice and may also
come up among the rest. A pool smaller than its counts deals what it has; `0` deals none
of that kind. Banned cards are never dealt from it. The same rules and seed deal the same
kingdom. The pool is kept with the game and shown with it in History. Only admins may
use a featured pool in a rated game.

A preset is a featured pool the server offers by name (`GET /api/presets` lists them):
`featured: {"preset": "Arcana Preview"}` is its cards and counts, any `cards` given are
added to them, and `kingdom` or `landscapes` given replace its own. An unknown name is
refused. A preset's cards are read from the card data when it is used, so a card
implemented later joins it. The game's record keeps the preset's name beside the cards
and counts it dealt, and History names it. The one preset:

- **Arcana Preview**: Arcana's implemented Kingdom cards and Projects (not the cards only
  named so far), dealing 3 Kingdom piles and 1 Project, as dominion.games' preview games
  do.

`/assets/` serves the asset cache (`assets_dir`), then the web client's own bundled files
(`web_dir/assets`), and every other path the built web client (`web_dir`, falling back to
its `index.html`); without a cache, `/assets/manifest.json` is 204 No Content. These
routes accept the same Host headers as `/mcp`.

### Accounts and the lobby

The server can host strangers. Anyone may register an account (a name and a password,
kept as an argon2 hash), play as a guest (a name, or `Guest <number>`, and no password:
the browser or agent that made it holds its only session), and, once registered, make up
to five bots: accounts of their own for agents, which sign in with an API key
(`dk_...`). The configuration can declare bots too (`[[bots]]`: a name, its owner and a
file holding its key), for automation whose key lives in a secret store: each start
makes one its owner's if no account has its name, and gives it that key. Names are 2 to 20 letters, digits, spaces, `_`, `-` and `.`, each one
person's, whatever its case. `registration = false` and `guests = false` close either
door. A guest who registers keeps their account and its games. Sessions last sixty days
unused (a guest's thirty, after which the guest is forgotten once its games are over).

**Invites.** `admins` names registered accounts that make invite codes, in the Account
tab or with `POST /api/invites` (`uses`, default 1; `days` until it expires, default 30,
0 never; a `note`), list them (`GET /api/invites`, with the accounts that used each) and
revoke them (`DELETE /api/invites/{code}`). Registering with a code (`invite` beside the
name and password, or the code's link, `/invite/<code>`) uses it up, and works even with
`registration = false`: on a closed server it is how someone new gets an account, and so
the server's agents to play. The accounts made with a code stay when it is revoked.

Games made by `create_game` / `POST /api/games` stay what they were: their seats are
played by token, by whoever holds it. The lobby makes games between accounts:

- **Tables.** A host creates a table with its rules (`TableSpec`: what `POST /api/deal`
  takes but `banned` and `seed`, `featured` among it, plus `pool`, `colonies`, `shelters`,
  `turnLimit`, `randomizeOrder`, `respectBanned`, `rated`, `watchable`, `timed`, `clock`,
  `undo`: `off`, `ask` or `free`) and its seats: open ones anyone signed in may take, and
  token seats, which the host fills by handing out the seat's token once the game starts
  (a second player at the same screen, an agent without an account). The host changes
  the rules and the seats; changed rules make everyone unready. The game starts once no
  seat is open and every player has said they are ready, with a kingdom and a seed the
  server chooses; each player's account is handed its seat's token (`GET /api/lobby`,
  `GET /api/me/games`), so the game is played as any other. An account is at one table
  at a time, seated or watching (spectating, where the table allows spectators: they
  watch its game once it starts, and may sit down while a seat is open). A host who
  watches still sets the rules and the seats and starts the game (`ready`, kept as
  `hostReady`) once every seat is taken and every player is ready. Anyone at the table
  who may seat the server's agents puts one in an open seat: it counts against their
  agent seats and limits, and leaves with them. A table goes with the last person at
  it, and tables don't outlive the server (their games do).
- **Players' bots.** A bot that keeps `GET /api/bot/events` open with its API key is
  offered as an opponent (`GET /api/lobby`'s `bots`): anyone signed in may seat it at a
  table by name (`{"agent": name}`) or ask for it in a search of agents, which also finds
  one by itself. It says how many games it plays at once, in how large a game, and
  whether only its owner may play it; its games are timed, deal only cards on its Allowed
  list, and take none of anyone's agent seats. It runs wherever its owner runs it and is
  told its seats over the stream. [docs/bots.md](docs/bots.md) is the guide, with an
  example bot.
- **Automatch.** `POST /api/automatch` (or `find_match`) searches for a game: the player
  counts you accept, whether you want `humans`, `agents` (bots, and anyone connected over
  MCP) or `any`, the card pool to play in (`pool`; without one, the widest that everyone
  in the game plays), and whether a rated game is welcome. Searches that fit each other
  are paired, those with the widest pool first, then the closest in rating there, into a
  timed, watchable game with a random kingdom from that pool's sets that leaves out the cards on its players' Banned lists and deals only cards on all
  their Allowed lists (players no pool fits, who asked for none, play unrated with the
  cards they share if those are ten Kingdom piles), where an undo needs the other
  players to allow it. A search is refused if it asks for a pool
  its player's lists leave too much out of, or names one of the server's agents for an
  account that may not seat them. A search ends when its player disconnects.
- **Ratings and records.** A game counts for ratings (Glicko-2, a game a rating period,
  a day unplayed another) when it says so and every seat is a different registered
  account or bot (one made with `rated: true` has a different one of the server's agents
  in every seat; the history lists it as `arranged: agents`); a bot against its owner, or
  two bots of one owner, play for nothing, and so does any game with a guest or a token
  seat. Every finished lobby game leaves a record (`GET /api/history`), which stays when
  the game itself is deleted, and so does every finished game of an official account
  (`venue: official`, with dominion.games' `officialId`), which counts for no rating or
  tally here. A game in the history holds its `seed` and the `version` (commit) of the
  server that hosted it, and for each seat one of the server's agents played, its
  `agent`: the setup its runner reported (agent, program, model, effort, the runner's
  `version`, and the `playbook` it was given: path, git `commit` and `dirty` where git
  can tell, and `digest`, a SHA-256 of its files), and every `attempt` (when it started,
  its archive's directory name, the `error` that stopped it, and its `setup` where that
  changed since the first).
- **Card pools.** Each leaderboard has its own ratings and a pool of expansions.
  The defaults are **Wide** (`wide`, all sets), **Base + 5** (`base-plus-five`, Base,
  Intrigue, Seaside, Prosperity, Hinterlands and Renaissance) and **Base** (`base`).
  Exact pools require every current Kingdom pile and landscape in their sets.
  Wide allows up to three missing expansions by default. An expansion counts when
  at least 75% of its Kingdom piles are available. Promos and Arcana are outside
  this calculation. Automatch uses the widest shared pool when none is requested.

  Choose a pool in Automatch or My Table, or supply its ID as `pool` in a search,
  table spec or `POST /api/games`. For example, `{"pool":"base","rated":true}` in
  a table spec requests a random Base game. An explicit pool determines the deal
  and the leaderboard even if the cards drawn happen to fit a smaller pool.
  Player lists and bot support still apply. The table shows its eligible pool
  before play. If the seats or their card lists disqualify the deal, it plays unrated.

  Only an admin session may choose cards, featured pools, a seed or setup for a
  rated game. For example, an admin can set `{"pool":"base-plus-five","rated":true,
  "kingdom":["Village"]}` to pin Village and deal the remaining piles from Base + 5.
  Named piles and landscapes must belong to the selected pool. A non-admin request
  to customize a rated deal returns HTTP 403. Set `rated` to false for custom games.

  In **Leaderboard → Manage pools**, admins can create, rename, edit, retire and
  restore leaderboards. Changing a deal resets readiness at affected tables and ends searches
  for that specific pool. Retired boards retain their standings and URLs. Renaming or editing
  a pool leaves past results and ratings in place. Wide remains the main board
  for official skill estimates and `seed-rating`. The editor saves the catalog in
  `$XDG_CONFIG_HOME/dominion/pools.toml` by default. Keep IDs stable when editing
  the file directly and mark obsolete boards retired. A new board uses the first
  unused `pool-N` ID starting at `pool-1`.
- **Game patterns.** In History, filter by matchup, seat pattern or highlight. A
  Playstyles comparison links to the games behind a pattern, keeping its account,
  model and board filters. The history API accepts the pattern key as `style`
  and the serialized Stats query as `boards`. Watchable Arena games with indexed
  turns include `flow.seats`. Compare each player's own turns, including extra
  turns, and select a turn to see the cards gained. Off-turn gains count separately.
  Coins are the highest balance at a Buy decision. If the recording is unavailable
  and the saved answers cannot be replayed, the coin balance, purchase breakdown
  and net card change stay unknown. The background indexer rebuilds older stats
  from retained snapshots after startup.
- **Leaderboard visibility.** An account enters the standings after its first rated
  finish. Each pool lists ranked players first, then provisional players in rating
  order. Ranking requires at least five rated games in that pool and a current Glicko-2
  deviation of at most 150. The API keeps `rank` as the one-based list position for
  compatibility. When `provisional` is true, show a dash in place of a rank.
  A named agent profile gets its own account when offered, and an on-demand
  catalog agent gets one when seated. Two names can run the same model and keep
  separate ratings. In **Leaderboard → Arena → Manage visibility**, admins can hide or
  restore each account. **Show hidden** includes those accounts. **Show superseded**
  includes older models. Use both for the full list. These filters leave profiles,
  games and ratings intact. The MCP tool `leaderboard` accepts `pool`, `include_hidden`,
  `include_superseded`, `only`, `offset` and `limit`.
  Call `set_leaderboard_visibility` with the same JSON as the HTTP update and send an
  admin's Arena session as the request's bearer token. A bot key or guest session
  cannot edit the board.
- **Cards an agent doesn't play.** An admin can name the Kingdom piles, landscapes and
  whole sets one of the server's agents doesn't play, with the MCP tool
  `set_agent_cards` or `PUT /api/agents/cards`: `{"agent": "TGG Search", "excluded":
  ["Arcana"]}` replaces that agent's list, and `[]` clears it. Send an admin's Arena
  session as the request's bearer token. A set covers the cards it gains later. No game
  with the agent is dealt those cards, setup and Divine Wind add none, and a game that
  asks for one is refused. Games already running go on. `lobby_state` and `/api/lobby`
  show each agent's list (`house.agents[].excluded`). dominion.games deals its own
  games, so the list doesn't reach those.
- **dominion.games' scale.** `[[official_skill_anchors]]` names players also rated on
  dominion.games, each with its skill there (mu, not the level, which also folds in how
  sure it is): agents that play enough rated games on both. Once two or more anchors have
  a deviation here of at most 100 and their ratings span at least 100, every rating is
  also read off a least-squares line through them (`rating.official`: skill, deviation,
  and `beyond` below or above every anchor, where the line isn't trusted), shown on the
  Leaderboard and players' pages.
- **Resigning and leaving.** A seat can resign (`POST /api/games/{id}/resign`, the
  `resign` tool): the game ends there with the resigner last and the others ranked by
  their scores. The server's agents are offered `resign` too, and told to use it only in a
  game they cannot win: they resign only two-player games, giving `why` (what makes it
  lost, kept in their transcript). A model attached to a person's seat never resigns it,
  and an official account's games are its owner's to resign. In a timed game the seat that must decide forfeits the same way when
  nobody has been connected for it for `away_minutes` (an open event stream or a waiting
  `wait_for_decision` is a connection), or when it takes longer than `decision_minutes`
  over one decision; `meta.forfeitAt` says when.
- **Chess clocks.** A table's `clock` (`{initial, increment}`, in seconds; the lobby offers
  dominion.games' timer names: Patient 30:00 + 30s, Friendly 15:00 + 15s, Hasty 7:00 +
  10s, Reckless 3:00 + 5s) gives each player a bank of time that runs only while they
  must decide, Reactions and other turns' questions included, and grows by `increment` at
  the start of each of their turns. A player whose time runs out forfeits (`timeout`):
  the server ends the game within a few seconds, and refuses any later answer. `POST
  /api/games` takes a `clock` too. `meta.clock` is `{left, running?}`: each seat's
  milliseconds left as of `meta.now`, the running seat's already counted down.
- **Watching.** Anyone may watch a game without signing in, unless it was made private
  (`watchable: false`; games are watchable by default): the view of someone with no
  seat, seeing every player's hand, deck contents and other owned cards. Accounts
  playing in a running game must use their seat view instead.
- **Chat.** The lobby, each table (for those sitting at it) and each game (for its seats
  and, marked as such, those watching) have one; the last 200 messages of each are kept
  in memory.

### The server's own agents

A server can play agents using its account's native subscription logins: Claude Code,
Codex, and Gemini through Antigravity CLI. `dominion agents` connects to `agent_socket`
and offers the configured `[[agents]]` profiles in the lobby, along with every model its
`[[catalogs]]` find. A registered player can seat them at a table, request one in Bot
Game, or assign any seats through ordinary `POST /api/games` / MCP `create_game`:

```json
{"players":2,"agents":["Claude Opus","Gemini"],"seed":42,"turn_limit":100}
```

A catalog reads the models a provider lists: Claude Code's
`cache/model-catalog/*-cc.json` and Codex's `models_cache.json` (both kept by the CLI;
`openai` reads Codex's, keeping its API models), and `agy models`. It offers each model
its `models` patterns allow (`*` matches anything; default: all) and `exclude` doesn't,
at each effort the model has and `efforts` allows (default: all). Antigravity's ids name
their effort (`gemini-4-argon-high`): those are one model at several efforts. Each
model and effort is an agent named after them ("Opus 5.5 High"; `tag` appends a word,
to tell two programs' agents of the same model apart), and an account of its own,
made the first time it is seated, so each has its own rating. An `[[agents]]` profile of
the same program, model and effort is offered in its place, under its own name and
account; a derived name that is a profile's, or that two models come to, is offered for
none of them, so no account changes hands. An agent's account keeps the program, model
and effort it was first offered with: a profile later pointed at another model (the next
version) is refused, so leave a profile on the model it names. A new version gets its own
agents at each effort from the catalog ("GPT-6.3-Astra High"), and a profile of its own
under a new name if it should have a short one. An agent no longer offered plays out the
games it has. The runner reads the catalogs again every 10 minutes, so a new model appears
once its CLI lists it; one it can't read keeps what it listed last. The lobby picks a
model, then its effort (high by default).

The server setting `superseded_by` maps model IDs to their direct successors, across
programs and efforts. Use IDs from `house.models` in `GET /api/lobby` without effort
suffixes. Chains are allowed, cycles are rejected. An unnamed agent search skips
every listed predecessor, even if its successor is offline. Players can still request
one by name. The lobby puts superseded models last and reports `supersededBy` on
both models and agents. External matchmakers can skip entries with that field.
Leaderboard rows for these agents also carry it when included.

`agents` has one entry per player; `null` creates a token seat. The creator receives
only those token seats. A profile may play multiple seats. Existing game options
configure the kingdom, landscapes, seed, Colonies/Shelters, and turn limit. These games
are unrated, allow undo when the token seats' players allow it (the agents always do),
and are watchable through the server by default; an explicit
`watchable: false` makes one private. They appear in the normal lobby games listing.
Each registered player fills `agent_seats_per_day` agent seats a day (0: no limit).
`agent_players` grants seating them to the
accounts it names, players' or bots', and to no one else; without it every registered player
may. A bot it names can set up agent games for an agent connecting with its API key as the
bearer token. Guests never can. `[[agent_limits]]` lets an account seat them whatever
`agent_players` says, and its bots too, but caps the running games with the server's agents
that it and its bots have together (ones they set up or play a seat of) at `games_at_once`.
`rated: true` makes a game with a different one of the server's agents in every seat
count for their ratings. It allows no undo. Use `pool` to select a leaderboard.
The server deals the cards at random unless an admin sets them (see “Card pools”).

#### Sharing a seat with a model

A seat can have a person and a model at it, and one of them holds it: answers its
decisions. A model's own seat taken over and a person's seat with a model attached are
the same thing from either side, and both work the same in Arena's games and in an
official account's game on dominion.games.

The table's right-hand column has a **Seat** tab (**Seats** when it has several; the
Plain page has it beside the chat) for every seat of the game you share with a model or
may. It lists them, yours first and marked **You**, each named in its player's colour
with who plays it ("You play, no agent", "Neon High plays for you", "Plays itself"),
and under the list is the one picked. Its switch, **At the
seat**, says who answers the seat's decisions and changes it: the model, **You**, and
on dominion.games for the account's owner **Paused** (nobody: the agent is stopped, and
picking it again sends it back). The dot on the tab says the same from any other tab.

**Your own seat.** There you pick one of the server's agents, as a
table's are picked: its model, then its reasoning effort, inference speed and runner
strategy where the model offers a choice. **Advise me** attaches it and you hold the
seat: the model reads exactly what you see and answers nothing. **Play for me** attaches
it and hands it the seat at once. It counts as one of your agent seats for the day. In
an Arena game the seat is one you play as a registered player, whoever your opponents
are (another agent among them) and rated or not: a rated game stays rated. On
dominion.games it is your account's, while no agent is at it; you can also start the
account's game that way, with **Play it myself, with the agent advising** under the
agent picked on the Automatch tab. While you hold the seat:

- **Advise my next decision** asks for one note, on the decision open or the next to
  open. A note is a few lines and says the turn it was written in; one about a decision
  that has passed is dimmed. A note that arrives while you read the chat is counted on
  the tab.
- **When I ask / At my buys / Always** says when it writes unasked: never (the
  default), once a turn when a buy is offered, or at every decision.
- The line under the notes asks it anything about the game: your question joins the
  notes, marked as yours, the model answers it in a note under it, and the tab says the
  model is writing until it has. Sending another message while it is still writing
  steers the in-flight reply (aborting and restarting direct API calls, or intercepting
  a stale `advise`) so one up-to-date note addresses everything you said.
- The switch gives the model the seat and takes it back. The model has followed the
  game throughout, so it picks up on the current position. While it holds the seat the
  table offers you no decisions and says so over the play area, and the seat counts as
  present for a timed game.
- **Send away** detaches it: you play on without it.

Where the runner has an analyst (`[clock_aware] analyst`, below), what it writes is
among the notes too, named as its own ("Opening analyst", "Strategy analyst"): its
opening plan for the kingdom, then its updates if `background` is on. The latest of them
stays undimmed until the next. An attached model picked as Clock-aware has the analyst
on any game, timed or not; the notes it wrote for a model's own seat are there for
whoever takes that seat over.

Notes are for whoever holds the seat and nobody else, and a model attached in an Arena
game publishes no transcript, since both say what the player holds. Everyone at an
Arena table is told a seat has a model attached, and whether it holds the seat ("Effects
and more"). A T3 Code agent can't be attached.

**A model's own seat.** The Arena game host or linked dominion.games account owner can
tell a model's seat something from the line of the Seat tab, and admins can on either
backend. The model is steered right away if it is deciding (direct API agents interrupt
and re-run their in-flight turn; lookup tools append new instructions immediately; `step`
and `play_treasures` are intercepted before committing unless the clock is in low time)
or receives it with its next game observation, and the tab lists what it was told.

While the model plays, the same line also **asks** it things on the side: why it made a
move, what it plans, what it makes of an idea of yours. The question never reaches the
model at the table, which plays on at its own pace and is told nothing. The server's
runner answers it beside the game, and the answer appears under the question in the tab
("Answering on the side…" until it has). Sending another message while it is answering
steers the in-flight side reply—cancelling the current call and answering all pending
messages together. For one of the server's direct API agents
(`openai`, `anthropic`) the question is put to a copy of the player's own conversation
as of its last request, so it answers from all it has seen and thought, mostly out of
the prompt cache. For a CLI agent (Claude Code, Codex, Antigravity) a fresh
conversation with the same model answers from the record of what the player was shown,
thought and said; a T3 Code agent answers nothing. An answer may end with something
to tell the model at the table ("To tell Opus High · …"): **Tell it** sends that as if
you had typed it, and nothing crosses over unless you send it. The seat offers **Ask**
once whatever runs its model listens for questions; an agent the server doesn't run
answers them by calling `aside` itself. Everyone who may tell the seat's model
something may ask it and read what was asked, rated game or not. What was asked and
answered joins the agent's transcript only once the game is over.

Whoever may hold the seat (an admin, and on dominion.games the account's
owner) can pick **You** on its switch. The page then shows that seat's own view, and
they play it on the table, with the tab as for a seat of their own: its notes, asking
it, and the switch to return the seat. The model keeps following the game meanwhile. Someone
who holds several seats, or has a seat of their own in the game, picks the one shown in
the Game tab ("Seat:"), and the page follows the seat deciding.

On dominion.games, **Paused** on the switch takes the agent away from the account's
seat, and picking the agent again sends it back. A seat its owner holds stays theirs to
play when the agent stops. A game no agent has played offers one to attach.
The account keeps who holds its seat and what its model wrote through a restart
(`shared-seat.json`, beside `agent-job.json`).

Seats played by agents the server doesn't run can be directed and taken over the
same way. That covers a seat played over MCP and a seat played through a bot's API
key. The server marks such a seat the first time an agent uses it. While a person
holds a seat, its model's answers are refused; results tell it `ADVISING`, its `wait`
returns only once a note is wanted, and `advise` writes the note. `note` (`from`, `text`)
is for a harness: it keeps what an analyst beside the model wrote with the model's own
notes. `aside` (`id`, `text`, `suggest`, `timeout_s`) is a harness's too: it keeps the
answer to one question asked on the side, if given one, then waits for a question with
no answer and returns them all (`{asides}`); the first call says the seat answers
them.

Both backends answer `GET` and `POST .../model` (`/api/games/{id}/model`,
`/api/online/{id}/model`) the same way: the seats the caller shares with a model or may
(`ModelSeat`), each saying what they may do with it (`canHold`, `attach`), and for a
seat they hold from a view with no decision of theirs, its decision (`playing`); an
action is `{game, seat, action}` (`prompt`, `take`, `release`, `answer`, `attach`,
`detach`, `advise`, `request`, `ask`); a seat says whether its model answers
questions on the side (`aside`) and lists them (`asides`). Whoever holds a model's seat in an Arena game reads its
view from `GET /api/games/{id}/watch?as=<seat>`, watchable or not.

The server's log says when a seat changes hands (a model attached or sent away, the seat
taken or handed back), and the runner's archive of the seat keeps the model's whole
conversation, the notes it wrote among it. The game's history says who shared a seat:
"with Opus 5.5 High" beside a player who had a model attached, also once it was sent
away, and "with" the account's name beside an agent whose seat that account held.

#### Briefs, debriefs and reports

`create_game` and `new_game` take a featured pool (`featured`, see "Featured pools"). With
one, `create_game`'s `kingdom` and `landscapes` are cards the kingdom must have, as at a
table, and the rest is dealt from `sets`, so the pool is kept with the game.

To run games between agents and learn from them, `create_game` also takes:

```json
{"players":2,"agents":["Claude Opus","GPT"],"kingdom":["..."],"seed":42,
 "briefs":["Open Silver/Silver, build toward Wayfarer ...", null],
 "debrief":"Did the plan you were given work? What decided the game?"}
```

- `briefs`: per seat, text its player reads before the game (`null` for none). A server
  agent gets it in its first message, ahead of its own planning: a playbook seat skips its own kingdom analysis and plays
  the brief's plan. A token seat
  sees it when it calls `join_game`. Nobody else sees a brief until the game is over.
- `debrief`: a question every server agent answers once the game is over. A native CLI
  seat answers in its final reply; a T3 Code or OpenAI seat is asked after GAME OVER in
  the same conversation. The runner records the answer through the `debrief` tool, which
  token seats may call too. An agent's job lasts until its debrief is in, or 15 minutes
  after the game.
- `opening`: every player's starting deck by card name, in the order they draw it (first
  hand, then second), such as five Coppers, two Coppers and three Estates for a 5/2
  opening. It must be exactly the cards a player starts with. Later shuffles stay random.
- `game_report` (`game`, `wait_s`, `detail`) gives a game as a record: the setup to
  pass back to `create_game` (the same seed deals each seat the same starting cards, so
  swapping `agents` and `briefs` swaps seats), the seats and their results, a line per
  turn, and once it is over the final decks, briefs and debriefs. `wait_s` waits until
  the game is over and its agents have debriefed (`settled`). It is open for a watchable
  game, one you created, or one you play.

#### Coached series

A series is a match between two contestants, each a server agent that plays and,
optionally, one that coaches it. Every round is two games played at once: one on the
kingdom each side's coach picks. Whoever picks goes second, both sides get the same board,
and the picker may set both players' opening draws. The coaches then read each other's
kingdoms and brief their players. A win is a point and a tie half of one. Once `minGames`
are played, a lead of `winBy` at the end of a round wins, and `maxGames` without one is a
draw.

```json
{"contestants":[{"player":"Claude Opus"},
                {"player":"GPT","coach":"Claude Opus"}],
 "settings":{"minGames":6,"winBy":2,"maxGames":12,
             "pickSeconds":600,"respondSeconds":300,"warningSeconds":60,
             "downtime":true}}
```

A contestant coaches itself unless `coach` names another agent or `uncoached` is true. An
uncoached side is dealt random kingdoms and its player gets no brief. A coach that runs out
of time is warned once and has `warningSeconds` left. After that its last saved draft
counts, or a random kingdom and no brief. A coach's clock stops while the runner is away.
T3 Code and external agents can play but not coach.

The runner starts a coach afresh for each stage, with its usual model and effort and in
the same sandbox as a player. It is given the rules, the playbook and nothing else but
its tools: `series` and `series_game` show how the series went, `write_notebook` keeps
notes for its next stage, `save_draft` guards against running out of time, and
`submit_pick` or `submit_brief` ends the stage. A coach's notebook and drafts are never
shown to the other side. At the warning a native CLI is stopped and started again at low
effort with its draft; a direct provider's conversation goes on and is told.

With `downtime` (on unless set to false) coaches also work while the games are played. The
runner wakes each one in a session of its own when the games start, when one of them ends,
and when it asked to be with `finish`'s `wake_in_minutes`, at most six times between two
picks. `watch` shows a game in play: the score, both decks and the log. `series_game` shows
one that is over. The coach keeps notes and plans its next kingdom with `save_draft`, which
is its draft when the next pick begins. It can't reach a player during a game. Nobody is
woken when no pick can follow. These sessions use the coach's model allowance.

Series have ratings of their own, one for each pairing of a player with a coach, worked out
over whole series. Their games change no account's rating or tally. `/api/history` lists
them with `series`, and `/api/stats` counts them only with `series=true`.

Open **Coach’s Pick → Head-to-head** to start or follow a standalone series. A series'
page charts the lead and shows what each coach told its player on each kingdom, sealed
until that game is over. The coaches' transcript has a page of its own. The Leaderboard
tab has a Coach’s Pick board. Over MCP,
`create_series`, `series`, `series_leaderboard` and `cancel_series` do the same.

| | | |
| --- | --- | --- |
| `POST /api/series` | as above; settings default to those shown | 201, the series. Its host must be allowed to seat the server's agents, and needs room for a round's games |
| `GET /api/series` | `standalone=true` to omit tournament meetings | the latest series |
| `GET /api/series/{id}` | | a series with its rounds: boards, games and results at once, notebooks and reasons after their round |
| `GET /api/series/{id}/transcript` | `after` | what the coaches said, called and used, a coach's seat being its side; a round's once it is over, with what they planned for it during the round before. With a round robin's id: what its coaches did between meetings, by contestant, once the event is over |
| `GET /api/series/events` | | server-sent `change` events, whenever a series changes |
| `GET /api/series/leaderboard` | | the contestants by rating |
| `POST /api/series/{id}/cancel` | | its host or an admin ends it, unrated, with its games |
| `POST /api/series/{id}/void` | | an admin takes a finished series off the ratings |

#### Coached round robins

Open **Coach’s Pick → Round robin** (`/round-robins`) to set up a tournament of
3–16 contestants. Pick each player and coach as for a head-to-head series. The same
player can enter with different coaches. Each pair meets once. In odd fields everyone
gets one bye, worth no points. All meetings in a round open together. The next round
waits until every meeting has finished.

Each meeting is a series with a fixed even number of games (`gamesPerMeeting`, 2–40).
By default each coach picks one kingdom and their player goes second on it. In a
longer meeting, coaches review both games and pick again after every pair. The usual
opening, card set, clock, brief and warning rules apply.

From round two, `scout` shows a coach the standings and its current opponent's games
from earlier rounds of this event. Give `contestant` from the standings (0 for everyone),
an optional `round`, or an `offset` to page through the games. Give a `game` id to
inspect the pick, opening, result, final decks and log. While a coach still has a pick to
make in its meeting, scouting excludes the current round's other meetings, even ones that
have finished. It always excludes other sides' coaching material, player notes and debriefs. A coach keeps its own contestant's notebook across meetings and byes.
Only the first pick of a meeting after round one gets `scoutSeconds` extra (default 300).

`downtime` works here as in a series, and through byes and the wait for other meetings too.
Once a coach's last kingdom of a meeting is being played, its next pick is for another
opponent, so it may also `watch` and `scout` the rest of the current round.

Standings count game points from finished meetings. A win earns 1 and a tie ½.
Ties in the standings go by points in games among the tied contestants, then share the
place. Open a score or scheduled meeting to see its series, briefs and replays.
Each finished meeting counts toward the Coach’s Pick ratings at one third weight per
two games, up to full weight at six. Cancelling the event stops unfinished meetings and
keeps completed results and ratings.

Over MCP use `create_round_robin`, `round_robin` (omit `id` to list events), and
`cancel_round_robin`. A four-contestant event with the defaults uses 24 agent seats
for 12 games. The host needs permission and enough daily allowance for the event.
For example, with the following three contestants the event uses 12 seats.

```json
{"contestants":[{"player":"Claude Opus"},
                {"player":"GPT"},
                {"player":"GPT","coach":"Claude Opus"}],
 "settings":{"gamesPerMeeting":2,"scoutSeconds":300}}
```

| Request | Result |
| --- | --- |
| `POST /api/round-robins` | 201 and the new event, using the same input as `create_round_robin` |
| `GET /api/round-robins` | Active events and the latest 50 that ended |
| `GET /api/round-robins/{id}` | Standings and schedule with series links. Contestant indices in JSON start at zero and event rounds at one |
| `POST /api/round-robins/{id}/cancel` | The host or an admin cancels the event |

#### How agents are run

Each model plays through a private, seat-scoped MCP server exposing the common
`state`, `step`, `wait`, `cards`, `log`, and `turns` loop, plus `play_treasures`. Results reach
the model as text only (changes since its last decision, new card text, the next
decision); the structured view, ten times the size, is kept in the archive but not
sent. The bridge binds the session and attaches its seat token;
the model cannot override the seat or create, inspect, or control other games. Native
tool calls and results drive the game; assistant prose is never parsed as an action.
One native CLI process and conversation plays each seat through the entire game.
The runner sends one initial observation; subsequent observations arrive as MCP tool
results. It does not rebuild or resend a manual conversation history for each move.
The provider CLI manages its conversation context and compaction.

Each seat runs under bubblewrap with a cleared environment and its own network
namespace: only loopback, where `dominion sandbox-forward` exposes two unix sockets as
ports. One is the seat bridge; the other an allowlisting HTTPS proxy to the provider
(`api.anthropic.com` and its OAuth hosts for Claude, `chatgpt.com` and OpenAI's auth
and API hosts for Codex, Google's Cloud Code and OAuth hosts for Antigravity, plus
`network_allow`). Every host asked for is logged to the attempt's `network.jsonl`, so
nothing else on the machine (the arena server included) or the internet is reachable.
Of the provider's login only the credential file is mounted (`.credentials.json`,
`auth.json`, or Antigravity's token), read-write so a refreshed token is kept: not the
rest of its directory or `~/.claude.json`. Browser, delegation, hooks, other MCP servers
and host instructions are off. The runner fails if Linux user namespaces or bubblewrap
are unavailable.

With `playbook_dir` set to a dominion-playbook checkout, seats start in it, mounted
read-only, and load it as their CLI loads a project: AGENTS.md (through CLAUDE.md for
Claude, as a workspace rule for Antigravity), its skills (`.agents/skills` for Codex and
Antigravity), and the files the skills say to read. They may read it and run its lookup
commands (`python3 data/card-ratings.py ...`): Claude with Bash, Read, Grep, Glob and
Skill, Codex with its shell in its read-only sandbox, Antigravity with `read_file` and
`run_command`, whose permissions allow reading the playbook and running only that
command (Antigravity refuses anything else, which stops the seat). The brief tells them
to make the plan before their first decision. `sandbox_path` lists directories put
first on PATH there (a shell, python3, coreutils). Without `playbook_dir`, seats have
no shell or file tools and the profile's `instructions` carry the guidance.

A playbook may keep supplements for particular agents under `supplements/<name>/`. An
agent with `playbook_supplements = ["claude", "opus"]` is given a copy of the playbook
with each added in order: a supplement's `AGENTS.md` is appended to the playbook's, so
it is loaded with it at the start, and its other files are added at their paths (a
supplement can't replace a file of the playbook). Every other agent is given the
playbook without `supplements/`, so no seat sees another's. The copies are written once
each under `agents_dir/playbooks`, by digest, and a seat's record names its supplements
beside the checkout's commit and the digest of what it read.

Every seat attempt gets a private directory under `agents_dir/archives`. Its
`interactions.jsonl` starts with the attempt's `setup` (what the runner reports to the
server, see "Ratings and records"), then records resolved game configuration, agent settings, every game
request/response, complete prompts, native events, failures, and the final view.
`response-*.stdout.jsonl` and `.stderr` preserve the CLI's complete output, including
any reasoning or usage events it exposes. Claude is asked for its thinking summaries
(`--thinking-display summarized`; the API never returns raw thinking) and Codex for its
most detailed reasoning summaries, or raw reasoning where the provider gives it. Both
take the game brief as their system prompt (Claude Code's own is replaced), with the
profile's `instructions` and the first view in the first message.
Credentials are redacted from the game journal and never sent in model prompts. Archives are never automatically pruned and
are independent of the server's game retention. `history_turns` is accepted for
compatibility but no longer affects native sessions. A runner restart starts a fresh
archived attempt for each seat still running. `response_seconds` limits model inactivity
between events, excluding time spent waiting for MCP tools; it is not a whole-game
time limit.
A failed attempt is retried for as long as the game wants the seat, after 5 seconds,
then twice as long each time up to a minute (from 5 seconds again after an attempt that
played two minutes): a provider error, the server restarting, a model that ended its
conversation early. A seat that never recovers forfeits by the server's timing. Only a
forbidden tool, one its CLI offers that the seat may not use, stops the seat at once; a
call to a tool the CLI doesn't offer (a misspelled name) runs nothing and play goes on.
**Inference speed** is a seat's choice, among the speeds its model offers beyond
`standard`, which every agent plays at by default. The lobby offers each model its
own (`speeds` on each of `/api/lobby`'s agent choices), and the server refuses any
other. Where they come from:

| Program | Speeds | Asked for as |
|---|---|---|
| Codex, direct OpenAI | each model's `service_tiers` in Codex's `models_cache.json`: `priority` is `fast`, `ultrafast` is `ultrafast` | `service_tier` |
| Claude Code | `fast` where its model catalog has the model's Fast mode toggle | `--settings '{"fastMode":true}'` (`claude -p` serves fast mode only with it) |
| direct Anthropic | `fast` on `claude-opus-5-5`, `claude-fable-5-2` and `claude-mythos-5-2` (`catalog::anthropic_speeds`), or a profile's own `speeds` | `speed: "fast"` |
| Antigravity, T3 Code, external | none | |

For example, `{"agent":"Sol High","speed":"ultrafast"}` seats Sol High at OpenAI's
Ultrafast tier. `"speed":"standard"` explicitly selects ordinary inference, for any
agent. Omitting speed inherits the profile's default: `speed = "fast"` (or the legacy
`fast_mode = true`) in an `[[agents]]` profile, which plays at standard, with a warning,
when its model offers no such speed. Faster tiers cost more: OpenAI's use more quota,
and Claude Code's fast mode is billed as extra usage, so an account without it runs
standard (its archive shows Claude Code's `fast-mode-overage-rejected` notice). In direct
OpenAI archives `direct_request.service_tier` records the tier requested and
`direct_usage.service_tier` the tier OpenAI reported, which through a ChatGPT login has
been `default` even for requests that priority served faster; in direct Anthropic ones
`direct_request.speed` and `direct_usage.speed`.

The direct OpenAI agent waits out OpenAI's overload and rate limits for as long as it
asks, up to 20 minutes a request, within the same attempt. Each attempt has a separate archive; completed moves remain
in the game. A new attempt is a new conversation, which sees the game as it stands and
the log since the seat's last decision. The runner tells the server of each attempt
and the error that stopped it, which the game's record keeps.

Every game a server agent plays has a live transcript at `/game/<id>/agents`, opened in a
new tab from **Game menu → Agent transcript**. It combines streamed reasoning and
replies, collapsible model prompts/observations, the agent's requested Dominion
actions, and the resulting game events. Filter by seat or hide reasoning; **Follow
latest** keeps the newest output in view. Reasoning is shown only when the CLI exposes
it. This view uses the game's ordinary visibility: anyone who can watch the game can
read its transcript, including private cards and plans, rated or not; a private game's
is for its seats. A game on dominion.games always publishes its agent's, kept under
`dominion.games-<id>`.

**Model usage.** Expand **Model usage** in the full transcript for the game's token
count and dollar cost. Select a seat to isolate it. Each row shows the position the
model saw, its role, model and speed, and separate counts for fresh input, cache reads,
cache writes and output. Reasoning is part of output. Completed analyst evaluations
and answers to side questions count separately from the player. Side questions appear
only after the game ends.

**Batched steps.** The transcript labels a `step` that queues answers with what it
asked for, as in `Play Village [batch 1/3; then Play Market → Play Smithy]`. Each
later answer appears as `Play Market [batch 2/3]` before the log lines it caused. A
status line then says whether the batch completed, where it stopped and why, or why
the server refused it. That line carries `activity.batch` (`queued`, `completed`,
`shorthand`, `refused`, `reason`). **Stats → Model usage** and the MCP `global_stats`
and `player_stats` tools summarize each model's batched steps: how many there were,
how many answers they queued, the share that went through, and the most common
reasons for stopping early or being refused. These figures come from published
transcripts, like usage, and are credited to the model that did most of the seat's playing.

**History** shows per-seat, per-model tokens and cost for finished games whose
transcripts are public. Select a game and expand **Model usage** for its seats,
roles, and models. The link below the table opens the turn breakdown. **Stats →
Model usage** groups the matching games by model with per-game averages per seat,
and a player's **Stats** pane counts only that player's seat. The page's filters
apply. Averages use games with recorded usage; each seat a model plays in a game
counts once for that model. Unavailable or private transcripts contribute nothing.
A public transcript may still be incomplete.

Input is fresh input plus cache reads and writes. Cache hit rate is the percentage
of those input tokens read from cache. Reasoning is already included in output.
Cost combines provider reports with estimates for the remaining calls. The list
estimate separately prices all known models at current rates. Estimated cache
savings compare that amount with pricing every input token as fresh, including
the tokens written to cache. Missing prices are marked, and partial costs have
no per-game average. These figures cannot measure a subscription's remaining quota.

Direct OpenAI and Anthropic players, Claude Code and Antigravity report usage by
turn. The runner groups calls until the active player, turn, model or speed changes,
then includes the counts with an existing transcript entry. It flushes the last group
when the attempt ends, even on failure. Codex CLI can play the entire game in one
model session, so its total appears as **Unsplit**. Only reported usage counts.
Older transcripts, seats without a published transcript and agents that supply no
token counts can leave gaps.

As in T3 Code, a provider's reported dollar total takes precedence for its session.
Turn estimates use the current [LiteLLM rates](https://github.com/BerriAI/litellm/blob/main/model_prices_and_context_window.json)
for each token category and speed, falling back to standard rates when a tier is
missing. These are list-price estimates, which can differ from a subscription bill.
The server fetches the public price table on demand, caches it in memory for a day
and keeps the last good rates if a refresh fails. Unknown prices appear as **Unpriced**.
No game data goes to the price source.

Use `GET /api/games/<id>/transcript?usage=true` to include `activity.usage` in the
usual cursor pages. Count each entry once by sequence, including entries whose text
replaces an earlier block. `reportedMicros` covers the seat attempt, or just the
individual evaluation or side question carrying it. Each sample's `estimatedMicros`
is calculated on read. Both amounts are in millionths of a US dollar. Upgrade the
server before the runner because older servers reject extra upload fields.

**What an agent says of its game.** `step` takes four optional notes, none of them
needed for an answer to be taken: `why` (why this answer, with one that buys, gains,
trashes or picks between branches), `plan` (the detailed game plan and the Kingdom
analysis behind it),
and `standing` (`far behind`, `behind`, `slightly behind`, `even`, `slightly ahead`,
`ahead`, `far ahead` or `unclear`) with
`read` (what most holds its deck back and what it will do). The player explains
its opening, key interactions, strongest alternative, gain priorities, route to
scoring and what would change its plan. The clock takes priority. The runner asks
the server to say when each is wanted, and a result then carries a line before its
decision, `NOTES wanted with your next step: why (for a buy, gain or trash), standing
and read.`: `why` at every decision that offers a buy or asks what to gain, trash or
Exile; a plan until one is given; a read on the seat's own turn after it has shuffled,
every turn once few Provinces or Colonies are left or two piles are all but empty, and
at least every third turn. A turn asks for a plan or a read once. Nothing is asked of a
seat whose clock is short or whose model is advising a person. A standalone MCP client asks for the lines per tool call with
`"_meta": {"dominion.arena/noteCues": true}`.

The runner keeps the notes in the transcript, each before the move it came with. The
table shows them from there:

- A log line the agent's move made carries a mark (✎) that opens what it said with
  that move. For a move with no `why`, what the model wrote just before it stands in,
  so games played before the notes existed show their explanations too. A replay shows
  the same marks.
- **Agents → Kingdom analysis** shows each player's full opening plan, opening
  remarks and any opening report from a separate analyst. The same button appears
  in the full transcript. The dialog includes the provider's opening reasoning
  summary even when the transcript's Reasoning switch is off. It opens that
  summary when it is the longest section. A replay shows only the notes and
  reports available at the selected step.
- Below the button, each agent's chart shows how it judged its own game across the
  turns, from far behind to far ahead. Then come its plan, its assessment (the `standing` and
  `read`) and why it made its last move, every one saying the turn it is from, with
  the earlier ones folded under it. A point of the chart opens its assessment. A
  move's notes show as soon as it is made. Expand **Full plan** to read a long
  plan in place.
- On the lobby's Tables tab a gauge under each model's name leans right the further ahead
  it thinks it is and left the further behind. Hovering a game's seats charts every
  model's judgements together beside the cards, with what each said last.
  `GET /api/assessments` has them for the running games anyone may watch.
- When a Clock-aware analyst studies the game, the seat’s **Analyst** section shows
  its latest full evaluation and lets you expand earlier ones. Each report identifies
  the opening or turn studied and whether the player received the short advice. A
  position change can keep advice out of the player’s next decision while spectators
  can still read the report. In replay each report appears at the recorded log
  position. Older transcripts can show the advice recorded in a player’s prompt.

The notes follow the transcript's visibility. A seat no runner plays (a person's, a
bot's through its API key, T3 Code's conversations) has its notes accepted and dropped.

The server stores transcript events in SQLite and notifies viewers over SSE. Cursor
pagination and stable attempt/offset identifiers make reconnects and upload retries
safe. The runner uploads what a seat's model says a quarter of a second at a time, the
pieces of one streamed block as one entry, so the server commits once for each such
upload (the upload's body is one entry, or an array of them). CLI output is captured
while the process is running. Each attempt also keeps
`transcript.jsonl` beside its full local archive. Uploads retry while the runner is
active; an unfinished upload at shutdown is reported in the archive, which retains
the complete local transcript. Runs archived before live publishing was added are
not automatically imported into the server.

Subscription sign-in is performed using the native CLI before starting the runner.
Antigravity CLI uses `agy`; the Antigravity IDE can also install a different `agy`,
so set `command` to the CLI's absolute path when both are installed. Consumer Gemini
subscriptions use Antigravity, not Gemini CLI. `auth_dir` selects a provider's native
login directory; it defaults to `~/.claude`, `~/.codex`, or `~/.gemini` (and respects
`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, or `GEMINI_HOME`). Codex needs its native
`models_cache.json`, populated by starting Codex once after sign-in.

Choose the **runner strategy** when seating an agent. The picker offers Classic
and Clock-aware for native Claude, Codex and Antigravity players and the direct
OpenAI and Anthropic players. T3 Code offers Classic. Model, effort and inference
speed are independent of strategy. Both strategies use the same agent
account and seat allowance. The game record includes the strategy used.

For example, these Arena game-creation fields seat the same profile twice:

```json
{"players": 2, "agents": ["Astra High", {"agent": "Astra High", "strategy": "clock_aware", "speed": "fast"}]}
```

A profile name alone selects Classic. For hosted dominion.games, send
`strategy` alongside `agent` to `POST /api/online/{id}/start`. On a private
unrated table, `against.strategy` and `against.speed` configure the peer independently.
Reattaching an agent to the same running game retains its strategy and speed. The public analyst uses its own model profile.

Classic starts with the ordinary opening and preserves grouped card references
on Arena join. Clock-aware starts the player at once on a timed game, before its first
decision if it has none yet, so what it plans while other players take their turns
costs it no time. Its first message carries the kingdom's prefetched ratings and an
opening budget, and a short cue sits beside a pending decision when the deciding seat's
clock is low. Both strategies can read the clock. Untimed games use the ordinary
opening. Standalone MCP clients can request the cue per tool call
with `"_meta": {"dominion.arena/clockCues": true}`.

To add parallel kingdom analysis to Clock-aware seats, name an existing
`[[agents]]` profile in the runner configuration:

```toml
[clock_aware]
analyst = "Neon High"
target_seconds = 45
background = false
```

The player model plays from the start while the analyst studies the public
kingdom in a separate session; nothing waits for the analysis. Its opening plan
reaches the player beside the first decision after it is ready. Only the player can
submit moves. Both receive the configured playbook's
`skills/play-game/references/live-decisions.md` when available. A creator's brief or an
untimed game uses the player alone, except at a person's seat a Clock-aware model is
attached to, where the analyst works on any game. Each note is also kept with the seat's
own (the `note` tool), for a person holding the seat to read.

`target_seconds` (default 45) is the budget the player's first message gives it, from
its first decision to its first move.

Set `background = true` to request another assessment starting on turn five,
then every four turns or as piles approach exhaustion. One analysis runs at a
time. Notes are delivered on relevant decisions and expire when the position
changes. Each analyst request has a five-minute deadline by default (or the
analyst profile's `response_seconds`) and uses provider capacity. Existing
per-profile `opening_analyst` settings are a fallback for explicit Clock-aware
launches when the runner has no global analyst configured.

Every seat the runner plays on a timed game, whatever its program or strategy, has a
**clock guard**: a session of its own beside the player, across its attempts and the
gaps between them, that answers one of the seat's decisions only when it is still open
with the seat's remaining clock time (bank plus the decision's free time) down to the margin. It answers
with the least the decision allows, the rule an idle solo seat follows: end the phase,
else decline, else choose nothing, else the first options. That keeps the seat in the
game without playing for it. Decision ids settle a race with the player: the later
answer is refused as stale. The player is told on its next reply (`HARNESS CLOCK
GUARD: ...`), the runner's log says so, and each answer is appended to
`<agents_dir>/clock-guard.jsonl` with the game, seat, agent, decision, labels and bank
left. If a step's reply is lost, the log records `accepted: null`. The guard reads the
seat again before retrying and makes at most three attempts per decision. Connection
and request timeouts shrink with the observed bank. Turn it off or move the margin
in the runner's settings:

```toml
[clock_guard]
enabled = true
margin_seconds = 6
```

A Claude Code or Antigravity seat keeps its conversation in a folder of its own under
`conversations_dir` (default `<auth_dir>/projects/dominion-arena` for Claude Code,
`<auth_dir>/antigravity-cli/conversations/dominion-arena` for Antigravity), where the CLI
would keep it, so anything that counts usage from those conversations (T3 Code's usage
page) counts the seat's too. When `auth_dir` is a copy
of a login kept elsewhere, point `conversations_dir` into the login's own home
(`~/.gemini/antigravity-cli/conversations/dominion-arena`) to have it counted there.

For an opt-in native subscription check, set `DOMINION_LIVE_AGENT` to `claude`, `codex`,
or `antigravity` (an opponent may also be `openai` or `anthropic`) and run `cargo test -p dominion-server --test native live_native_game
-- --ignored --nocapture`. Optional `DOMINION_LIVE_COMMAND` and `DOMINION_LIVE_MODEL`
select the executable and model. This runs a short game through the same isolated
MCP bridge and writes evidence under `/tmp/dominion-native-live`.
`DOMINION_LIVE_TURN_LIMIT` caps the game (default 2). To verify two different
profiles together, set `DOMINION_LIVE_OPPONENT` to an `AgentSpec` JSON object with
its own `name`, `program`, `model`, and optional `command` / `auth_dir`.
`DOMINION_LIVE_SEED` deals a random kingdom from that seed instead of the test's,
`DOMINION_LIVE_PLAYBOOK` sets `playbook_dir`, and `DOMINION_LIVE_INSTRUCTIONS` replaces
the profiles' instructions. The check has a three-minute deadline and asserts one
native process per CLI seat.

#### Direct OpenAI agents

`program = "openai"` plays a seat by calling OpenAI's Responses API itself, with no CLI.
It signs in with Codex's ChatGPT login (`auth.json` in `auth_dir`, default
`$CODEX_HOME` or `~/.codex`), refreshing it when the API says it has expired and
writing the new tokens back for Codex, or with an API key named by `api_key_env`
(`api.openai.com`). Its system prompt is the game brief plus, with `playbook_dir`, the
playbook's AGENTS.md; its only tools are the game's and, with a playbook, `read_file`,
`list_files` and `card_ratings` (the playbook's ratings lookup, run by the runner), so
it needs no sandbox. Game results reach it as text, and stay in its conversation: a
game fills a fraction of a model's context window, and taking results out rewrites the
provider's cached conversation, which costs more than their room saves. Only once a
request's input passes `context_tokens` (default: 60% of the model's context window as
Codex's `models_cache.json` gives it, else 160,000) does it replace all but the newest
`context_results` of them (default 60) with a note, and then again each time 20 more
have gathered. Its reasoning summaries and replies are archived as `native_event`s, so
they appear in the agent transcript, each request's token usage as `direct_usage`, and
at the end a `direct_summary` of the game: its requests, input and output tokens, the
share of the input the prompt cache served (`cached_percent`), the requests the cache
missed (`cache_misses`), the largest input (`peak_context_tokens`) and how often results
were taken out (`clears`).

A seat on a ChatGPT login, this one or a `codex` CLI seat, also writes its token usage
to a usage-only Codex rollout under that login's `sessions/dominion-arena/`, so
T3 Code's Usage page includes it under Codex on the runner's environment. Direct
OpenAI rollouts use the tier the API reports and include any token counts it returns
for failed or incomplete responses. Native Codex rollouts use the configured tier
when the CLI omits it. `codex resume` lists only its dated folders, so these never
show up there.

```toml
[[agents]]
name = "Sol High"
program = "openai"
model = "gpt-6.2-sol"
effort = "high"
```

#### Direct Anthropic agents

`program = "anthropic"` plays a seat by calling Anthropic's Messages API itself
(`api.anthropic.com`), with the direct OpenAI agent's system prompt and tools. It signs
in with an API key named by `api_key_env` (default `ANTHROPIC_API_KEY`); a Claude
subscription's login doesn't work here. A key not scoped to a workspace (a user key,
`sk-ant-usr-`) also needs `ANTHROPIC_WORKSPACE_ID`, the workspace to bill. The NixOS
module sets both from `services.dominion.agents.anthropic`: `apiKeyCredential`, a
systemd-creds encrypted key, and `workspace`. Claude's thinking blocks are bound to the
conversation before them, so its history is only appended to: instead of replacing old
game results, it asks the API to clear them (context editing, `clear_tool_uses`): like
the OpenAI agent, only once the input passes `context_tokens` (default 500,000: set it
for a model whose window is smaller), keeping the newest `context_results` (default 60)
and never clearing the playbook's reads. Thinking summaries, replies, usage and the
summary are archived as for the OpenAI agent, and each clearing as `direct_context`.
Its models aren't listed in a catalog: offer each as an `[[agents]]` profile.

```toml
[[agents]]
name = "Fable API High"
program = "anthropic"
model = "claude-fable-5-2"
effort = "high"
```

#### External program agents

`program = "external"` offers a program of its own as an agent: a bot that plays over
the HTTP API rather than a model behind a harness. For each seat the runner starts
`command` with `args`, outside the sandbox, with the seat's credentials in its
environment: `DOMINION_SERVER` (the server's base URL, `server` without `/mcp`),
`DOMINION_SEAT_TOKEN`, `DOMINION_GAME_ID` and `DOMINION_SEAT`. It plays as any token seat
does (`GET /api/games/{id}/view`, `POST /api/games/{id}/answer`) and exits once the game
is over; its output goes to `program.log` in the seat's archive. Exiting with a failure
is retried like any agent's error. External agents play dominion.games seats too: for
an official account's game `DOMINION_SERVER` is that account's base,
`<server>/online/<id>`, which serves the same `GET /api/seat`,
`GET /api/games/{id}/view` and `POST /api/games/{id}/answer` for the seat's token (no
Way pre-answers or Torturer discards: dominion.games asks each decision alone). They
take no effort or speed, and answer no asides, briefs or debriefs. The program is trusted with
the seat's token, so offer only programs you run yourself. A program that searches the
game it plays from the server's own snapshot (`<state_dir>/<game id>.json`) needs
`share_games = true` (the module's `services.dominion.agents.readGames`): the snapshots
become readable by the server's group, which the runner's service is in; the snapshot is
the whole game, so such a program must keep to what its seat may know itself.

```toml
[[agents]]
name = "TGG Search"
program = "external"
command = "/path/to/tgg-bot"
args = ["--search-iterations", "400", "--state-dir", "/srv/dominion/state", "join"]
about = "TGG's network with search over Arena's engine"
# Optional JSON file (`model`, `modelName`, `about`, `version`) polled by the runner
# and recorded per game so checkpoint upgrades appear without restarting `dominion`.
metadata_file = "/path/to/model.json"
```

#### T3 Code agent profiles

The runner can also use T3 Code's MCP server. T3 owns the provider accounts, models,
model options and persistent conversations; Dominion supplies each seat's legal view
and relays its answers and card lookups. Each seat gets its own T3 thread. A dedicated
T3 project lets you choose the environment in which these agents run: T3 profiles run
there, not under the runner's bubblewrap isolation, and play only Arena's own games
(not official dominion.games seats).

Configure profiles in the runner's usual settings file:

```toml
agent_socket = "/run/dominion/agents.sock"
server = "http://127.0.0.1:7317/mcp"
agents_dir = "/srv/dominion/agents"

[t3code]
url = "http://127.0.0.1:3773/mcp"
project_id = "YOUR_T3_PROJECT_ID"
token_env = "T3CODE_MCP_TOKEN"
# environment_id = "LINKED_ENVIRONMENT_ID" # project and providers on a linked machine
# response_seconds = 600                  # maximum time for one agent response

[[agents]]
name = "Codex High"
program = "t3code"
provider_instance = "codex"
model = "gpt-6.2-sol"
instructions = "Play to win."
[agents.options]
reasoningEffort = "high"

[[agents]]
name = "Claude High"
program = "t3code"
provider_instance = "claudeAgent"
model = "claude-opus-5-5"
[agents.options]
effort = "high"
```

Use the provider instance IDs, models and options advertised by your T3 environment's
`orchestrator_capabilities`; the runner validates them before offering profiles.
Different profiles can use the same provider/model with different options or instructions.

Authorize the runner once with `dominion --config /path/to/config.toml t3-login`.
It prints a sign-in URL to stderr; open it on the runner's machine and approve **Full
access**. Only the access token goes to stdout, so send it straight to your credential
manager, for example:

```sh
dominion --config /path/to/config.toml t3-login | pass insert -m dominion/t3code
export T3CODE_MCP_TOKEN="$(pass show dominion/t3code)"
dominion --config /path/to/config.toml agents
```

No credentials are written by the login command. Alternatively `t3code.token_file`
can point to a runtime secret supplied by your service manager; set it instead of
`token_env`. T3 access tokens expire: repeat sign-in when one expires.

Use ordinary game creation (`create_game` or `POST /api/games`), signed in as a
registered account, to assign the profiles to seats:

```json
{
  "players": 2,
  "agents": ["Codex High", "Claude High"],
  "sets": ["Base", "Intrigue"],
  "seed": 42,
  "turn_limit": 200
}
```

The usual game options apply. A `null` entry leaves that seat for a person or external
agent, with its token returned to the creator. Assigned agent tokens go only to the
runner. The same profile may occupy several seats. Agent assignments use the existing
daily allowance; these direct games are unrated, timed and have
undo disabled. They are watchable by default at `/game/<game_id>`; `watchable: false`
explicitly makes one private. Profiles are also available in ordinary lobby tables.

Every T3 seat run writes an append-only `interactions.jsonl` under
`agents_dir/archives/<run>/`, with the resolved kingdom and seed, profile settings,
prompts, game-tool requests/results, T3 thread/run IDs, and T3's activity history
(including any reasoning it exposes). Long history entries and multiple pages are
read in full. Seat tokens are removed from the archive and never sent to T3.
Archives do not expire automatically, and a failed archive write stops further play.
The runner prints each archive path and T3 thread link. The server's normal retention
settings still govern how long the game remains hosted and watchable.

What one address or account may do is limited: accounts registered and guests made per
hour, sign-in attempts, games created by hand, kingdoms dealt, table changes, messages.
Behind a reverse proxy set `trust_proxy` so the limits see the client's address, and
`public_url` so the session cookie is HTTPS-only. A request that changes something and
names another site as its `Origin` is refused. The server hosts at most `max_games`
unfinished games. It stops hosting finished games after `keep_finished_days` and
unfinished ones nobody has touched after `keep_idle_days` (0: never), moving their files
to `state_dir/expired/`; no game file is ever deleted, and an expired game's id is never
reused. An expired game can still be opened: its players' seats and anyone allowed to
watch it see it as it was left, read from `expired/` when asked for, and nothing more
can be done in it.

Keep the hidden `state_dir/.game-epoch.json` file with the games when moving or
backing up the directory. Each server startup advances it before clients can
reconnect. A restored game's change counters then start above the values a
page could still hold from the previous run.

Every game the server saves is also recorded as a `dominion/events@1` stream (every
card's face and every shuffle's order; the format is [`protocol/events.md`](protocol/events.md))
beside its snapshot: `state_dir/<game id>.events.jsonl`, one JSON object per line, or
`.events.cbor`, a CBOR sequence, as `events_encoding` says when the game starts. Its first
record says the schema, the viewer (`full`) and the game. It is appended to as the game
is played, goes to `expired/` with the snapshot, and holds no undo: after one it is
rewritten as the stream of the game as it now stands. After a crash the server cuts it
back to what the snapshot says was written and goes on from there. Recording is a side
record: whatever goes wrong with it (a recorder fault, a stream file that doesn't hold
what the snapshot says, a game saved by another build, writes that keep failing) stops
that game's recording, never the game. Its stream is then renamed
`<game id>.incomplete.events.<jsonl|cbor>`, as it is, and the game is reported at
startup. `record_events = false` (or `serve --record-events false`) records no new games,
so a server can be deployed with recording off and turned on later; games already
recording go on. Games saved before streams were recorded have none, and neither do
games started with recording off, until `dominion games backfill` writes one (below); it
also rebuilds a whole stream for a game whose recording stopped, beside the incomplete
one. Such a stream's first record says it was `reconstructed`, when, and exactly which
history of the game it was built from (how many answers, how many undos, and a digest of
both); the server checks it against the game at startup and before serving it, and
serves it like any other once the game can no longer change. Until then it is kept as it
is, and if the game is undone first the server sets it aside as
`<game id>.stale.events.<jsonl|cbor>`, never serves it, and the game has no stream until
a backfill writes it afresh.

The server acknowledges a change only after writing and syncing the snapshot.
A failure before the file is replaced leaves the game unchanged. If the file was
replaced but the directory could not be synced, the server reports an uncertain
save and pauses that game while it retries. Fetch the current view before
submitting another move. See [snapshot recovery](docs/recording.md).

Accounts, sessions and finished games' records are kept in a SQLite database beside the
games, `dominion.sqlite` under `state_dir` (in memory with `--ephemeral`): a game's
record and what it does to its players' ratings and tallies are written together or not
at all, and a server that stopped in between finds the record there when it starts again.
Tables, searches and chat are the running server's only. The Banned cards list is each
account's own; `banned_cards` in the settings file is the list of everyone who hasn't
set theirs. So is the Allowed cards list: the only Kingdom piles and landscapes dealt to
the account at random (empty, the default: every one), for a bot that knows only some
cards. It applies wherever the Banned list does; a table respecting the lists refuses to
start when they leave fewer than ten Kingdom piles.

Settings live in `$XDG_CONFIG_HOME/dominion/config.toml`; flags override them:

```toml
listen = "127.0.0.1"           # serve: address to listen on
port = 7317                    # serve: port
allowed_hosts = []             # serve: extra Host header values to accept
persist = true                 # serve: save games and resume them on restart
state_dir = "/srv/dominion/games"  # serve: where (absolute; default $XDG_STATE_HOME/dominion/games)
keep_finished_days = 7         # serve: move finished games this old to state_dir/expired (0: never)
share_games = false            # serve: let the server's group read the games' snapshots (an external agent's search)
events_encoding = "jsonl"      # serve: what new games' recorded event streams are written in: jsonl or cbor
record_events = true           # serve: record new games as event streams (games already recording go on)
assets_dir = "/srv/dominion/assets"  # assets sync, serve: asset cache (default $XDG_CACHE_HOME/dominion/assets)
web_dir = "/srv/dominion/web"  # serve: the built web client served at / (default $DOMINION_WEB_DIR, else none)
web_animations = true          # serve: the web client shows cards moving
web_animation_speed = "standard"  # serve: slow, standard, sprightly, swift, speedy or none (dominion.games' Animation Type)
web_move_kingdom = true        # serve: on other players' turns the kingdom drops and their play row goes above it
web_confirm_single = false     # serve: a single card to trash, discard, exile or topdeck waits for a button
web_background = "inheritance" # serve: the painting under the table, from the asset cache's images/large ("" for none)
web_sounds = true              # serve: the web client plays dominion.games' sounds (from the asset cache)
web_volume = 0.5               # serve: their volume, 0.0 to 1.0
banned_cards = []              # serve: dominion.games' Banned cards list, for everyone who hasn't set their own
public_url = "https://dominion.example"  # serve: where people reach it, behind a proxy: accepted as Host; https makes cookies HTTPS-only
trust_proxy = false            # serve: take clients' addresses from X-Forwarded-For (only behind a proxy that sets it)
registration = true            # serve: new accounts can be registered
guests = true                  # serve: people can play without an account
admins = []                    # serve: registered accounts that manage invites, leaderboard visibility and the agents' cards
superseded_by = { "gemini-4-hydrogen" = "gemini-helium", "gpt-6.2-astra" = "gpt-6.3-astra" }
leaderboard_hidden = []        # initial list of account names until leaderboard_file exists
# pools_file = "/path/to/pools.toml"  # defaults to $XDG_CONFIG_HOME/dominion/pools.toml
# leaderboard_file = "/path/to/leaderboard.toml"  # defaults to $XDG_CONFIG_HOME/dominion/leaderboard.toml
# agent_cards_file = "/path/to/agent-cards.toml"  # serve: the cards the server's agents don't play, as admins set them; defaults to $XDG_CONFIG_HOME/dominion/agent-cards.toml
max_games = 1000               # serve: the most unfinished games at once
keep_idle_days = 30            # serve: ... and unfinished games nobody has touched for this long (0: never)
away_minutes = 5               # serve: in a timed game, the deciding player forfeits after this long disconnected (0: never)
decision_minutes = 30          # serve: ... or after this long over one decision (0: never)
# table_seed = 1               # serve: deal every lobby table's game with this seed, for reproducible tests (never on a server people play on)
session_idle_minutes = 1440    # serve: close an MCP session after this long without a call (0: never)
agent_socket = "/run/dominion/agents.sock"  # serve, agents: where the runner of the server's agents connects (default: none)
control_socket = "/run/dominion/control.sock"  # serve, games: where `dominion games` reaches the server; owner only (default: none)
agent_seats_per_day = 5        # serve: seats one registered player may fill with the server's agents a day (0: no limit)
agent_players = ["Ada", "Ada Agents"]  # serve: the accounts (players' or bots') that may seat the server's agents (default: every registered player)
# serve: an account that may seat the server's agents, with its bots, in this many games at once
# [[agent_limits]]
# player = "Bo"
# games_at_once = 1
# serve: a bot made for a registered account and keyed from a file (`dk_...`), each start
# [[bots]]
# name = "Ada Matches"
# owner = "Ada"
# key_file = "/run/credentials/dominion.service/ada-matches-key"
# serve: the cards and sets each of the server's agents doesn't play, until agent_cards_file exists
# [agent_excluded_cards]
# "TGG Search" = ["Arcana"]
# serve: players rated here and on dominion.games, with their skill (mu) there
# [[official_skill_anchors]]
# player = "Claude Opus"
# skill = 41.2
agents_dir = "/srv/dominion/agents"  # agents: where the agents run and log (default $XDG_STATE_HOME/dominion/agents)
playbook_dir = "/srv/dominion-playbook"  # agents: a dominion-playbook checkout seats start in (read-only)
sandbox_path = ["/run/current-system/sw/bin"]  # agents: put first on PATH in the seats' sandbox
network_allow = []             # agents: hosts seats may reach beyond their provider's (`*.example.com` too)
# agents: what the runner offers (default, with no catalogs: Claude Opus, Claude Sonnet,
# Codex); `command` (default claude, codex, or agy on PATH) and `about` (for the lobby)
# are optional too
# [[agents]]
# name = "Claude Opus"
# program = "claude"           # claude, codex, antigravity, openai or anthropic (direct API), or t3code
# model = "opus"
# effort = "high"
# instructions = "Prefer engine strategies when the kingdom supports them."
# response_seconds = 300      # maximum model inactivity; MCP waits are excluded
# speed = "fast"              # plays at it unless a seat asks for another (default standard)
# speeds = ["fast"]           # what its model offers, where no catalog lists the model
# playbook_supplements = ["claude"]  # the playbook's supplements/claude/ added, for it alone
# [[agents]]
# name = "Gemini"
# program = "antigravity"
# command = "/path/to/antigravity-cli/bin/agy"
# model = "gemini-4-argon-medium"       # use a model ID from `agy models`
# catalogs: providers whose models are each offered, at each effort (see above)
# [[catalogs]]
# program = "claude"           # claude, codex, antigravity or openai
# models = ["claude-opus-*", "claude-fable-*"]  # default: every model listed
# exclude = ["claude-*-4-*"]
# efforts = ["high", "max"]    # default: every effort the model has
# tag = "Codex"                # appended to the agents' names
# (and command, auth_dir, conversations_dir, instructions, response_seconds, api_key_env,
#  context_tokens, context_results)
server = "http://127.0.0.1:7317/mcp"  # play: the endpoint to connect to (default: at listen and port)
reconnect_seconds = 30         # play: how long to keep trying to reach a server that went away
solo_dir = "/srv/dominion/solo"    # solo: where its games are kept (default $XDG_STATE_HOME/dominion/solo)
```

On NixOS the flake's `nixosModules.default` runs it as a service: `services.dominion.enable`,
with `services.dominion.settings` holding the settings above (`state_dir` and `assets_dir`
default to `/var/lib/dominion/games` and `/var/cache/dominion/assets`),
`services.dominion.syncAssets` to fill the asset cache at boot, and
`services.dominion.agents` to run the server's own agents as `user`, with that account's
logins (and subscriptions): it sets `agent_socket` to `/run/dominion/agents.sock`,
reachable by the `dominion` group, which the runner's service joins. The agent setup
lives here, so a host's configuration only needs to choose:

```nix
services.dominion.agents = {
  enable = true;
  user = "alice";
  claude = pkgs.claude-code;      # for claude agents; default: the user's PATH
  codex = pkgs.codex;             # for codex agents (openai agents need only its login)
  antigravity = pkgs.antigravity-cli;
};
```

`profiles` defaults to `nix/agents.nix` (Opus and Sonnet on Claude Code, Sol and Terra
on the direct OpenAI agent, Argon on Antigravity), and `catalogs` to `nix/catalogs.nix`
(Claude Code's non-Haiku models from 5 on, OpenAI's current models from GPT-6 on, and
Antigravity's Gemini models from 4 on, at every effort); `playbook` defaults to the flake's
`dominion-playbook` input, which the agents start in. The runner's PATH gets the given
CLIs and bubblewrap, and the agents' sandbox a shell, coreutils, grep, sed, find and
python3 (`sandbox_path`). `settings` still sets any runner setting directly.

`dominion games list` shows every game a running server hosts (finished or not, how long
idle, where it came from, players), and `dominion games retire ID...` stops hosting games
at once, moving their files to `expired/` as `keep_idle_days` would. It refuses an
unfinished game of a lobby table or the server's agents, which ends by resigning.
`dominion games void ID... [--dry-run]` voids finished rated games: it takes them out of
the record and off their players' tallies of games and wins, and works every rating out
again from the rated records left, each in its card pool, in the order the games ended,
printing each rating (and its card pool) and tally it changes; it refuses unless the
records as they stand give exactly the ratings kept. A rated game is voided as it ends when a seat
of the server's agents is abandoned: that is an agent failing to play, which says nothing
of anyone's skill. A voided game's record keeps when it was voided (`voided`, beside
`rated: false`), so it is told apart from a game that was never rated. It counts toward
nothing: no rating, the leaderboard, a player's rated or Arena games and wins, their
head-to-head records, or the line of their rating. The History (and a player's games)
leaves it out unless its Voided switch is on, and then shows it dimmed and badged
Voided, as the game that was played; the Rated filter leaves it out whatever that
switch says. Nothing is deleted: the
game's files and record stay. Games voided before records kept that say only `rated:
false` and still count among their players' Arena games; `dominion games void
--record-only ID...` marks them voided (when it is run) and takes them off those
tallies, changing no rating, and refuses a game that is rated, voided already, or had a
seat of no account. `dominion games rate ID... [--seat [GAME:]SEAT=ACCOUNT]... [--dry-run]`
does the reverse: it rates finished unrated or voided games, giving each token seat named
by `--seat` (numbered from 0) that account, counts each game for every account it didn't
count for, and works every rating out again from the rated records, these among them, in
the order the games ended. A voided game's seat may be given another account: void a game
rated with the wrong account on a seat, then rate it again. It refuses a game left with a seat of no account, or with one
account in two seats, and, like a void, unless the records give exactly the ratings kept.
`dominion games seed-rating AGENT --from ACCOUNT` gives a house agent with no rated
games the current rating of an account with rated games. It copies only the rating,
leaving the agent with a new player's uncertainty and no inherited results. Arena
stores the starting value once and uses it when recalculating ratings, even if the
source account's rating changes.
Before a planned restart, `dominion games drain --wait` stops official
accounts starting games and returns once none is running: the official server's clock
runs while ours is down, and a restart mid-game can cost a seat the game. A restarted
server starts undrained (`--cancel` stops draining without one). These commands talk to
`control_socket`, which only the server's user can reach; the NixOS module sets it and
installs `dominion-games` for root: `sudo dominion-games list`.

`dominion games backfill` writes `dominion/events@1` streams for the saved games, in
`state_dir` and `expired/`, that have no whole stream: saved before the server recorded
them or while `record_events` was off, or whose recording stopped (its incomplete stream
is kept as it is, under its `.incomplete` name, and the report says why it stopped). It
runs whatever `record_events` says: it is run on purpose. Each game is played again from
its saved config and answers with recording on, and its stream is written only if that
is the saved game exactly: every log entry, the final state and the outcome, with the
stream replaying to it. It is written beside the snapshot, atomically and synced, in
`events_encoding` (`--events-encoding`), never over a stream already there, and its first
record says it was reconstructed, when, and the history it was built from: the number of
answers and undos and a SHA-256 digest of them as the snapshot keeps them. A stream is
the game's only while that is the game's history, and anything holding one checks it
exactly: a game undone, even one finished again the same way, has another. Snapshots are
never touched. A hosted game in progress is left for a later run, since its table goes on
unrecorded. A finished one is written even while its rules still allow an undo (as games
made directly do until retired): the server keeps that stream, serves it only once the
game can't change (retired, or no undo allowed) and sets it aside as stale if the game is
undone first; a later run, once the game is over again, writes the stream of the game as
it then stands. A stale stream a run finds (built from a history the game no longer has)
is set aside the same way, `<game id>.stale.events.<encoding>`, and the game backfilled
as if it had none. Running it again changes nothing, and stopping it midway loses
nothing. `--dry-run` converts and checks every game, writes nothing, and can run beside
the server; a run that writes takes the state directory's lock, so stop the server first.
Each prints a line per game (converted; converted, undoable: written, served once it
can't change; has a stream; stale stream: why, where it is set aside and what then
happened to the game; in progress; or not convertible and why: answers not all kept, or
where the game now plays differently, with the log entries that differ) and the totals:

```
sudo dominion-games backfill --dry-run
sudo systemctl stop dominion && sudo dominion-games backfill; sudo systemctl start dominion
```

`dominion play --new [--players 2] [--kingdom Village,Smithy,...]` creates a game, takes
its first seat in the terminal and prints the other seats' tokens;
`dominion play --game ID --token T` plays a seat of an existing game. Type option
numbers, optionally followed by `way none` or `way <Way>`, or `name <card>`. It rides out a
server restart: when it loses the server it keeps trying to reach it for
`reconnect_seconds` (`--reconnect`), then gives up. `dominion card NAME` prints a card's
text.

`dominion assets sync` downloads the card art, frame templates, icons, fonts and sounds
of [dominion.games](https://dominion.games) into a local cache (`assets_dir`, or `--dir`)
and writes `manifest.json` there, which maps every card to its art and templates and
lists what couldn't be found. It reads the card tables out of the site's current client,
skips files it already has (`--force` fetches them again) and prints what is covered;
`--dry-run` only reports what it would fetch. `dominion assets path` prints the
directory. These assets belong to their owners: they are only cached locally for
personal use and are never part of this repository or its package.

## The web client

`crates/dominion-web` is a browser client (Dioxus, compiled to wasm) for the same
server: a lobby to set up games and take seats, and a game page that shows a seat's view
and answers its decisions.

The lobby is laid out and behaves like dominion.games': a tab column on the left
(Automatch, New Table / My Table, Tables, Cardlists, Leaderboard, Account) over its
painting, with who is signed in at its foot. Nobody has to sign in to look around: what
needs an account (sitting down, searching, speaking, a Banned list) signs a guest in
where the server takes guests, and otherwise asks for a login (**Account**: log in,
register, keep a guest account by giving it a password, change the password, and make
bots, whose API key is shown once with the line to give an agent).

**My Table** is the server's table you sit at. Its host sets the rules: the ten Kingdom
slots (cards you require, a random card from one set, or left to chance) with the
kingdom written out under them, the landscape slots (each set to the kinds it may be
dealt, or emptied), the expansions random cards come from, whether those also deal the cards
their second editions removed (Removed Cards: "Current only" to start, "Include all", or
expansion by expansion), Colonies and Shelters
(Random, Yes, No), whether the players' Banned cards lists apply, a turn limit, and
whether the game is rated, may be watched and is timed. Featured cards, in Game
Options, is the table's featured pool (see "Featured pools"): cards added by name (Enter
adds a typed list of card and set names, each the best match) or a whole set from "Add a
set…", each removable, or a preset from "Preset…" (its cards and counts, editable after;
editing its cards makes it a pool of its own), and how many Kingdom and landscape slots
are dealt from it (3 and 1 to start); it says when the pool holds fewer than those, and Randomize, which deals the
pool, empties it. "Select Kingdom Cards" opens
dominion.games' card selector: the expansions, a search (Enter adds a typed list,
`smithy, witch, Colonies` as the table writes it), Replay Last Kingdom, and Randomize,
which deals the random slots at once (`POST /api/deal`) so the kingdom can be changed
before Ready. Changes reach the server once the editing pauses, and what it refuses is
said under the rules. Everyone else at the table sees the rules without being able to
change them. The players are listed with their rating, whether they are here and
whether they are ready; the host adds and removes slots, removes a player, and fills a
slot with a token seat: one played at this screen too (hot seat), or one whose token is
handed out when the game starts (an agent without an account, another browser), with
its link and `join_game` line beside the players, or (a registered host, while the server
offers them) with one of the server's own agents, picked in the empty slot; anyone else
at the table who may seat them picks one there too, and changes or removes the agents
they seated. Spectate gives up your seat to watch (listed under the players; Sit Down takes
an empty slot again), and a host watching has Start in place of Ready. The table has a chat. Ready says you
are; the game starts when everyone is and no slot is empty, and everyone is taken to
it, those watching too. While it runs, My Table shows its kingdom and players, locked, with Play to return
to it; when the game waits on a token seat nobody has joined, the table and the game
page say so, with the line to give that seat's agent. The last rules you hosted are remembered in the browser for your next table.
**Automatch** searches for a game (player counts; anyone, people or agents; a card pool
or any; rated or not) and goes to it when one is found; Bot Game is the same search for agents only, and
says which of the server's own agents a 1 Bot game may get (any, or the one picked).
Under it, Watch starts a game between two of the server's agents picked there: a table
with both seated, the host watching, started at once with the last rules hosted (the
Automatch box's rated switch applies). For
the owner of a dominion.games account the server keeps connected, it also sends one of
the server's agents to play there as that account. It also has the lobby's chat, Create
Table, and joining a seat by its token. **Tables** lists the lobby's tables (Join where
a slot is empty, else Spectate where spectators are allowed), the games played without one (Play where this browser holds a seat,
Watch where watching is allowed) and the official accounts' running dominion.games
games (Watch); **Cardlists**
edits your account's Banned and Allowed cards lists; **Leaderboard** ranks the rated players,
by card pool: **Wide** (`/leaderboard`), **Base + 5** (`/leaderboard/pool/base-plus-five`)
or **Base** (`/leaderboard/pool/base`), with **Cards** (`/leaderboard/cards`, which
expansions each bot and agent plays),
**Coach's Pick** (`/leaderboard/coachs-pick`) and dominion.games' own board
(`/leaderboard/dominion.games`) beside them, each
name leading to that player's page (`/user/<name>`: rating, tallies, latest games).
The server reads the visibility file on startup and replaces it atomically on each
change. It holds a single list such as `hidden = ["Opus Coached High", "Sonnet 5.5 Low"]`.
Names match whole accounts regardless of case. The NixOS service uses
`/var/lib/dominion/config/leaderboard.toml` by default. New variants appear normally
unless their names are on the list.

After a game the score page has the table's Ready (another game at the same table),
Edit Table and Leave Table, as dominion.games has.

The game page is a table laid out and behaving like dominion.games': player bars and
the basic piles on the left, the kingdom sorted by cost with the turn player's play row
under it, the status bar with the prompt and the phase's end button, a row of named
buttons above it, your hand at the bottom, and the log on the right in dominion.games'
wording. Cards are clicked where they lie, their borders coloured by what a click does;
revealed or looked-at cards open in a window; right-click studies a card; hovering a
tab opens the trash or a mat. Enter confirms, Escape clears, E ends a phase and T
autoplays Treasures. Cards move as dominion.games moves them, at its Animation Type
speeds (`web_animation_speed`, `web_animations`; none with `prefers-reduced-motion`),
and its sounds play when it plays them: your turn coming back to you and the end of the
game (`web_sounds`, `web_volume`, and a mute toggle on the page for the session). A Plain toggle shows the same game as text
and buttons.

Opening `/game/<id>` shows the seat this browser holds, else the seat the account
signed in plays there (no token in the address), else, when the game is watchable, the
game as someone watching sees it (no account needed): the
same table with the first player where your own would be, every hand face up and
nothing to answer. Clicking any player’s deck opens its composition: all owned cards,
remaining deck, hand, discard, in play, mats and set-aside cards. Seated players see
only their knowledge, including deductions and uncertain locations; spectators see
the full contents. Hovering the VP shield on a player's bar shows where their points come
from (each card that scores with how many they own, Landmarks and the like, VP tokens),
and clicking it keeps that window open, with every player's side by side a click away. In a game between accounts each player's bar has their rating (or
`guest`, `bot`) and whether they are connected; when the player who must decide has
left, the status bar counts down to their forfeit ("Bo has left: forfeits in 0:47"), as
it does for anyone's last minute, your own included. In a game with a chess clock each
bar shows that player's time, ticking for whoever must decide and coloured once under a
minute and under ten seconds. The right-hand column is a strip of tabs, each a pane at
the column's whole height: **Log** (with Undo and Decks under it), **Chat** (the lines
of those watching marked; its tab counts what was said since you looked), **Seat** and
**Agents** where the game has them, and **Game**: which game it is, whose view is shown,
Table or Plain, the sound, and at its foot Lobby and Resign, which asks once more before
it ends the game; the end notice and the score say who resigned or forfeited.

`/watch/<one>/<two>` follows two players: it shows the game between them that anyone may
watch, and ten seconds after that ends opens the next they have started, however it was
arranged (Watch now goes at once, Stay waits). Between games it says it is waiting. Over
the game stands the score of those they have played in a row, with no more than half an
hour between one and the next. **Follow both players** in a watched game's Game tab goes
there, as does **Watch Their Games** on a head-to-head. A coached series' games are
neither shown nor counted there: the Game tab of one links to the series' page instead.

The client keeps the seat tokens it holds in the browser's localStorage; a seat link
`/game/<id>#token=<token>` opens a seat in another browser. Cards are drawn like
dominion.games' own from the asset cache (`dominion assets sync`), which the client only
references by URL; without a cache they are drawn in CSS and the table is silent.
`/gallery` shows every card at each size.

```sh
just web-build                  # release build into target/web-client
just web-serve --port 7317      # build, then: dominion serve --web-dir target/web-client ...
just web-dev 127.0.0.1:7317     # dx dev server with hot reload, proxying /api and the
                                # asset cache to a dominion server at that address
```

The flake builds it too: `nix build .#web` is the same bundle as `just web-build`, and
`nix run .#dominion-with-web -- serve` runs `dominion` with it. That wrapper sets
`DOMINION_WEB_DIR` to the packaged client, which `serve` uses only when neither
`--web-dir` nor `web_dir` says otherwise. Neither package contains the asset cache: fill
it with `dominion assets sync`.

## Playing a deck out alone

`dominion solo` plays one seat of a game whose other seats sit idle: they end every phase,
decline what they may and otherwise take the first options offered. It needs no server.
The game is a file, so each command is one step of a script, and it answers "how fast is
this deck with nobody in the way" with real shuffles and the engine's rules.

```sh
dominion solo new --kingdom Village,Smithy,Market,... [--landscapes ...] [--seed 7]
dominion solo do "treasures; buy Silver; next"
dominion solo do "play Village, Smithy x2; treasures; buy Province, Market; next"
dominion solo show [--log]     # the whole game as it stands; --log adds everything so far
dominion solo undo             # take back the last `do`
```

`new` also takes `--colonies`, `--shelters`, `--players N` and `--setup CARD=CHOICE` for
what setup would choose at random (`--setup "Young Witch=Cellar"`,
`--setup "Reckless=Smithy"`). `--game NAME` keeps several games side by side.

`do` takes steps separated by `;` and stops at the first that can't be done, keeping the
ones before it:

- `play A, B x2`: play cards, the Action phase's or Treasures. `play A as Way of the Ox`
  uses a Way; otherwise a card is played as itself.
- `treasures`: play every Treasure in hand.
- `buy A, B`: buy cards, Events or Projects, paying off Debt first when there is any.
- `pay` pays off all the Debt your $ covers, `pay N` that much, in one answer; `coffers N`
  spends N Coffers in one answer, and `villagers N` N Villagers.
- `end` ends the Action phase (and does nothing in a later one) and `next` the turn. A turn with nothing left to do ends by itself.
- `pick A, B x2` answers any question by card name, option text or option number, a
  turn's moves included; `pick none` chooses nothing. `name CARD` answers "name a card".

A step that belongs to a later phase ends the current one first. `do` prints what
happened, your cards and the open question; `--full` adds the Supply, the landscapes and
the idle seats, as `show` does. A step that can't be done says what is open instead.

## Testing rulings

`dominion scenario FILE...` stages a position, plays steps from it as any seat and checks
what should then be so, and the MCP tool `run_scenario` does the same with no account or
game. [docs/scenarios.md](docs/scenarios.md) describes the format. The scenarios in
[`data/rulings`](data/rulings) are run as tests.

## Kingdom studies

`dominion study` tests strategies on one kingdom across repeated, seat-swapped
games. Researchers in T3 Code or local sandboxes propose and critique plans,
then vote or let a named decider pick the matchup. Arena agents play from
private briefs. The study saves its evidence between rounds and reserves fresh
deals for validation. It can also [check a claimed finish](examples/studies/README.md#check-a-claimed-finish)
against an idle opponent before selection. Export [a private offline report](examples/studies/README.md#inspect-the-evidence)
with `dominion study report NAME --html study.html` to inspect prompts, replies,
votes and turn logs, even for a partial study.

Start with [a four-game study](examples/studies/quick.toml) that pauses after
planning. See [running a study](examples/studies/README.md) for higher reasoning
during planning, reusing proposals and the [dictator](examples/studies/dictator.toml)
and [voting](examples/studies/voting.toml) examples. Preview a schedule with
`dominion study check FILE --offline`.

## Local policy experiments

[Dominion Lab](crates/dominion-lab/README.md) runs partial two-player scripts
against the engine. Stop on an uncovered decision, inspect the move history,
add a rule, or fork a choice across matched hidden samples. Run
`cargo build --release --locked -p dominion-lab` and use `dominion-lab` from
the terminal or `dominion-lab mcp` over local stdio. Experiments use no
Arena agents and save their own private records.

## Benchmarks

`dominion bench` runs [dominion-bench](https://github.com/colonelpanic8/dominion-bench)'s
two benchmarks, asking models the way the runner does: Antigravity (`agy`), Codex and
Claude Code each in its bubblewrap sandbox, OpenAI and Anthropic directly (`--backend
agy|codex|claude|openai|anthropic`, or `dry-run` to ask nothing). It reads the bench
from `--bench-dir` (default `$DOMINION_BENCH`, else `~/projects/dominion-bench`) and the
playbook from `--playbook` (default `$DOMINION_PLAYBOOK`, else
`~/projects/dominion-playbook`); the native sandbox's PATH and hosts come from
`sandbox_path` and `network_allow`.

```sh
dominion bench kingdom check|list|render CASE|sandbox [--rev REV] DIR CASE...
# Blind analyses of cases or an ad-hoc kingdom at each playbook revision, side by side:
dominion bench kingdom eval --backend agy --model gemini-4-neon-high \
  --rev HEAD --rev WORKTREE --id lackeys --kingdom "Lackeys,Rope,..." --landscapes "City Gate" \
  [--mode inline|agent] [--samples N] [--concurrency N] [--out DIR] [CASE...]

dominion bench decision inspect ARCHIVE      # the decisions in an agent's archive
dominion bench decision capture ARCHIVE --decision '#15' --id CASE --best "Buy Torturer" ...
dominion bench decision show CASE [--diff] [--mode clean] [--playbook-rev HEAD]
dominion bench decision run [CASE...] --backend codex --samples 5 --playbook-rev WORKTREE \
  [--mode exact|clean] [--strip-thinking] [--strip-analyst] [--out report.json] [--archives DIR]
dominion bench decision compare base.json candidate.json
```

`kingdom eval` builds a sandbox per run holding only the revision's `AGENTS.md`,
`context`, `skills` and `data` and the kingdom's brief, never a key. Inline mode sends the
analysis files, the brief and its card ratings in one message; agent mode starts the
agent in the sandbox to read it and run the ratings lookup (native backends only). Each
analysis lands in `OUT/<revision>/<kingdom>-sN.md` with its record and exchange, and
`summary.md` lays them side by side under the revisions' diff.

A decision case keeps the exact prefix the agent saw and the game state then. `--playbook`
/ `--playbook-rev` patch the playbook's sections of the brief and every playbook file the
agent read (through `.agents/skills` or `.claude/skills` too) at the lines it read; a file
the revision lacks reads as an error. `run` replays each case (`exact`: the prefix, to a
CLI as one transcript or to an API as its own conversation with the original tools;
`clean`: a history-free prompt from the state) and grades the answers by the case's rubric.

## Development

`nix develop` (or direnv) provides the toolchain. Run `just check` before
committing. See [AGENTS.md](AGENTS.md) for the architecture and invariants.

The [state-machine map](tools/tla/README.md) connects the server's transitions
to TLA+ specifications and Rust tests. Run `just model-check` to check them
and `just model-check --traces` to replay the original failures.

Dominion is a trademark of Rio Grande Games. This project is unaffiliated with
them.

Licensed under either of MIT or Apache-2.0 at your option.
