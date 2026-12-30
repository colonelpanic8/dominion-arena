# Serving the dominion.games client

Arena serves the pinned dominion.games 2.3.7 binary layouts using its own accounts, lobby
tables, game rules and records, so that client can play Arena's games. Going the other
way, playing on dominion.games, is the job of the independent [official
backend](../crates/dominion-online/README.md). Enable the service in the settings file:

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

The body must match the pinned SHA-256. The service never downloads a client or logs in to
an official server. A missing/mismatched catalog fails startup; all compatibility routes
are absent when disabled. A complete original graphical distribution is not bundled.
`official_client_assets_dir` currently refuses startup with an explicit missing launcher
error rather than presenting the native web client as the original application.

## Connections and login

`/api/official/2.3.7` is the lifecycle WebSocket; the optional `/` alias accepts the same
commands. Both require an allowed same-origin `Origin` and enforce the existing Host
policy. A socket has 15 seconds to authenticate against Arena. It supports the special
probe envelope, password login, Arena session resume/reconnect, new table, joining as a
player, canonical rule edits/readiness, host transfer/removal, chat, completion and a
second game on the same connection. Login credentials and sessions never belong in URLs.
`POST /api/official/launch-code` exchanges existing Arena authentication for a 30-second,
single-use in-memory code usable by LoginWithCode; parent-session revocation revokes it.

## Tables

Tables use explicit unrated, untimed and undo-off defaults. The original New Table request
can create an editable all-expansion table; compatibility is checked before any game
starts, including starts triggered by native readiness. Every rule change transforms the
latest Arena spec atomically.

**Timers.** A table's timer is its chess clock: Reckless, Hasty, Friendly and Patient are
Arena's clocks of those names, and a Custom timer may set only the time at the start of
the game and at the start of each turn (with the client's low-time thresholds). The client
is told each player's time after every change, with the running one ticking, and a player
whose time runs out is shown as timed out.

**Unsupported rules.** Other timers, undo policies, live total-VP display, spectator table
roles, automatch and other unmapped rules/operations receive protocol failures. They are
not silently accepted. A table using a card the client lacks (the first-edition cards
removed in second editions) is refused with "Error setting up the kingdom." and the
connection stays open.

**Watching.** An account without a seat can watch a table's running game when it is
watchable (Spectate on the Tables tab): every player's hand face up, no questions, its
chat as someone watching; Leave Table goes back to the lobby. The Tables tab counts a
game's watchers (here and on the web client alike), and its table names the signed-in
ones. "Allow spectators: Friends only" lets nobody watch, as Arena keeps no friends.

**Shared with Arena.** Native-only tables retain their usual policies. Every game uses
Hub's existing transaction, persistence and completion hook; native and binary
participants share seats, chat and records. After restart, retained owned games reconnect
using a read-only detached table context; old lobby membership is not recreated.

## What is covered

`GET /api/official/coverage` returns the machine-readable catalog/semantic/requirement
report. Catalog presence, mapped semantics and exercised behavior are separate facts.
Setup admission and live projection can report gaps; this does not claim whole-expansion
support. An unsupported live state preserves the game for native continuation. Historical
log/event streaming and smooth animation parity remain separate work.

## Attaching to one seat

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
access. Messages are bounded to 64 KiB inbound/4 MiB outbound, with bounded sends,
heartbeat checks and shutdown cancellation.

## Tests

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

The second command uses one original binary consumer and one native HTTP participant. The
fixture exercises original discovery/login/session checks, New Table creation/rule
edits/chat, fresh-client midgame resume, final-score reconnects and two ordinary games.
The report distinguishes original service/model/answer acceptance from full graphical
acceptance; DOM/canvas and Angular mounting are simulated. These tests never contact an
official server, import browser sessions, or download assets. See [protocol proof
tooling](../tools/protocol-proof/README.md) for harness details and the exact missing
graphical assets.
