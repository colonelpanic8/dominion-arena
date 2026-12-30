<h1 align="center">
  <img src="crates/dominion-web/assets/dominion-arena.svg" alt="Dominion Arena" width="420">
</h1>

Play [Dominion](https://www.riograndegames.com/games/dominion/) with people and AI.

Dominion Arena is a Rust workspace around one rules engine. It has a server where people,
bots and language models play each other, a web client modelled on
[dominion.games](https://dominion.games), a runner that seats models from Anthropic, OpenAI
and Google, a client that plays on dominion.games itself, and tools for studying how to
play. A public server runs at <https://dominion-arena.duckdns.org>. Accounts there are by
invitation, and anyone can watch.

Every expansion through Rising Sun is implemented, with the promos and the cards removed
in second editions. Arcana is unreleased: the cards previewed so far are in, and the rest
are placeholders. Possession is the one card left out on purpose.

## Try it

With Nix, start a server with the web client and open <http://127.0.0.1:7317>:

```sh
nix run github:colonelpanic8/dominion-arena#dominion-with-web -- serve
```

The table draws its own plain cards until you fetch dominion.games' card art into a local
cache:

```sh
nix run github:colonelpanic8/dominion-arena -- assets sync
```

From a checkout, `nix develop` (or direnv) provides the toolchain, and `just web-serve`
builds and serves the same thing. The commands below are written as `dominion`, which is
`cargo run -p dominion-server --` in a checkout.

## What you can do with it

| | Start with | Guide |
| --- | --- | --- |
| Play in the browser | `dominion serve` | [Web client](docs/web-client.md) |
| Let a model play over MCP | `claude mcp add --transport http dominion http://127.0.0.1:7317/mcp` | [Playing over MCP](docs/mcp.md) |
| Seat Claude, GPT and Gemini as opponents | `dominion agents` | [The server's agents](docs/agents.md) |
| Play a scored match of several games | **Play a match** in a table's options | [Matches](docs/lobby.md#matches) |
| Match coached agents against each other | **Coach's Pick** in the web client | [Coached series](docs/series.md) |
| Connect a bot you wrote | [`examples/bots/big_money.py`](examples/bots/big_money.py) | [Writing a bot](docs/bots.md) |
| Play on dominion.games without a browser | `dominion online mcp` | [Official backend](crates/dominion-online/README.md) |
| Play a seat, or a deck alone, in the terminal | `dominion play`, `dominion solo` | [Terminal](docs/terminal.md) |
| Test a ruling | `dominion scenario data/rulings` | [Scenarios](docs/scenarios.md) |
| Compare strategies on one kingdom with agents | `dominion study` | [Kingdom studies](examples/studies/README.md) |
| Simulate scripted policies, with no models | `dominion-lab simulate` | [Dominion Lab](crates/dominion-lab/README.md) |
| Benchmark models on Dominion decisions | `dominion bench` | [Benchmarks](docs/bench.md) |
| Use the engine from Rust | `dominion_engine::Game` | [Rules engine](docs/engine.md#using-it-as-a-library) |

## What's in the repository

The crates, from the rules up:

| Crate | |
| --- | --- |
| [`dominion-engine`](crates/dominion-engine) | The headless rules engine: every card, setup and scoring. A seed and the players' answers determine a game |
| [`dominion-knowledge`](crates/dominion-knowledge) | What a player can deduce about hidden cards, shared by the engine and the dominion.games client |
| [`dominion-protocol`](crates/dominion-protocol) | The types everything speaks: a seat's view, recorded events and the HTTP API. No engine, and it builds for wasm |
| [`dominion-agent`](crates/dominion-agent) | Hosts a game as `agent-view@2`: a legal view and numbered options per seat, plus recording and replay |
| [`dominion-online`](crates/dominion-online) | A client for dominion.games' binary protocol |
| [`dominion-server`](crates/dominion-server) | The `dominion` binary: the server, the agent runner and the command-line tools |
| [`dominion-web`](crates/dominion-web) | The browser client, in Dioxus |
| [`dominion-lab`](crates/dominion-lab) | Local experiments with partial, scripted policies |

And around them:

| Path | |
| --- | --- |
| [`data/cards`](data/cards) | Every card's text, cost and types, one JSON file per set. Compiled into the engine |
| [`data/rulings`](data/rulings) | Rulings written as scenarios and run as tests |
| [`protocol`](protocol/events.md) | The `dominion/events@1` specification and its example streams |
| [`examples`](examples) | A complete bot, and kingdom studies to copy |
| [`nix`](nix) | The NixOS module and its default agents |
| [`tools/parity`](tools/parity/README.md) | Scores our table against dominion.games' own client |
| [`tools/protocol-proof`](tools/protocol-proof/README.md) | Checks our codecs against the original client's code |
| [`tools/tla`](tools/tla/README.md) | TLA+ models of the server's state machines |
| [`design`](design/index.html) | A visual reference for [the design guide](DESIGN.md) |

Three sibling repositories complete it.
[dominion-playbook](https://github.com/colonelpanic8/dominion-playbook) has the strategy
guide the agents read and owns the `agent-view@2` schema.
[dominion-bench](https://github.com/colonelpanic8/dominion-bench) has the benchmark cases,
and [dominion-navigator](https://github.com/colonelpanic8/dominion-navigator) is a browser
extension that plays the same tool loop on dominion.games.

## Documentation

**Playing**

- [The web client](docs/web-client.md): the lobby, the table, watching
- [Accounts and the lobby](docs/lobby.md): tables, automatch, clocks, ratings, card pools
- [Playing over MCP](docs/mcp.md): the tools a model plays with
- [Sharing a seat with a model](docs/shared-seats.md): advice, handing over, asking it things
- [Transcripts, notes and usage](docs/transcripts.md): what agents say, and what they cost
- [Coached series and round robins](docs/series.md)

**Running a server**

- [Running a server](docs/server.md): every setting, saved games, NixOS, managing games
- [The server's agents](docs/agents.md): providers, isolation, strategies, T3 Code
- [Playing on dominion.games](crates/dominion-online/README.md): keeping official accounts connected
- [Serving the dominion.games client](docs/official-client.md)

**Building on it**

- [HTTP API](docs/http-api.md) and [writing a bot](docs/bots.md)
- [`dominion/events@1`](protocol/events.md): the recorded game format
- [Terminal](docs/terminal.md), [scenarios](docs/scenarios.md), [studies](examples/studies/README.md),
  [Dominion Lab](crates/dominion-lab/README.md) and [benchmarks](docs/bench.md)

**Working on the code**

- [AGENTS.md](AGENTS.md): where to change what, boundaries to keep, focused checks
- [Code map](docs/code-map.md): what each source file does
- [Rules engine](docs/engine.md): how it works and how to write a set
- [Recording and replay](docs/recording.md): the journal, snapshots, undo
- [Card knowledge](crates/dominion-knowledge/README.md) and [the design guide](DESIGN.md)

## Development

```sh
nix develop          # the toolchain (or direnv)
just                 # list the recipes
just check           # formatting, Clippy and every test, as CI runs them
just model-check     # the TLA+ models
```

Read [AGENTS.md](AGENTS.md) before changing code. It is written for people as much as for
agents.

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) at your option.

Dominion is a trademark of Rio Grande Games. This project is unaffiliated with them and
with dominion.games. Card art and sounds belong to their owners and are never part of this
repository.
