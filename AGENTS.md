# Dominion Arena

This Rust workspace hosts games, connects to dominion.games, runs agents and
serves a Dioxus web client. The headless rules engine is one of eight crates.
Start with the task below, then read the relevant section of the [code map](docs/code-map.md).
The [README](README.md) introduces the repository and indexes its docs. User-facing
behavior and settings are in [docs](docs), one page per subject: when you change either,
update its page rather than the README.
`CLAUDE.md` is a symlink to this file.
For brand, UI or visual design work, read [DESIGN.md](DESIGN.md) first. Keep shared
design decisions there and the values in `crates/dominion-web/assets/tokens.css`.

## Where to change what

In this table, `engine/game.rs` means `crates/dominion-engine/src/game.rs`.
The other crate prefixes work the same way. Paths starting with `crates/` or
`data/` are relative to the workspace root.

| Task | Start here | Check the other end |
| --- | --- | --- |
| Card data, setup or rules | [Engine guide](docs/engine.md), especially [writing a set](docs/engine.md#writing-a-set). Edit `data/cards/<set>.json` at the repo root, `engine/setup.rs` or `engine/cards/<set>.rs`. | `crates/dominion-engine/build.rs` generates the card table. Use `Card::related` and pile helpers for relationships. Possession is deliberately unsupported. |
| Testing a ruling | [Scenarios](docs/scenarios.md): a file in `data/rulings`, or the MCP tool `run_scenario`. `server/scenario.rs` runs them from positions `engine/stage.rs` stages. | `cargo test -p dominion-server --test rulings`. Rulings that need more than a scenario can say go in `engine/tests/<set>.rs`. |
| Hidden information | `knowledge/lib.rs` owns `Mind`. The adapters are `engine/knowledge.rs` and `online/knowledge.rs`. | Check both seated and spectator projections. Raw allocation IDs are never evidence of a hidden card's name. |
| A view or decision | [Protocol and local seats](docs/code-map.md#protocol-and-local-seats). Start in `protocol/view.rs` and `protocol/contract.rs`. | Producers are `agent/project.rs` and `online/reducer.rs`. Check the web board and MCP presentation against both. |
| Offline policy experiments | [Dominion Lab](crates/dominion-lab/README.md). Start in `lab/spec.rs` and `lab/model.rs`. | Keep player decisions on the agent view and public log. Check replay, role swaps and implicit setup with `cargo test -p dominion-lab`. |
| A local answer, undo or replay | `server/hub.rs` for admission, `server/hub/persistence.rs` for commits, `agent/table.rs` for the answer history, `engine/game.rs` for execution. | Read [recording and replay](docs/recording.md) before changing how play is saved or randomness is consumed. |
| Official games | [Official protocol](docs/code-map.md#official-protocol). `server/online/` connects **to** dominion.games. | `server/official_host/` goes the other way, serving Arena games to a compatible client. Check `online/catalog.rs` for the separate live and host pins. |
| HTTP, lobby, history or stats | [Server map](docs/code-map.md#server). `server/http.rs` routes to `server/arena/` and the hub. Wire types live in `protocol/{api,lobby,stats}.rs`. | `web/api.rs` and `web/lobby/`. Use `server/arena/history.rs` for finished games. Bump `STATS_VERSION` when changing what `extract` in `server/stats.rs` stores. |
| Table matches | [Matches](docs/lobby.md#matches). `server/arena/matches.rs` drives one and `server/arena/tables.rs` locks its table. Wire types are in `protocol/matches.rs`. | `web/matches.rs`, `web/lobby/my_table.rs` for its options and `cargo test -p dominion-server --test matches`. |
| Coached series | [Coached series](docs/series.md). `server/arena/series.rs` drives one, `server/arena/series/` has its saved state, boards and coach's tools, and `server/runner/coach.rs` runs its coaches. Wire types are in `protocol/series.rs`. | `web/lobby/series.rs` and `server/mcp/browse.rs`. What coaches read is `server/arena/series/coach.md` and the playbook's `coach-series` skill. |
| Players' own bots | [Bot guide](docs/bots.md). `server/arena/bots.rs` keeps the connections and `bot_events` in `server/http.rs` is their feed. | `server/arena/{tables,matching}.rs` seat them. Run `examples/bots/big_money.py` against a throwaway server. |
| MCP play or sharing a seat | Put shared tool behavior in `server/mcp/play/seat.rs` over `PlaySeat`. `server/model_control.rs` owns who holds a shared seat and who may answer. | Check Arena and official adapters. `server/arena/house.rs` assigns jobs, `server/house.rs` carries them over the socket, `server/runner.rs` runs them. |
| Model behavior or transcripts | `server/runner/{strategy,provider}.rs` for openings and provider roles, `server/harness/` for native processes, `server/runner/direct.rs` for shared tool calls and `server/{openai,anthropic}.rs` for provider APIs. | `server/archive.rs` keeps the attempt locally. Follow published activity through `server/transcript.rs`, `server/arena/transcripts.rs` and `web/{transcript,notes}.rs`. |
| Game UI | [Web map](docs/code-map.md#web-client) and [DESIGN.md](DESIGN.md). Shared features go in `web/game/mod.rs`'s `GameShell` over `GameCtx`. | `web/game/state.rs` merges updates, `web/game/{board,interaction}.rs` model the table, and `web/game/table/` renders it. Check Plain, replay and official sources where applicable. Use `crates/dominion-web/assets/tokens.css` and shared controls. |

## Trace one move

For a local answer, follow `http::answer` or `ArenaSeat::answer` into
`Hub::answer_with`. The hub checks control and tries the change on a copy.
`Table::answer_with` resolves the option indices for that seat and decision,
then the engine runs. `Hub::changed` commits the snapshot and wakes followers.
If the game ended, the callback to Arena runs after the table lock is released.

For an official account, start with `online::runtime` in the server. The
`dominion-online` reducer builds the view from observed messages. Both paths
meet at the view contract, MCP play tools and web game shell.

## Boundaries to preserve

- **Engine.** A seeded config and the ordered responses determine play.
  `Game::respond` runs to the next real decision. Keep frames serializable, use
  generic decisions and draw randomness through `chance::Site`. Each physical
  card belongs to exactly one zone. Use `Frame::play` to play cards and frames
  for anything that can trigger reactions. Primitive moves trigger nothing.
  Ask the game for current types, costs and identity. Keep strategy outside
  the engine. See [invariants](docs/engine.md#invariants).
- **Visibility.** A player gets a view. The public engine watcher (`Game::watch`)
  and a spectator shown all player-owned cards (`Table::watch_view`) differ.
  Preserve that distinction through `TableExtras` and the log. See
  [knowledge](docs/engine.md#knowledge). The production web client depends on
  `dominion-protocol` alone among workspace crates. Its tests may use the engine.
- **Persistence.** Acknowledge a change only after the snapshot syncs. A
  post-rename failure leaves the new position visible and blocks further
  changes until recovery. A recorder failure must never reject a valid answer.
  Keep old JSON snapshots readable. Bump `RECORDING_VERSION` for changes to the
  saved recorder or journal's shape or meaning. An Arena snapshot, an
  `events@1` stream and an official `record::Input` capture have different readers.
- **Async requests.** Use `server/blocking.rs` for synchronous hub work,
  including reads waiting on table locks. Keep long waits and SSE async.
  Check deadlines and apply forfeits under the same table lock.
- **Lock order.** Read [arena/mod.rs](crates/dominion-server/src/arena/mod.rs)
  before changing callbacks. Acquire series or matches, then Arena state,
  then SQLite, then hub locks.
  Release hub locks before end callbacks. Never call a hub operation that
  can end a game while holding Arena state.

## Focused checks

Run from the workspace root with direnv, or prefix commands with `nix develop -c`.
Select the relevant targets and narrow further with a test name when useful.

```sh
cargo test -p dominion-engine --lib tests::base::
FUZZ_ONLY=42 cargo test -p dominion-engine --lib tests::fuzz::fuzz_gain_replacements -- --nocapture
cargo test -p dominion-agent --test protocol
cargo test -p dominion-agent --test events --test spec_examples
cargo test -p dominion-online --lib reducer::tests::
cargo test -p dominion-server --lib mcp::play::conformance::
cargo test -p dominion-server --lib official_host::projection::boards::
cargo test -p dominion-server --test persist --test recording
cargo test -p dominion-server --lib -- hub::recording_safety_tests arena::history:: runner::direct:: blocking::
cargo test -p dominion-web --test state --test table --test moves
cargo test -p dominion-web --test lobby --test style
```

- Substitute the set, fuzz family and failing seed from the report. See
  [fuzz.rs](crates/dominion-engine/src/tests/fuzz.rs) for diagnostic switches.
  For integration tests use `--test <file-stem>`. For unit tests use `--lib <module>::`.
- `just fmt-check` also runs rustfmt on the card modules declared by `sets!`,
  which Cargo misses. `just fmt` rewrites Rust and the flake. Lint the affected
  crate with `cargo clippy -p <package> --all-targets -- -D warnings`. For the
  web client also run `cargo clippy -p dominion-web --target wasm32-unknown-unknown --features web -- -D warnings`.
- `just check` runs format checks, Clippy, `just test-web-finalizer` and the
  workspace tests. CI also runs `nix flake check`. See the [justfile](justfile) for `web-build`,
  `web-serve`, `web-dev` and [parity](tools/parity/README.md). Keep the
  wasm-bindgen crate and CLI pins in sync in the web manifest and [flake](flake.nix).
  The flake builds `packages.default`, `packages.web` and a
  `packages.dominion-with-web` wrapper. Flake checks omit the wrapper.

## Protocol changes

- The sibling `dominion-playbook` repo owns the `agent-view@2` schema. Change it
  there first, then run `just sync-protocol`. Put semantic conventions beyond the
  schema in `crates/dominion-protocol/src/contract.rs` and exercise both producers.
- For `events@1`, update the [spec](protocol/events.md), regenerate examples with
  `just events-examples`, check the quoted excerpts and rerun `spec_examples`.
- Treat log wording as an interface. Use `LogEntry::turn_number` for turn headers.
  The web client parses other entries in
  [entry.rs](crates/dominion-web/src/game/entry.rs) and the agent splits turns in
  [turns.rs](crates/dominion-agent/src/turns.rs). Check these consumers when
  changing either producer's text.

## Working here

- Changes reach `master` through PRs on `colonelpanic8/dominion-arena`. Put worktrees
  in `.worktrees/<branch>`.
- For a throwaway local server, run `cargo run -p dominion-server -- serve --ephemeral
  --port <random high port>`. It keeps games in memory. Add `--listen 0.0.0.0` to reach
  it over Tailscale, or use `just web-serve --port <port>` to include the web client.
  Test there, never on production.
- Neighbouring repos live in `~/projects`. `dominion-playbook` owns the schema and the
  playbook the server's agents read. `dominion-navigator` is the dominion.games Chrome
  extension. `dominion-bench` holds the cases for `dominion bench`. `tgg-dominion` and
  `dominion-zero` are the external TGG and Tactician bots that production offers.

## Production

- Production runs on `jimi-hendnix`, a NixOS machine on Ivan's tailnet, and is public
  at <https://dominion-arena.duckdns.org>. nginx terminates TLS and proxies to the
  server on `127.0.0.1:47317`.
- Nix deploys it. `/srv/dotfiles/nixos/dominion-arena-jimi.nix` imports this flake's
  `nixosModules.default` (`nix/module.nix`) and sets `services.dominion`: the settings,
  the official accounts, the agent profiles and the playbook revision. The dotfiles
  flake input `dominion-arena` pins the commit. The pin is often a `deploy/<topic>`
  commit rather than `master`. Read the live one with
  `jq -r '.nodes["dominion-arena"].locked.rev' /srv/dotfiles/nixos/flake.lock`.
- To deploy, repin that input, then commit and push the dotfiles ("Pin Dominion Arena
  <rev> for ..."). Then run `just switch` there, after reading `/srv/dotfiles/AGENTS.md`
  and `nixos/AGENTS.md`. The host rebuilds hourly from the pushed dotfiles, so an
  unpushed switch reverts. Deploy only when asked.
- The services are `dominion` (the server, user `dominion`), `dominion-agents` (the
  runner, as `imalison`), `dominion-assets` (asset sync at boot) and
  `dominion-tactician` (the Tactician inference socket). Read logs with
  `journalctl -u dominion -u dominion-agents`.
- Games, event streams and `dominion.sqlite` are in `/var/lib/dominion/games`. The
  official accounts' state is in `/var/lib/dominion/online`. `sudo dominion-games
  list|retire|void ...` uses the control socket. Don't restart or change the services
  unless asked: people and agents may be mid-game.
- Registration and guests are closed. Accounts come from invite codes made by the admin
  `colonelpanic8`. Finished games never expire, and there is no decision timeout.
  `SolDominion` and `colonelpanic8` play dominion.games through the server.
  `AstraDominion` did until dominion.games banned it; its recordings stay in
  `/var/lib/dominion/online/accounts/astra`.

## Using the MCP server

- `dominion serve` speaks MCP over streamable HTTP. `/mcp` serves Arena, and
  `/mcp/online` serves an official dominion.games account to its owner. Production's
  endpoint is `https://dominion-arena.duckdns.org/mcp`. Add it with
  `claude mcp add --transport http dominion <url>`.
- Most read-only tools need no auth, but a game that isn't watchable is open only to its
  seats. To act as a seat or account, send its seat token, a bot's `dk_...` key or an
  Arena session as `Authorization: Bearer ...`. Admin tools need an admin's session.
- The server's `instructions` describe the play loop: call `state`, `step` with
  `decision`, `indices` and `expect`, and `wait` while `decision` is null, until
  `view.game.running` is false. [Playing over MCP](docs/mcp.md) has the
  details. Don't start games on production to test something.
- To investigate production without playing, start with `game_history`. Then use
  `game_report`, `game_transcript` (agent notes, tool calls and tokens), `game_watch`
  (a live board or any replay `step`) and `game_recording` (a finished game's events@1
  stream). `chat_log`, `lobby_state`, `list_games`, `leaderboard`, `player_profile`,
  `player_stats`, `head_to_head`, `matchup_stats` and `global_stats` cover the rest.
  `/api` serves the same data, for example `curl -s
  https://dominion-arena.duckdns.org/api/lobby`.
- To use the server without an MCP client, POST `initialize` and keep the
  `mcp-session-id` header. Then POST `notifications/initialized` and use `tools/list`
  or `tools/call`. Send `accept: application/json, text/event-stream` with each request.
  Replies arrive as SSE `data:` lines.
- [Dominion Lab](crates/dominion-lab/README.md) runs private two-player
  experiments locally. Use `dominion-lab mcp` for its separate stdio server.
  It touches no live games.
