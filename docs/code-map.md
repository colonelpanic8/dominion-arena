# Code map

Paths start at the workspace root. Indented paths are relative to their crate or
the directory above them. See [AGENTS.md](../AGENTS.md) for workflows and tests,
[engine rules](engine.md) for card scripts and visibility, and
[recording](recording.md) for persistence and replay.

## Rules engine

```text
data/cards/<set>.json     card data, the source of truth
protocol/events.md        the `dominion/events@1` specification; its example streams in
                          protocol/examples/events/, generated (`just events-examples`)
build/commit.rs           the build scripts' commit and its time (`DOMINION_COMMIT`), from
                          git or the flake
crates/dominion-engine/
  build.rs                generates Card, Types, Set and the card table from data/cards
  src/card.rs             public card API: Card, CardDef, Cost, Kind, Types
  src/game.rs             Game state, queries, primitive state changes, scoring
  src/frame.rs            the effect stack; turn, play, gain, buy, draw, trash, ... frames
  src/trigger.rs          Occasion, Trigger, and the trigger window
  src/decision.rs         Decision, DecisionKind, Move, Opt, Response, validation
  src/setup.rs            GameConfig, setup, random kingdoms
  src/agent.rs            Agent trait, play() driver, View (one player's legal knowledge)
  src/event.rs            the public event log
  src/scribe.rs           logs what changed without an event: moves, counters, tokens
  src/cards/mod.rs        SetRules trait, dispatch, CardFrame and its helpers
  src/cards/<set>.rs      one module per set: its State, Rules and card scripts
  src/tests/mod.rs        engine tests, shared helpers, the random-game fuzz test
  src/tests/fuzz.rs       fuzz harness: kingdom families, oracles at every decision
                          (more games: FUZZ_SEEDS; switches in its module docs)
  src/tests/fuzz/unused.rs  games played twice in step, once with unused landscapes added
  src/tests/<set>.rs      each set's card tests
  src/trace.rs            opt-in id-level trace of card moves, shuffles and reveals
  src/journal.rs          opt-in ordered record of everything that changes on the table:
                          the trace with each move's verb, the log's entries in place,
                          turns, phases, counters
  src/knowledge.rs        per-player perfect-recall knowledge built from the trace
  src/chance.rs           sites of random choices and the outcomes supplied on replay
  src/position.rs         PositionTemplate builds mid-game positions for sampling
  src/stage.rs            Stage: a position named by hand, for testing rulings
crates/dominion-knowledge/
  src/lib.rs              Mind tracks groups of indistinguishable cards and constraints
                          shared by the engine and the official client. Each adapter
                          decides what was observed and when cards mix.
```

## Protocol and local seats

```text
crates/dominion-protocol/ serde types of agent-view@2, the HTTP API (`api`; accounts and the
                          lobby in `lobby`) and the asset manifest; engine-free, builds for wasm
  src/view.rs             AgentView, decisions, answers and log entries
  src/transcript.rs       agent activity shared by runner, server and UI
  src/contract.rs         what every producer of a view keeps beyond the schema: zone names,
                          landscape kinds, piles out of the Supply and face down, counts
                          that add up, a decision's groups told apart by their prompts,
                          notes counting only tokens, table extras saying no more than the
                          view (score parts that come to its VP). The engine's projection
                          and the dominion.games
                          reducer (`dominion-online`) are both tested against it; a view
                          convention goes here before either producer or the client relies
                          on it
  src/events.rs           serde types of events@1 and `Table`, the fold of a stream
  src/stats.rs            advanced Dominion statistics types (`StatsQuery`, `GlobalStats`,
                          `PlayerStats`, `GameShapeStats`, `PlaystyleStats`, `CardStat`)
crates/dominion-agent/    the dominion/agent-view@2 protocol: Table, projection, text
  src/project.rs          seat projection, questions, options and log text
  src/turns.rs            turn spans and summaries from the projected log
  src/from_view/          Determinizer samples playable positions consistent with a
                          seat's view at a phase-level turn decision
  src/replay.rs           replays an events@1 stream through the engine, checking each event
  src/events.rs           `Recorder`: a game's events@1 stream from the engine's journal
  src/table.rs            `Table`: a hosted game, its answers (for undo) and, made with
                          `new_recorded`, its recorded stream (`Recording`: on, or stopped
                          for good and why; saved with `RECORDING_VERSION`)
  src/recording.rs        a recorded stream as bytes: its header, the `Encoding`s (JSON Lines,
                          CBOR), reading one back
  protocol/               the vendored JSON Schema (`just sync-protocol`)
  examples/record_cost.rs what recording costs a long 4-seat game, per answer and on disk
  tests/spec_examples.rs  protocol/events.md held to the code: generates its examples and
                          checks them, its quoted events and that it names every type and
                          field of the protocol's events module
  tests/support/          the scripted seats the fold test and the example generator share
```

## Local policy experiments

```text
crates/dominion-lab/      local two-player policy experiments over CLI and MCP stdio
  src/spec.rs             requests and frozen setup
  src/model.rs            plans, per-case simulation, answers and hidden-sample replay
  src/policy.rs           seat-view Rhai interface and public history
  src/store.rs            immutable plans and atomic case files
  src/lib.rs report.rs    scheduling, resumption, timeline, export and paired scores
  src/audit.rs            inspect recorded answers to locate choices for paired forks
  src/main.rs mcp.rs      CLI and stdio transports
```

## Official protocol

```text
crates/dominion-online/
  src/catalog.rs          pinned bundles and card ordinals. VERSION is for Arena hosting,
                          LIVE_VERSION for the upstream connection.
  src/transport.rs        client WebSocket and binary messages
  src/wire.rs             wire primitives
  src/model.rs            raw server state, before visibility filtering
  src/questions.rs        question trees and answers by position
  src/knowledge.rs        observed identities mapped to private tracking slots
  src/reducer.rs          ordered inputs to the seat view, decision and visible log
  src/record.rs           record::Input and Reducer::feed for official replay
  src/server.rs           codecs for an Arena attachment
  tests/                  lifecycle_codec, server_codec and attached_receiver
```

## Server

```text
crates/dominion-server/   the `dominion` binary: MCP server (rmcp, axum), terminal client,
                          and solo games kept in files (`solo.rs`)
  src/main.rs             CLI dispatch
  src/config.rs           settings and paths
  src/lib.rs              serve, routers and background tasks
  src/hub.rs              the games: tables by id, seat tokens, each game's `Meta` (where it
                          came from, the accounts playing it, rated / watchable / timed /
                          its undo rule, what played its agent seats), who is connected,
                          forfeits, undo requests and the callback when a game ends
  src/hub/persistence.rs  snapshot publication and recovery (`commit_meta`, `retry_snapshots`),
                          event files (`write_events`, `stream_state`) and backfill validation
  src/blocking.rs         bounded blocking work for HTTP and Arena MCP. An MCP wait
                          releases its slot until the tool can run again
  src/arena/              who is playing (docs/lobby.md); its lock order
                          is in mod.rs
    mod.rs                `Arena`: state, the lobby snapshot, the sweep that runs every 5 s
    db.rs                 the SQLite database of accounts, sessions and records: the only
                          place they are kept (`state` in mod.rs holds what is live).
                          One connection writes; reads use `Db::reader`, which never
                          waits for a commit to sync
    accounts.rs           accounts, passwords, sessions, bots and their API keys
    invites.rs            the `admins`' invite codes, each registering accounts even where
                          registration is closed
    tables.rs matching.rs lobby tables; the automatch queue, and the card pool a match is
                          dealt from (`deal`)
    agent_cards.rs        the cards the server's agents don't play
    chat.rs records.rs    chat channels; finished games' records, ratings, leaderboard;
                          `ArenaRecords`, the history's source of Arena's own games; what
                          played each seat, kept in its record (an agent's `AgentRun` as
                          its runner reported it, else its setup as last offered; a bot's
                          owner) and shown as `PlayedBy`
    pool.rs               the configurable leaderboard catalog and rated deal permissions,
                          which card pool (`Pool`) a game is in, from the cards it could be
                          dealt (`of`, `of_table`), and who can be rated in one
                          (`open_to`). Decided when a game is made and kept in its `Meta`
                          and record; `of_dealt` judges a finished game by its cards
    rerate.rs             importing legacy ratings at startup
                          (`sort_past_games`); voiding rated games (`dominion games void`):
                          their records marked voided and taken off their players' tallies, every rating worked
                          out again from the rated records left, refused unless the
                          records as they stand give the ratings kept; `--record-only`
                          marks games voided before records kept it; rating unrated or
                          voided games (`dominion games rate`), token seats given accounts
    transcripts.rs        validates uploads and serves transcript pages
    assessments.rs        how the models in running games judge their games, read on from
                          their transcripts for `/api/assessments`
    official.rs           the official accounts as the lobby lists them; their finished
                          games' records (no rating or tally), `OfficialRecords`
    history.rs            the history read model: `/api/history` and players' pages read
                          finished games only through it, as `PastGame`s, merged and
                          filtered over its `GameSource`s (one per place games are kept),
                          and a player's record against each opponent (`head_to_head`).
                          All sources order by end time descending, then ID ascending.
                          Pass both cursor fields onward even after an empty filtered page
    bots.rs               players' own bots, connected with their API keys (`docs/bots.md`):
                          who may play each, its seats booked and those it is told of
    house.rs              the server's own agents: their accounts, the runner connected,
                          its jobs (every seat they hold in a running game, sent when they
                          change), each player's agent seats a day, and the agent
                          games an account `agent_limits` names (with its bots) has at once
    matches.rs            table matches (docs/lobby.md): the API and the driver
                          (`drive_matches`, every second) that hosts each game when it is due.
                          A match is saved in the database before every step and its table is
                          rebuilt from it after a restart. Its games carry `Meta::match_game`,
                          by which one made just before a crash is found again. The score is
                          always added up from the games' results
    series.rs             coached series (docs/series.md): the API and the driver
                          (`drive_series`, every second) that takes each from picking to
                          briefing to playing, saved before every step and safe to repeat.
                          Its games carry `Meta::series`, by which one made just before a
                          crash is found again
    series/state.rs       a series as saved, its stages and score
    series/round_robin.rs schedules and scores the event. Each new round and its series
                          are saved in one transaction. The series supply live results
    series/scout.rs       a coach's view of the event's other games, without coaching material
    series/study.rs       coaches between their picks (`study.md`): when each is woken by a new
                          job, the games it may watch and the plan it leaves for its next
                          pick. The wakes are kept in memory, the plan and notes saved
    series/board.rs       a pick checked, dealt at random or shown
    series/coach.rs       what a coach is told (`coach.md`) and what its tools do
                          (`coach_tool`, called over HTTP with its stage's token)
    series/tools.rs       those tools as a model is offered them, for the runner
    series/store.rs       series, round robins and their contestants' ratings in the database
  src/rating.rs           Glicko-2 (pure)
  src/limits.rs           token-bucket rate limits (pure)
  src/model_control.rs    a seat a person and a model share (`ModelControl`): who holds it,
                          the model attached to a person's seat, when it owes its holder a
                          note (`Moment`, `wants_advice`) and the notes, the runner's
                          analysts' among them (`helper_note`), and what its model is
                          asked on the side while it plays (`Aside`: kept here, answered
                          by whatever runs the model through the `aside` tool, the model
                          at the table told nothing; an answer's `suggestion` reaches
                          it only as a `Prompt` a person sends). Each backend keeps the seat
                          (`SharedSeat`: Arena's `hub/model.rs` in a game's `Meta`, an
                          official account's `online/hosted/model.rs` in
                          `shared-seat.json`); what is done with one (`direct`, `write`,
                          who may answer: `turn`, what its model is told: `advising`) is
                          written here once, and a rule for shared seats goes here, never
                          in a backend. Each backend says what a caller may do with a seat
                          (`Standing`; `ModelSeat::can_hold`, `attach`, `own`), so the
                          client never asks which backend it has. `Seat::model` marks the
                          attached model's own token, and `Hosted::turn_of` is the hub's
                          one gate on who may answer
  src/house.rs            the agent socket: the runner's messages and the server's end
  src/control.rs          the control socket: `dominion games` lists and retires hosted
                          games, voids finished rated games and drains official accounts
                          before a restart
  src/backfill.rs         `dominion games backfill`: streams for games saved before they
                          were recorded, replayed from their answers and checked against
                          the snapshot, each naming the history it was built from;
                          offline, under the state directory's lock
  src/runner.rs           `dominion agents`: offers the agents, keeps a `claude -p` /
                          `codex exec` or T3 Code conversation playing each job's seat
  src/runner/provider.rs  player and analyst adapters
  src/runner/direct.rs    direct providers' shared tools, prompt delivery, nudges and debriefs.
                          The seat's advertised game tools also govern dispatch. A
                          provider talks to any `Conversation`: a seat's (`Direct`) or a
                          coach's
  src/runner/coach.rs     a series' coaches: one conversation for each stage, told or started
                          over when its time runs out
  src/runner/strategy.rs  opening and timing policy
  src/runner/analyst.rs   analyst advice and delivery
  src/archive.rs          local record of a runner attempt and its tool calls
  src/transcript.rs       turns runner activity into entries for publication
  src/runner/aside.rs     questions asked of a seat's model on the side, answered beside
                          its game: put to a copy of a direct API player's last request
                          (`Fork`, the same prefix, so the prompt cache serves it; a
                          tool call is refused), or for a native harness to a fresh
                          conversation given the player's record (`record`, from its
                          archive). Published to the transcript once the game is over
  src/runner/clock_guard.rs  each timed seat's clock guard: the least answer, logged as
                          the harness's, to a decision still open at the bank's margin
  src/catalog.rs          the models the runner offers: read from each provider's catalog
                          (`[[catalogs]]`), an agent per model and effort, profiles in place
  src/harness/            native CLI agents (Claude Code, Codex, Antigravity): one process per
                          seat under bubblewrap; `sandbox.rs` is its network namespace, the
                          allowlisting proxy and `dominion sandbox-forward`
  src/openai.rs           the Responses API, streaming and pruning old game results
  src/anthropic.rs        the direct Anthropic agent: the Messages API, the same tools, an
                          append-only history the API clears old game results from
  src/usage.rs            a direct agent's tokens over its game and how much of them the
                          prompt cache served: its archive's `direct_summary`. Whatever
                          takes something out of a direct agent's conversation rewrites
                          the cached conversation, so it waits for `context_tokens`
  src/external.rs         `program = "external"`: a bot of its own, started per seat with the
                          seat's token, playing over the HTTP API
  src/t3.rs               T3 MCP client bridge: per-seat conversations, game tool calls,
                          OAuth sign-in
  src/scenario.rs         rules scenarios (docs/scenarios.md): a staged position, steps from any
                          seat, checks and the whole table after; `dominion scenario`, MCP
                          `run_scenario` and `tests/rulings.rs` over `data/rulings`
  src/solo.rs             `dominion solo`: a game kept in a file, its other seats idle
  src/study/              `dominion study` coordinates kingdom experiments from the CLI.
                          `rounds.rs` collects proposals and critiques through `research.rs`,
                          `deliberation.rs` selects matchups, `verify.rs` checks solo scripts
                          and `games.rs` runs paired Arena games. `journal.rs` keeps the
                          local evidence used for resuming and `report.rs` exports it.
  src/stats.rs            per-game `GameActivity` extraction from `dominion_engine::Game` and
                          aggregation over the history read model (`PastGame`) for `/api/stats`
                          (`/summary` and `/cards` serve its two halves),
                          `/api/users/{name}/stats` and `/api/dominion.games/{name}/stats`.
                          `Arena::index_game_stats` retries missing, unreadable and invalid
                          snapshots on the next run, including older skipped rows
  src/stats/actions.rs    own-turn Action distributions, patterns, greening and two-player
                          matchups, derived at query time from cached turn counts
  src/stats/flow.rs       turn output from validated events, History patterns and highlights
  src/stats/economy.rs    Buy balances and gains by turn and game progress
  src/bench/              `dominion bench`: dominion-bench's benchmarks
                          (docs/bench.md), asking models through the harnesses and direct
                          agents above (`backend.rs`); a CLI answer whose shape is set
                          (`Harness::output_schema`) or that reads only the playbook
                          (`allow_playbook_tools`) goes through the same sandbox
    kingdom.rs eval.rs    kingdom-analysis cases checked, their blind briefs (the cards'
                          text and what they bring in, from `Card::related` and
                          `uses_pile`), sandboxes and evaluations across playbook revisions
    playbook.rs           a playbook at a git revision or its working tree; the path a
                          read named, with `.agents/skills` and `.claude/skills` read as
                          `skills` (what git keeps)
    decision/             decision points captured from a runner archive in every
                          runner's form (`capture.rs`), as `decision-bench@1` (`ir.rs`);
                          counterfactual patches (`transform.rs`: a read made again at its
                          lines, a direct agent's by its own `read_file`); grading and
                          reports (`grade.rs`)
  src/client.rs           `dominion play`: a seat in the terminal, over MCP
  src/presets.rs          featured pools offered by name (`GET /api/presets`)
  src/steps.rs            named steps (`play A, B; treasures; buy C; next`) for solo and the
                          MCP `steps` tool
  src/setup_cards.rs      what a finished game was set up with besides its Kingdom piles
                          and landscapes (Platinum and Colony, Shelters, Heirlooms, ...),
                          read from its view: kept in its record for the history
  src/store.rs            the state directory: its lock, a JSON file per game written
                          atomically and durably (the directory synced too), each game's
                          event stream appended to, or marked incomplete (or stale, a
                          reconstructed one of a history the game no longer has)
  src/http.rs             the HTTP API (/api), asset cache (/assets) and web client routes
  src/mcp.rs              the MCP tools, one `Session` per MCP session
  src/mcp/browse.rs       tools to browse history, statistics, the lobby and chat
  src/mcp/inspect.rs      `game_transcript`, `game_watch` and `game_recording`
  src/mcp/play.rs         dominion/play@1 arguments and presentation. `NotesAsked`
                          tracks which notes this session asks for. The runner
                          publishes the notes in its transcript.
    seat.rs               `PlaySeat`: how a backend's seat is observed, answered and
                          waited for (Arena's hub: `ArenaSeat`; an official account:
                          `online::mcp::Session`), and `Play`, the tools over any of
                          them. A check, result or error of state / step / wait / cards /
                          log / turns / play_treasures goes here, never in a backend
    conformance.rs        both backends' seats held to the same contract
  src/official_host/      this server as a dominion.games server, for its client and ours
    projection/boards.rs  one game drawn from both producers' views: the engine's, and the
                          reducer's of the game as this transport projects it. Random games'
                          piles and landscapes must come out alike on the table's board,
                          but for its `KNOWN` list (each to fix, and taken off once fixed);
                          `BOARD_SEEDS` plays more. A view the table reads one way for one
                          producer only shows up here
  src/online/             dominion.games played through `dominion-online`: `runtime.rs`
                          keeps an account's connection, `hosted.rs` serves it from
                          `dominion serve` (watching as a `SeatView`, management;
                          `hosted/feed.rs`: a watcher's `events`, the log's changed
                          end only after the first),
                          `mcp.rs` its MCP session, `recordings.rs` each game the
                          client was fed (`dominion_online::record::Input`) and its
                          replay at any step
```

## Web client

```text
crates/dominion-web/       the browser client (Dioxus 0.7, `web` feature for wasm32); depends
                          only on dominion-protocol (engine crates are dev-dependencies)
  build.rs                the commit and its time that the About tab shows:
                          from git, or from the flake (its source has no .git)
  src/app.rs              routes and application context
  src/api.rs              typed client for /api and the SSE change feed
  src/account.rs          browser account state from the server session cookie
  src/platform.rs         browser APIs and their native test substitutes
  src/session.rs          seat tokens held in localStorage
  src/cards.rs            /api/cards data by name (provided as `app::Cards` context)
  src/assets.rs           /assets/manifest.json and the card fonts (`use_assets()`); absent cache is fine
  src/card/               the card renderer: CardView / CardBack / CardHover at Full, Mini, Micro
    text.rs               official text -> lines of styled words and icons (pure)
    fit.rs                word wrapping and font-size fitting in card-width units (pure)
    layout.rs             where things sit on a card, as fractions of its size (upstream's boxes)
    measure.rs            text widths: canvas in the browser, an estimate natively
  assets/cards.css        card styles (cqw units; images through --dc-* variables)
  src/gallery.rs          /gallery: every card through the renderer, with filters
  src/lobby/stats.rs      /stats (global overview, card meta explorer, player/agent comparison)
                          and the Stats pane tab on players' profile pages
  src/matches.rs          table matches: the strip over a game with the match's score and the
                          way on (`Strip`, `Onward`), what holds up its next game (`Between`)
                          and the match's page at `/match/<id>`
  src/lobby/series.rs     Coach’s Pick format tabs, setup and contestant names (`Shown`)
  src/lobby/series/round_robin.rs
                          events, live standings and the round-by-round schedule
  src/lobby/series/page.rs
                          a series' page: the lead by round, both coaches' briefs on each
                          kingdom, and how agents' Markdown is laid out (`Prose`)
  src/lobby/stats/actions.rs
                          Action, coin and gain curves by progress or turn, examples and
                          comparisons against the field
  src/lobby/stats/profiles.rs
                          filtered playstyle map, profile rules, three-player comparisons,
                          example games, percentile fingerprints and Action frequencies
  src/online.rs           an official account's game watched at /online/<id>: a source
                          of `GameCtx` for the same `GameShell`, giving its owner the
                          game's connection (`RunningRows`, in the Game tab), resigning
                          and stopping its agent (`Powers`); its owner's panel on the
                          Automatch tab (the dominion.games box) and rating (Account tab)
  src/rating.rs           ratings drawn in full (assets/rating.css): Glicko-2 and dominion.games
                          levels as their numbers, a bell curve of the uncertainty, history,
                          win chances; a player's page, the Account tab and the table's
                          ratings window (`SeatRating`, from `GameMeta::ratings` /
                          `online_ratings`) use it
  src/game/state.rs       the game page's model (view, version, log, `meta`, chat),
                          selection -> Answer. Arena uses `apply`. Official games use
                          `apply_whole` or `apply_tail` for incremental log updates.
  src/game/mod.rs         `GameCtx`: a game as every source provides it (state, answer,
                          resign, say, and `Offers`: the chat and transcript it has), and
                          `GameShell`, the one page all of them are shown through (the
                          table, with what the game is in its column's Game tab, or
                          `GameBar` over the plain page). A source adds only what it
                          alone has (`Powers`: resigning a game shown without a seat,
                          `Standby`); a page feature goes in the shell, read from
                          `GameCtx`, never in one source's page. GamePage, this server's games: the
                          seat shown (one held here, else the account's from
                          `/api/me/games`, a model's the account holds, else none:
                          watching), keeping state current (the
                          feed for the game and its chat), `use_forfeit`, the notice when
                          the game waits on a seat nobody has joined
  src/game/meta.rs        what `SeatView.meta` makes the page say: the account on a bar,
                          the deciding seat's time, how the game ended (pure)
  src/game/chat.rs        the game's chat (`game-<id>`): the column's Chat tab, and on the
                          plain page; what was said since it was last in view
  src/game/model.rs       a seat shared with a model (docs/shared-seats.md):
                          `Models` (in `GameCtx`) keeps the game's such seats and tells the
                          state who answers the seat shown (`state::Hold`); `SeatPane`
                          lists every such seat the viewer may see, their own first
                          and marked, each with who plays it (`standing`, pure), and
                          is everything done with the one picked: its switch
                          (`switch`, pure: its model, the viewer,
                          and nobody where the source can stop its agent, `Standby`),
                          the notes for whoever holds it or what its model was told,
                          the line to it (which, while its model plays and answers
                          them, also asks it on the side: `Asides`), an agent to
                          advise the viewer at a seat
                          with none or to play it. It is the column's Seat tab
                          and a tab of the plain page's `Aside`; `HeldNotice`. Whoever
                          holds a seat plays it on the table from that seat's view, the
                          decision coming with its `ModelSeat` (`Models::answer`)
  src/follow.rs           `/watch/<one>/<two>`: the game two players are in, then each new
                          one (`next_game`), under the score of those played in a row
                          (`Run`); `Strip`, `Next` and `FollowRow`, its parts on the
                          game page
  src/game/menu.rs        leaving a game (`Leave`: Resign, Lobby) and the question before
                          resigning
  src/game/score.rs       where a player's VP come from, line by line (pure): the server's
                          reckoning (`PlayerTable::score`, the engine's `score_parts`), else
                          worked out from the cards known to be owned. The VP windows and
                          the score screen draw it
  src/transcript.rs       agents' transcripts: `use_feed` (loaded, then followed), the pane
                          of the column's Agents tab, the dialog over the game,
                          `/game/<id>/agents`; `AgentNotes`, over the pane: a card an
                          agent, in the colour of how it now judges its game, with its
                          assessment (and its assessments charted across the turns, each
                          in its colour), plan and last move's why, every one with its
                          turn and the earlier ones folded under it; its analyst’s full evaluations
                          and the player advice’s delivery (transcript/analyst.rs); in a game looked
                          back at (`Offers::looking_back`: a replay), what they had said
                          at the point shown
  src/notes.rs            what agents said with their moves (`step`'s `why`, `plan`,
                          `standing`, `read`), placed at the log line each move made,
                          from the move on and not only once that line reaches the
                          transcript (`Notes`, pure, folded from the transcript's notes
                          page; what a model wrote before a move stands in for a missing
                          `why`); `Turns`, the game's turns read from its log, says which
                          turn a note is from and how long ago that is; `Notes::before`,
                          the notes as they stood at a point of the log;
                          `use_notes` keeps a game's in `GameCtx::notes`, which the log's
                          marks and `AgentNotes` read
  src/game/undo.rs        the Game tab's Undo row (`GameState::may_undo`: a seat of the page's
                          own or one it holds); the undo request waiting: withdraw yours,
                          allow or refuse another's
  src/game/replay.rs      `/game/<id>/replay`: a finished game on the table at any answer, stepped
                          or played through, as everyone or one seat saw it, its controls
                          under every tab of the column; the Agents tab has the agents'
                          notes as of the step shown
  src/game/plain.rs       the plain text-and-buttons page and `DecisionControls`
  src/game/interaction.rs where each option is answered on the table (`Target`, `Place`),
                          "Play Treasures" (`TreasureRun`)
  src/game/board.rs       a view arranged for drawing: piles, players, stacks, status.
                          `you` is the seat's own player and nobody for someone watching:
                          draw `front()` (then the first player) and `others()`;
                          `with_meta` adds the accounts and how the game ended. The back
                          under a pile of different cards is the table extras' `shadowed`,
                          which each producer says from the cards it knows in the pile
                          now, never read from the pile's recipe
  src/game/counts.rs      card counts by player for the table and lobby
  src/game/card_order.tsv card names in official client order, used by board::id_order
  src/game/sort_groups.tsv  dominion.games' hand-sorting group of each card it has (client
                          2.3.7), which `board::sort_group` reads; a card it lacks is judged
                          from its text
  src/game/table/         the graphical table, dominion.games' layout and behaviour; the game
                          page's default view (Plain is a toggle)
    mod.rs                `TableGame`, `TableCtx` (selection, study view, windows, keys,
                          the Autoplay Treasures run), `Mark`: how a card takes part in a
                          decision and the colour of its border
    model.rs              each target's `Spot` on the table; play area this turn / earlier (pure)
    motion.rs             cards seen moving: DOM snapshot before a view change, ghosts after
                          it (`moves`) with dominion.games' per-destination scripts and
                          Animation Type timings, queued across changes as its
                          AnimationDirector queues them; no shuffle animation
    sound.rs              your-turn and end-of-game sounds when dominion.games plays them
    fates.rs              Boons and Hexes being received, in a window as dominion.games
                          shows its Reveal zone: those out with a player now (the table
                          extras' `fates`), and for a moment those the log says were
                          received since the last view
    layout.rs             every zone's box from the window size, in dominion.games' vh/vw
                          rules: basic columns, the kingdom grid (its `Layout` step for
                          step), rows, windows (pure)
    pieces.rs             `TableCard` (action-coloured border, crosses, counts, plus, All),
                          badges, `CardName`, the study view
    supply.rs players.rs prompt.rs side.rs   Supply and tabs; player bars, peeking opponent
                          piles, play row, your hand and piles; status bar, buttons, decision
                          window; the right-hand column (`side::Column`: a strip of tabs
                          and the one picked at the column's whole height: the log with
                          the "more" panel and Decks under it, the chat, the
                          shared seats, the agents' transcript, the Game tab with what
                          the game is, the view, the sound, Undo and the ways out; a tab does
                          one thing, and a new control goes in the tab whose thing it
                          is), game end and score screen. Someone
                          watching sees the first player's area with hands face up; deck
                          clicks show composition by zone, using the viewer's knowledge,
                          and the zones it can't see into as one (`PlayerEntry::rest`)
    score.rs              the VP windows: one player's beside their bar, shown while the
                          pointer is over the bar's VP shield and kept by a click on it
                          (as tabs show their windows), and every player's side by side
  src/game/wording.rs     dominion.games' prompts and button names for a decision (pure)
  src/game/question_prompts.tsv  dominion.games' short prompt for each of its question ids
                          (client 2.3.7), which `wording` looks a card's question up in
  assets/table.css        table styles: the frame from --u, the middle row and hand from layout.rs
  src/game/entry.rs       log entries parsed back from their text in every form the agent
                          log writes them (pure); what logfmt and moves read
  src/game/logfmt.rs      the log in dominion.games' wording: initials, card lists with
                          articles and plurals, merged runs, turn headers, depth
  src/game/moves.rs       which cards moved where between two boards, from the log and the
                          boards (pure); ghosts summarising them
  tests/table.rs          those models and the table's spots property-tested over random games,
                          a watcher's view (`Table::watch_view`) among the seats'; every
                          log entry of random games read by a rule in entry.rs
  tests/moves.rs          move inference over random games (each seat's boards and a
                          watcher's), and hand-checked steps
  src/lobby/              the lobby, dominion.games' layout and behaviour
    mod.rs                `LobbyCtx`, app-wide: `GET /api/lobby` kept current over its feed,
                          the rules of the table you sit at (the host's working copy, sent
                          to the server once the editing pauses; the server's for everyone
                          else), seat tokens held or handed out; `LobbyWatcher` goes to a
                          game your table or search started; the frame and tabs, who is
                          signed in, toast, tooltips, fieldsets, rows, switches
    rules.rs              a table's rules (`TableRules`) to and from the server's
                          `TableSpec`, kingdom text, the selector's search, the seats as the
                          host changes them, what a table waits for (pure)
    store.rs              conveniences in localStorage: the last rules hosted, the last
                          kingdom, the token seats played at this screen, the last search
    my_table.rs           My Table, the server's table: Kingdom Options and Game Options
                          (the host edits, the others read), Players (accounts, token
                          seats, the server's agents, which anyone at the table who may
                          seat them picks in an open seat, open seats, those watching),
                          the table's chat, Ready (Start for a host watching), Spectate /
                          Sit Down and Leave Table;
                          while its game runs, that game locked, with the seat links of the
                          tokens handed out. Shared with the score page
    agent_picker.rs       one of the server's agents picked by model, then effort
    seat_link.rs          a seat handed out: its agent line, link, token, copy buttons
    selector.rs           "Select Cards", the card selector
    account.rs            `SignIn` (log in, register, play as guest) and the Account tab:
                          keeping a guest account, the password, bots and their keys,
                          an admin's invite codes (`/invite/<code>` fills one in)
    avatar.rs             accounts' pictures (`Avatar`: the picture, else the initial), the
                          signed-in account's card under the tabs, the Account tab's picture
    chat.rs               a chat channel (the lobby's, a table's)
    home.rs               Automatch: the search, Bot Game (a search for agents, with the
                          server's agent to play when none answers, or two of the
                          server's agents to watch play each other), Create
                          Table, Join a Seat, the lobby's chat
    tables.rs             Tables: `listing` (pure) of the lobby's tables, the games
                          without one and the official accounts' running games, with
                          Join / Open / Play / Watch
    assessments.rs        a model's view of its own game on Tables: `Lean`, the gauge on its
                          seat, and `Outlook`, the chart and notes beside the hovered cards
    pools.rs              the admin editor for leaderboards and their card pools
    coverage.rs           the Leaderboard tab's Cards board: how much of each expansion the
                          bots and agents play
    leaderboard.rs        the Leaderboard tab, its boards (`Board`) each at an address of
                          its own, and a player's page (`/user/:name`): their
                          profile in a tab beside their games (the left pane is one or
                          the other), with the names they played under on
                          dominion.games; a dominion.games player's page
                          (`/dominion.games/:name`): who here played as that account, or
                          their record against us, over their games. A dominion.games
                          seat's name leads there wherever games are listed, its caption
                          to the account behind it
    history/turns.rs      own-turn chart, gains by source and per-turn card details
    history.rs            History: finished games (filtered by where, whose, rated, a
                          name) beside the picked one's sheet (kingdom, standings, Review
                          game, Replay, Play this kingdom); `GameBrowser`, shared with a
                          player's page, which lists its games the same way: a rail of
                          how each ended (its last turn, whose it was, how long it took,
                          why it stopped, a three-pile ending's emptied piles as cards
                          while hovered), players in seat order either side of the
                          boxed score (rated or not over it, where it was played under
                          it, the kingdom while hovered), the first on the left, the
                          winner crowned, each name with an icon (a person, a bot, a token, an agent's maker's logo),
                          a caption of what played it (`PlayedBy`) and its rating, with
                          its card while hovered; on a player's page the
                          sheet's pane has a Head to head tab (`Rivals`), whose pick
                          narrows the games to those against that opponent
    cardlists.rs          Cardlists: the account's Banned list
    about.rs              About: the commit and time of this page's build and of the
                          server's (`/api/version`), and when the server started
    who.rs                who played a seat, the same wherever a player is shown: `Face`
                          (a picture, else what played it on a disc), `SeatIcon` (that
                          mark alone, inline with text), the caption, an agent's maker,
                          model and effort in words
    online_board.rs       the Leaderboard tab's dominion.games pane: dominion.games' own
                          leaderboard (`/api/online/leaderboard`, read through an official
                          account by `hosted.rs`), by rating type
  assets/lobby.css        lobby styles, in dominion.games' vh/vw
  assets/tokens.css       shared design tokens (see DESIGN.md)
  tests/lobby.rs          table rules and specs against the engine's cards, seats, the
                          Tables listing
  tests/style.rs          the stylesheets held to tokens.css
```

## Deployment and tools

```text
nix/module.nix            `nixosModules.default`: `services.dominion`, the server and its agents as
                          system services
nix/agents.nix            the agent profiles the module offers by default
nix/catalogs.nix          provider catalog settings
tools/finalize_web.py     final script and preload URLs after dx build
tools/import_cards.py     one-off importer that produced data/cards (kept for reference)
tools/parity/             `just parity`: our table scored against dominion.games' own 2.3.7
                          client drawing the same Arena games (see its README)
tools/protocol-proof/     the original client's parsers and serializers run offline against
                          our codecs (see its README)
tools/tla/                `just model-check`: TLA+ models of the server's state machines, mapped
                          to the Rust that implements them (see its README)
data/rulings/             rulings as scenarios (docs/scenarios.md)
examples/bots/            a whole bot in one file (docs/bots.md)
examples/studies/         kingdom studies to copy (see its README)
design/index.html         visual reference for DESIGN.md
```
