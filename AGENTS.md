# Dominion Arena

This Rust workspace hosts games, connects to dominion.games, runs agents and
serves a Dioxus web client. The headless rules engine is one of eight crates.
Start with the task below, then read the relevant section of the [code map](docs/code-map.md).
The [README](README.md) covers commands, server settings and user-facing behavior.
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
| Hidden information | `knowledge/lib.rs` owns `Mind`. The adapters are `engine/knowledge.rs` and `online/knowledge.rs`. | Check both seated and spectator projections. Raw allocation IDs are never evidence of a hidden card's name. |
| A view or decision | [Protocol and local seats](docs/code-map.md#protocol-and-local-seats). Start in `protocol/view.rs` and `protocol/contract.rs`. | Producers are `agent/project.rs` and `online/reducer.rs`. Check the web board and MCP presentation against both. |
| Offline policy experiments | [Dominion Lab](crates/dominion-lab/README.md). Start in `lab/spec.rs` and `lab/model.rs`. | Keep player decisions on the agent view and public log. Check replay, role swaps and implicit setup with `cargo test -p dominion-lab`. |
| A local answer, undo or replay | `server/hub.rs` for admission, `server/hub/persistence.rs` for commits, `agent/table.rs` for the answer history, `engine/game.rs` for execution. | Read [recording and replay](docs/recording.md) before changing how play is saved or randomness is consumed. |
| Official games | [Official protocol](docs/code-map.md#official-protocol). `server/online/` connects **to** dominion.games. | `server/official_host/` goes the other way, serving Arena games to a compatible client. Check `online/catalog.rs` for the separate live and host pins. |
| HTTP, lobby, history or stats | [Server map](docs/code-map.md#server). `server/http.rs` routes to `server/arena/` and the hub. Wire types live in `protocol/{api,lobby,stats}.rs`. | `web/api.rs` and `web/lobby/`. Use `server/arena/history.rs` for finished games. Bump `STATS_VERSION` when changing what `extract` in `server/stats.rs` stores. |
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
  before changing callbacks. Acquire Arena state, then SQLite, then hub locks.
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
