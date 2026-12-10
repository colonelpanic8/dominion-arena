# dominion-engine

A headless Rust rules engine for Dominion: every card from every expansion but
Possession, played exactly by the current rules (second editions / Dominion Online, plus
the cards removed in second editions). It ships no bots and no UI; anything that plays
implements `Agent`.

## Checks

From the repo root (direnv loads the Nix dev shell; otherwise prefix `nix develop -c`):

- `just check`: fmt-check, clippy `-D warnings` (and dominion-web for wasm32), tests.
- `just web-build` / `web-serve` / `web-dev`: build, serve or hot-reload the web client.
- `just fmt`: format Rust and `flake.nix`.
- Nix: `packages.default` is `dominion`, `packages.web` the client (dx in the sandbox,
  with wasm-bindgen pinned to the crate's version), `packages.dominion-with-web` the binary
  wrapped with `DOMINION_WEB_DIR`. Bumping wasm-bindgen means bumping both the crate pin
  and `wasm-bindgen-cli_*` in `flake.nix`. `nix flake check` builds all but the wrapper.
- Focused: `cargo test -p dominion-engine tests::<set>`.

## Layout

```
data/cards/<set>.json     card data, the source of truth (see "Card data")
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
crates/dominion-protocol/ serde types of agent-view@2, the HTTP API (`api`; accounts and the
                          lobby in `lobby`) and the asset manifest; engine-free, builds for wasm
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
crates/dominion-server/   the `dominion` binary: MCP server (rmcp, axum), terminal client,
                          and solo games kept in files (`solo.rs`)
  src/hub.rs              the games: tables by id, seat tokens, each game's `Meta` (where it
                          came from, the accounts playing it, rated / watchable / timed /
                          its undo rule, what played its agent seats), who is connected,
                          forfeits, undo requests; calls back when a game ends; every change
                          committed by saving its snapshot first (`Hub::commit`), each game's
                          recorded stream kept in step with it (`Hub::write_events`,
                          `stream_state`)
  src/arena/              who is playing (README "Accounts and the lobby"); its lock order
                          is in mod.rs
    mod.rs                `Arena`: state, the lobby snapshot, the sweep that runs every 5 s
    db.rs                 the SQLite database of accounts, sessions and records: the only
                          place they are kept (`state` in mod.rs holds what is live)
    accounts.rs           accounts, passwords, sessions, bots and their API keys
    invites.rs            the `admins`' invite codes, each registering accounts even where
                          registration is closed
    tables.rs matching.rs lobby tables; the automatch queue
    chat.rs records.rs    chat channels; finished games' records, ratings, leaderboard;
                          `ArenaRecords`, the history's source of Arena's own games; what
                          played each seat, kept in its record (an agent's `AgentRun` as
                          its runner reported it, else its setup as last offered; a bot's
                          owner) and shown as `PlayedBy`
    rerate.rs             voiding rated games (`dominion games void`): their records marked
                          voided and taken off their players' tallies, every rating worked
                          out again from the rated records left, refused unless the
                          records as they stand give the ratings kept; `--record-only`
                          marks games voided before records kept it; rating unrated or
                          voided games (`dominion games rate`), token seats given accounts
    official.rs           the official accounts as the lobby lists them; their finished
                          games' records (no rating or tally), `OfficialRecords`
    history.rs            the history read model: `/api/history` and players' pages read
                          finished games only through it, as `PastGame`s, merged and
                          filtered over its `GameSource`s (one per place games are kept),
                          and a player's record against each opponent (`head_to_head`)
    house.rs              the server's own agents: their accounts, the runner connected,
                          its jobs (every seat they hold in a running game, sent when they
                          change), each player's agent seats a day, and the agent
                          games an account `agent_limits` names (with its bots) has at once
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
  src/openai.rs           the direct OpenAI agent: the Responses API, game and playbook tools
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
  src/solo.rs             `dominion solo`: a game kept in a file, its other seats idle
  src/stats.rs            per-game `GameActivity` extraction from `dominion_engine::Game` and
                          aggregation over the history read model (`PastGame`) for `/api/stats`,
                          `/api/users/{name}/stats` and `/api/dominion.games/{name}/stats`
  src/bench/              `dominion bench`: dominion-bench's benchmarks (README
                          "Benchmarks"), asking models through the harnesses and direct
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
  src/mcp/play.rs         dominion/play@1: arguments, the text a session is shown; the
                          `NOTES` line saying when a seat's why, plan or read is wanted
                          (`NotesAsked`, a session's own). The server keeps none of the
                          notes: the runner's transcript does (`transcript.rs`)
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
crates/dominion-web/       the browser client (Dioxus 0.7, `web` feature for wasm32); depends
                          only on dominion-protocol (engine crates are dev-dependencies)
  build.rs                the commit and its time that the Account tab's About box shows:
                          from git, or from the flake (its source has no .git)
  src/api.rs              typed client for /api and the SSE change feed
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
                          selection -> Answer; `apply` for Arena's views, `apply_whole`
                          for an official account's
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
  src/game/model.rs       a seat shared with a model (README "Sharing a seat with a model"):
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
    leaderboard.rs        the Leaderboard tab and a player's page (`/user/:name`): their
                          profile in a tab beside their games (the left pane is one or
                          the other), with the names they played under on
                          dominion.games; a dominion.games player's page
                          (`/dominion.games/:name`): who here played as that account, or
                          their record against us, over their games. A dominion.games
                          seat's name leads there wherever games are listed, its caption
                          to the account behind it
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
    who.rs                who played a seat, the same wherever a player is shown: `Face`
                          (a picture, else what played it on a disc), `SeatIcon` (that
                          mark alone, inline with text), the caption, an agent's maker,
                          model and effort in words
    online_board.rs       the Leaderboard tab's dominion.games pane: dominion.games' own
                          leaderboard (`/api/online/leaderboard`, read through an official
                          account by `hosted.rs`), by rating type
  assets/lobby.css        lobby styles, in dominion.games' vh/vw
  assets/tokens.css       the palette and fonts the other stylesheets take (see "Web styles")
  tests/lobby.rs          table rules and specs against the engine's cards, seats, the
                          Tables listing
  tests/style.rs          the stylesheets held to tokens.css
nix/module.nix            `nixosModules.default`: `services.dominion`, the server and its agents as
                          system services
nix/agents.nix            the agent profiles the module offers by default
tools/import_cards.py     one-off importer that produced data/cards (kept for reference)
tools/parity/             `just parity`: our table scored against dominion.games' own 2.3.7
                          client drawing the same Arena games (see its README)
```

## Web styles

- Colours and fonts come from `assets/tokens.css` (`var(--gold)`, `var(--text-soft)`,
  `var(--ui)`, ...). `tests/style.rs` refuses a token's value, or a near-duplicate it
  replaced, written out in any other stylesheet; `table.css` and `cards.css` keep
  dominion.games' own colours and are exempt. Add a token only for a colour with a role;
  a stand-in for a missing picture or a material's shading stays where it is used.
- Buttons: gold (`lb-button lb-gold`) for a panel's one main action, copper for a row's
  or a secondary action, stone for picking among equal choices. A toggle or filter is an
  `Oval`; a small inline action (Copy, More games) may use its class too. On the game
  page a `toggle` is the oval, and a few choices that exclude each other are joined in
  a `seg` (the view, who is at a seat; a list of names that may wrap stays apart); upkeep
  beside the status it
  concerns is a `button.link`, and a status starts with a `dot`. Nothing opens only to
  show one more control: no menu or disclosure for fewer than a screenful.
- Shared pieces, before writing a new one: `Fieldset` for a tab's panels (a title, or tabs
  as `after_title`; the Tables list alone keeps dominion.games' open layout), `Face` for a
  player in a row of players, `SeatIcon` inline with a name, `OptionRow` and `Switch` for
  options, and in CSS a list's `lb-list-head` (column names, a day), `lb-list` (its
  scrolling well) and `lb-caption` (the line under a name). An agent is named by
  `who::caption` under a name and `who::agent_title` in full; an effort reads as
  `effort_title` gives it ("High", "XHigh").

## Card data

`data/cards/<set>.json` holds every card-shaped object: Kingdom and basic cards,
non-Supply cards, landscapes, Boons, Hexes, States, Artifacts and pile randomizers. Each
entry has `name`, `set`, `types`, official `text` (lines separated by `\n`, `---` for
the dividing line), and as applicable `cost` (`coins`, `potions`, `debt`, `variable`,
`overpay`), `plus` (leading vanilla bonuses: `cards`, `actions`, `buys`, `coins`,
`villagers`, `coffers`, `favors`), `coins` (a Treasure's value), `potions`, `vp`,
`kingdom`, `unimplemented`, `basic`, `removed`, and `pile` (the randomizer or top card
of its mixed or split pile). `related` holds engine-owned card relationships:
`heirloom`, `piles` (extra piles, not ordinary Supply gains), `artifacts`, `trash` (setup
cards), and `states`. Setup and reference renderers use `Card::related`, `uses_pile`,
and `pile_sources`, never their own lists or searches of printed text. Card behavior
such as Traveller exchange targets stays in the card scripts; Prize and Reward
categories use the cards' types. Game-specific choices still
come from public setup notes, tagged with `SetupRole` (set-aside cards, a Bane, an
extra pile, a chosen pile, or public deck contents). Live-state notes have no setup
role. Every pile records its initial public recipe, including ordinary single-card
piles; rendering reads those counts rather than inferring them from remaining cards.
A Kingdom randomizer's `cost` is the one printed on it: what
its pile costs for a setup choice (a Bane, Ferryman's pile). A randomizer is no card
(`Kind::Randomizer`), so nothing gains, buys or names one, and its cards cost their own. `build.rs` turns it into `Card` (one variant per entry, named by
CamelCasing the name), `Types` and the `CardDef` table. Arcana is unreleased: its entries are names and types only, none are Kingdom cards yet, and it has no behavior; re-import it once its cards are public.
Possession is deliberately unimplemented: its entry is marked `unimplemented`, which
makes it no Kingdom card to the engine, and setup rejects it (`SetupError::Unimplemented`).
Don't add back what it needed (another player deciding or seeing a player's cards,
redirected gains, trashing or Debt) for any other card. Edit the JSON to fix data; the
vanilla bonuses were parsed automatically and must be right, because the engine applies
them.

## Architecture

- **Driving a game.** `Game::new` runs until the first real decision. `pending()` returns
  it; `respond()` validates the answer and runs until the next one. Decisions with one
  meaningful answer are answered automatically (`Decision::forced`). A game is determined
  by its config (with seed) and its responses.
- **The effect stack.** Anything that can be interrupted by a decision or a trigger runs
  as a `Frame`: a coroutine whose `pc` records where to resume. A frame returns
  `Flow::Ask` (a decision), `Flow::Call` (push a child; its result comes back as
  `Input::Return`), `Flow::Continue` (re-enter now) or `Flow::Done(value)`.
- **Turns.** Start (`Until::StartOfTurn` lastings made before this turn expire, then the
  `StartTurn` window),
  Action (moves: play an Action, spend a Villager, end), Buy (`StartBuyPhase`; play
  Treasures until something is bought, buy cards / Events / Projects; `EndBuyPhase`),
  Night (`StartNight`; play Night cards), Clean-up
  (`StartCleanup`, `DiscardFromPlay` for each player with cards in play to discard,
  discard everything not kept by a Lasting, draw
  `turn.cleanup_draw`, `EndTurn`, `Until::EndOfTurn` lastings expire). Spending Coffers
  (`Move::Coffers(n)`, one move for each amount) and paying off Debt (`Move::PayDebt(n)`,
  one move for each amount the $ covers) are
  moves in the Action, Buy and Night phases alike (outside the Buy
  phase, offered only where they could matter: `push_token_moves`); Black Market asks for
  both between revealing its cards and selling one. Extra turns queue
  in `Game::extra_turns`; each one's `ExtraLimit` says when it fails (not a third turn
  in a row, decided between turns: queue it anyway, and a card kept in play for it stays
  until the Clean-up after it fails; Seize the Day: never), and
  extra turns don't count for the tiebreaker. Between turns extra turns go in turn order
  starting with the player of the most recent regular turn; one with different extra turns
  pending chooses which to take (`Purpose::Either`, `Opt::Card(source)`), and an extra
  turn that can't follow the last turn is lost once it is up next, not before (another
  player's may come first). A card kept in play for an extra turn
  (Outpost, Voyage) is kept by an `Until::ExtraTurn` lasting named in its
  `ExtraTurn::lasting`, which ends when that turn starts, is skipped or is lost. Once
  the game has ended, extra turns happen only before a turn of Fleet's round. `Player::skip_turns` skips the next turns
  a player would take (Lich), Fleet's included; skipped regular turns count for the
  tiebreaker. A game in which `STALL_ROUNDS` rounds of turns in a row pass with no
  player asked anything (`Game::quiet_turns`, reset when `run` stops at a decision) ends
  as `EndReason::Stalled`, through `game_over_reason` like the turn limit and without
  a final round: the rules would let it go on forever, and `respond` must return.
- **Playing a card** (`Frame::play`, the only way): move it into play, `Play` window
  (triggers may set `g.plays.last_mut()`'s `replaced` / `blocked`: they are the card's
  player's, and the one resolved last applies), for an Attack one window holding an
  `Attack` occasion per other player (they answer in turn order from the turn's player,
  and a Reaction one of them uses gives the others another chance; also when the play is
  replaced or blocked: Reactions answer the card being played), choose a Way if the game
  has Ways (`Purpose::Way`; it can be used instead of either), then apply the
  vanilla bonuses (`CardDef::plus`, Treasure `coins` / `potions`, through
  `SetRules::modify_bonus`; a Way's own instead, unmodified; an Omen's +1 Sun comes
  before them: `cards::prelude`) and run the card's `Hook::Main`, then the `AfterPlay`
  window. `chain` lists the cards playing it (Throne Room ...); pass
  `f.chain_for_child()` when a card plays another more than once (only then does it stay
  in play with a Duration).
  `SetRules::can_play` can forbid a play from the hand (Warlord, Voyage): `Frame::play`
  then does nothing, so offer only what may be played (`g.playable`; `cards::can_play`
  for a Reaction that plays itself from the hand). `Turn::hand_plays` counts the turn's
  plays from the hand.
- **Gaining** (`Frame::gain`, `Frame::gain_card`): `WouldGain` window (replacement
  effects edit `g.gains.last_mut()`: `to`, `player`, `cancelled`), move (the card it
  began with if it is still where it was, else from a pile the top card if it has the
  same name, or any card of a randomizer pile ("gain a Loot"), else nothing; recording the
  card's cost then in `GainState::cost` and the phase in `GainState::phase`: a gain
  "in your Buy phase" is tested with `g.gain_phase(id)`, because Cavalry and Villa change
  `turn.phase` while their gain's window is open), `Gain` window. An effect that goes on
  to move the card it had `p` gain asks `g.gained(p, id)`: the card where it was gained
  to, which need not be the discard pile, if it has stayed there.
  **Buying** (`Move::Buy`): pay (coins, Potions, Debt taken), overpay
  (`Frame::overpay`: $, then Potions; the card's `Hook::Ability(frame::OVERPAY)` with
  `f.data` = the $ and `f.s.cost` = all of it), `Buy` window (`Occasion::Buy` carries
  what the card cost when bought), then gain the pile's top card if it still has the
  bought card's name (an on-buy ability may have gained the copy that was on top; what
  was bought is a card of that name, not one physical copy).
  Events and Projects: pay, `BuyLandscape` window, then the landscape's `Hook::Main`
  (a Project also gets the buyer's cube in `Player::projects`).
- **Triggers** (`trigger.rs`). Each set's `SetRules::triggers(g, occ, out)` adds the
  `Trigger`s that apply right now; the window resolves them (turn player first, then
  in turn order, each player ordering their own; optional ones can be declined) and
  re-asks after each resolution, so check every condition (including where the
  card is: the stop-moving rule) when producing a trigger. A declined ability stays
  declined, except that a Reaction (a Reaction card's own ability: its producer says so
  with `Trigger::reaction`, never inferred from a card's types, since an ability about a
  gained Tunnel is no Reaction) another player uses gives the players who declined theirs
  another chance, until everyone has declined. Things that happen together
  share one window (`Window::open_all`): cards trashed together (`Frame::trash`) or
  discarded together (`Frame::discard`) are all moved first, then their player orders
  the abilities, and a card that has moved meanwhile (a Trail shuffled away by the first
  Trail's draw) has lost its own; the players an Attack is played against share one too.
  An effect that stacks ("this
  turn, when you gain ...") produces one trigger per lasting effect or card in play,
  never one trigger carrying a count: the window tracks what has resolved per trigger,
  and more can come into effect while it is open. It doesn't ask for an order
  when a player's mandatory triggers all have the same effect (lasting effects are
  compared by their data: a set whose lastings carry what only says when they apply, a
  stamp or the players an Attack reaches, takes it out in `SetRules::plain_effect`),
  offers triggers the
  player can't tell apart and whose effect is the same (two Moats, two Tunnels
  discarded together) as one option, drops
  `Trigger::protects` ones (all they do is make the attacked player unaffected) once the
  player is unaffected, and resolves mandatory `protects` ones (Lighthouse) and
  `Trigger::quiet` ones (bookkeeping, or bonuses nothing can interact with, like Fair's
  +1 Buy) first without asking. A trigger runs as the card's
  `Hook::Ability(n)` with `f.occ`, `f.lasting`, `f.data` set. Finishing an `Attack`
  trigger with `Value::Bool(true)` makes the target unaffected (the window finishes with
  `Value::Flags`, one per occasion). Players choose among
  triggers by card name: give one `Trigger::labelled` when the name doesn't say what it
  is (the Exile rule on a gained card, which card a Way's ability is on), and say what an
  optional one does (`Trigger::optional("reveal it to be unaffected")`), and a mandatory
  one another player's lasting effect makes (`Trigger::doing("gain a Curse")`; its label
  names that player). Two options
  with different effects under one name say what tells them apart (where the card is,
  the lasting effect's cards, its count). The window's
  decision has no `source`; its `question` names the moment ("P2 attacks you with
  Militia"). A trigger whose ability starts by playing a card its owner sees (a Reaction
  that plays itself, Innovation, Royal Carriage, a card set aside to play at the start of
  the turn) says so with `Trigger::plays(g, card)` (`plays_one_of` when it asks which
  first, `plays_set_aside` for a lasting's `pick`): the window lists those options in
  `Decision::plays`.
- **Lasting effects** (`Lasting`): anything that outlives a play. Durations call
  `f.add_duration(g, data)` (keeps the card in play with what played it:
  `CardFrame::keeps`) only when the play has something left to do, and produce a `StartTurn` trigger from that lasting
  (`cards::due_durations` lists the ones due: made on an earlier turn of the owner's;
  `cards::turn_durations` lists them all, for "at the start of each of your turns",
  which includes a turn the card is played at the start of;
  `cards::duration_trigger` builds the trigger), whose ability removes it
  (`f.end_lasting(g)`). "This turn" effects use `Until::EndOfTurn`, "until your next
  turn" `Until::StartOfTurn(owner)`; a Duration whose "until then" part comes with an "at
  the start of your next turn" one keeps its lasting and asks `g.before_next_turn(l)`, as
  the effect ends the instant that turn starts. Sets read `g.lasting()` for cost changes, triggers,
  immunity and so on. Players are told when an effect ends: an `Until::Removed` one at
  the start of its owner's next turn (a Duration's), unless its set's
  `SetRules::lasting_ends` says otherwise (the end of the turn, or `Until::Removed` for
  one that waits for something: Champion, Search); the fuzz test holds effects to it. The
  number shown with an effect is only tokens on its card (`SetRules::lasting_tokens`,
  Garrison's), never its data. A lasting that keeps its `source` in play is that Duration's
  effect: when the card leaves play (`Game::move_card` notices), or was not in play when
  the lasting was made, the lasting is `ending`: it goes on working this turn and is
  removed at its end, whatever its `until`, with the extra turn it was for (Outpost);
  the cards it set aside stay set aside. A replay's lasting (Throne Room's second play,
  ...) ends the same way with the card that replayed it, its `tracker`
  (`PlayState::tracker`; none for Citadel and other non-cards). Never re-check
  `g.zone(source)` in card code. A later part of a play's effect (the card Cargo Ship
  sets aside) is added with `g.continue_lasting`; a lasting that starts keeping cards in
  play later does it with `g.keep_in_play`.
- **Modifiers.** Rules code asks the game, never the static data: `g.cost_of(id)` /
  `g.cost(card)` (through `SetRules::modify_cost`; Events and Projects always cost what
  they say), `g.types(id)` / `g.is(id, types)`, and `g.card_types(card)` for a card
  asked by name, a cost modifier's included (through `modify_types`, which sees only the
  card's name: types never depend on the copy or where it is), `g.card(id)` (what a card
  currently is: `Game::masks` make Band of Misfits-style cards another card until they
  leave play; `g.printed(id)` is what is printed). `SetRules::behavior` lets a card use another card's abilities
  (Inheritance). Effects that look back at the turn ("the first Action you play", "the
  third Action you gain") count the types cards had then: `Turn::played_types` /
  `gained_types` (`played_of`, `gained_of`), never `Card::is` on `played` / `gained`.
  Plays are recorded for every player, off-turn ones too: count one player's (`plays_by`).
  A play is in `played` from its start, so cards can be played while it still resolves:
  "the first X you play" and "if this is the first time you played" ask
  `g.plays_before(p, id)`, and an effect made mid-turn that counts what was played before
  it asks `g.finished_plays(p)` (Merchant played during the first Silver's play).
  "During your turns" and "this turn" modifiers ask `g.turn_player()`, which is no one
  between turns and when the game is scored, never `g.turn.player`.
- **State.** Generic state is on `Game`, `Player` (mats, Coffers, Villagers, Favors,
  Debt, VP tokens, Projects, States, Adventures tokens, ...), `Pile` (VP / Debt /
  Embargo / Trade Route / player tokens, Traits) and `Turn`. Take Debt with
  `g.add_debt` (never `debt +=`). A set's own state goes in
  its `State` struct (`g.ext.<set>`). Everything must stay `Clone + Serialize`.
- **Shuffling** goes through `Frame::shuffle` (a discard pile into its deck) or
  `Frame::shuffle_deck` (a whole deck: Inn, Famine), never by hand: `WouldShuffle`,
  shuffle, cards `SetRules::bottom_when_shuffled` says go to the bottom (Shadow cards, in
  their owner's order), then `Shuffled { count }` (`g.shuffled(p)`, the bottom cards of
  the deck, is the shuffled ones still in it; "when you shuffle" placements such as Stash,
  Star Chart and Fated resolve there, under any cards left on the deck). A draw, look or
  reveal that needs more cards than the deck holds shuffles first and then takes them all
  (for a draw the -1 Card token is one of them: the deck needs one card fewer); one draw
  shuffles at most once.
  `Frame::draw_to` ("draw until you have N cards in hand") takes one card at a time
  instead: it shuffles only once the deck has run out and another card is needed, and
  again if that shuffle left cards in the discard pile (Order of Masons, Avoid).
- **Looking and revealing** (`Frame::look` / `Frame::reveal`, the only way to take cards
  from the top of a deck to look at or reveal): the cards go to `Zone::Looking` of the
  deck's owner, off the deck, held (`Game::holds`) for the frame that called it, face up
  if revealed. Draws and looks meanwhile take the cards under them. When that frame
  finishes, those it didn't move go back on top of the deck in their order, over
  anything put there meanwhile. Put them back in a chosen order with `cards::put_back`;
  a card the text leaves "on the deck" is put back at once if the effect goes on to
  anything other cards can answer or that touches the deck (a gain, trash, discard, play,
  draw, look or shuffle). Reveal-until scripts keep what they reveal there too (set aside
  only what the text sets aside).
- **The stop-moving rule.** An effect moves a card it "expects" somewhere (where it was
  gained to, in the trash since it was trashed, in play since it was played) only if the
  card has stayed there, and where the card is now doesn't tell: one that left and came
  back, was shuffled, was looked at and put back, or was covered up on top of its deck
  has moved (one covered up in a discard pile has not). The game stamps a card each time
  that happens (`Game::move_card` and `Frame::shuffle`; putting a card into the hand it
  is in, or onto the deck it is on top of, moves nothing), and `g.stayed(id, since)`
  compares the stamp with a `Mark` (`g.now()`). The frames keep the marks: a gain in its
  `GainState` (`g.still_where_gained(id)` while its window is open; `g.gained(p, id)`
  once it has returned), a trash and a discard while their windows are open
  (`g.still_where_trashed(id)`, `g.still_where_discarded(id)`), a trash, discard or
  play for the effect that called it (`g.put(id)`, asked right after the frame
  returns), a look or reveal in its `Hold` (`g.held(p, id)`), each play of the turn in
  `Turn::played_at` (`g.stayed_in_play()`: Scepter, Way of the Frog). `gained` and `put`
  give a `Placed`, and so does `g.placed(id)` for a card a script put somewhere itself:
  keep it in `f.s.placed` over later steps and ask `g.still(placed)`. Agents never see
  marks.
- **Way of the Chameleon** exchanges what the card's own instructions give its player
  as +Cards and +$ during the turn of that play, and nothing else. Its frame gives the
  vanilla bonuses exchanged and runs the card's `Hook::Main` marked
  `CardFrame::exchange`; the lasting effects a step of an exchanged ability makes are
  listed for the turn (`menagerie::State::chameleon_effects`), and their abilities are
  exchanged until that turn ends, even once the lasting has. While a step of such an
  ability runs, `g.add_coins` for that player counts the $ instead of giving it
  (`Game::coins_as_cards`); after the step those cards are drawn, and the step's flow
  waits for the draw (`CardFrame::hold`). A `Frame::draw` the step returns for a card
  whose text says "+N Cards" beyond its vanilla bonus becomes +$.
- **Decisions** are generic: `Turn { moves }`, `Cards`, `Pile`, `Choose` (options such as
  `Opt::Yes`, `Opt::Mode(i)`, `Opt::Card`, `Opt::Trigger`), `NameCard`, `Number`. Each
  carries a `Purpose` and its `source` card. Never add a card-specific decision kind.
  A question about cards the player looks at but isn't offered as candidates (Navigator's
  "discard them all?") lists them in `Decision::about` (`f.ask_*(..).about(cards)`), so
  the player's view shows them.
  `SetRules::modify_decision` may change what a card ability asks: Elder adds one pick
  to a `Purpose::Mode` "choose" (`ask_modes`) asked by its play of a card, or for the
  rest of that turn by an ability of a lasting effect that play made (`Lasting::play`),
  so scripts, abilities included, must handle every chosen mode, in printed order
  (`mode_mask` / `take_mode`). Alternatives that aren't a "choose"
  ("either ... or", which Artifact) use `ask_either` (`Purpose::Either`).
  Every question says what its answers do, in the card's words: `ask_yes_no(purpose,
  "Trash Engineer to gain a card costing up to $4")` labels Yes (`ask_yes_or` when No
  does something too), and labels name the cards they are about where the player can see
  them. Where the purpose doesn't say what a card, pile or number choice is for, add
  `Flow::question` ("put onto your Island mat", "choose a Supply pile for an Embargo
  token", "how many cards go above it? 0 puts it on top"). Text that counts something,
  here and in the agent crate, says it with `amount` ("1 token", "2 Cards"). A "choose"
  option or a Yes that plays a card at once ("play it?", Crystal Ball, Specialist) is
  marked with `Flow::plays(g, option, cards)`; the fuzz test holds every marked option to
  starting a play.
- **Agents** get a `View`, never the `Game`: everything public (piles and their
  tokens through `PileView`, each player's tokens, mats and zones through
  `PlayerView`, landscapes, Artifacts, the Prophecy, Boon/Hex discards, lasting effects,
  extra turns, sets' `SetRules::notes`), plus what that player may look at. Never hand
  out card ids from hidden places: ids are allocated deterministically, so an id gives
  its card away.

- **Knowledge.** `Game::new_traced` records a `Trace`: every card created and moved (with
  its zones), cards mixed where no one can follow them (shuffles, privately ordered
  cards), cards shown to everyone or one player, turns, identity swaps. `Knowledge`
  consumes it and keeps, per player, groups of cards they can't tell apart with each
  group's known identities (a Stash or a Shadow card, with its own back, is always
  known; a group split off when some of its cards left a set held out of sight is some
  of its family's identities). Anything that reveals a specific card must record it: `g.reveal(p, id)`
  instead of emitting `Event::Revealed` by hand, `g.show` / `g.show_to` for other
  reveals and looks, `g.look_through_discard(p)` before a player picks from their
  discard pile, `g.look_through_shuffled(p)` (and `g.look_over_shuffled(p)` for the cards
  left on the deck) where a "when you shuffle" choice looks through the shuffled cards,
  then `g.reshuffle_unplaced(p, placed)` once the others are shuffled again. Cards that change zones must go through `move_card` (or record a
  `Trace::Moved`); identity changes record `Trace::Changed`. Untraced games pay nothing.
  Only its owner follows a card that leaves cards they hold out of sight: a hand,
  cards taken off their deck to look at, cards set aside face down together (move them one
  after the other; a Stash or Shadow card among them is known by its back and leaves the
  set whole), the cards of a deck or discard pile they looked through, until shuffled with
  other cards. `g.show` such a card first when everyone
  knows which it is; other cards of a deck or discard pile are followed by everyone.
  A hand discarded whole unseen keeps its known identities in the discard pile, but
  nobody else follows which copy is on top; seeing that top may show the same copy
  revealed earlier. Privately ordering a selection from a searched discard pile mixes
  it with every card the selection could have included, before following the moves.
  Cards put in a private order out of a public zone (Mandarin's Treasures from play) are
  followed out of it and mixed once they have all left it.
  A shuffle records its mix before its individual zone moves, whose random order
  nobody can follow.
  Mixing (a shuffle, a private order, cards leaving a held set unseen) splits the mixed
  cards from groups containing untouched cards, unless they are all of one group (cards
  the viewer already could not tell apart). Cards with
  only one possible identity are removed from their family's candidate pool.
  A family wholly in one zone is known there as its whole multiset, even when its
  groups still distinguish parts that could be followed later.
  Deck placements record their destination even when nothing moves; an in-deck
  placement does not expose the card's old position within a private set.
  `Knowledge::with_watcher` also keeps the mind of a viewer who is no player
  (`Game::watch()` is their `View`): they follow exactly what is public.
  `Table::watch_view` adds full visibility of player-owned cards for spectators,
  without changing the engine watcher or any seated player's knowledge; `Game::spectate`
  is the engine `View` that shows every player's held cards so (the official transport's
  spectators). The fuzz test
  holds what they know to the truth, and the twin worlds to their knowing the same
  wherever some player observed the same. `Game::resign` ends a game where it stands, out of band: the
  resigner is last, and nothing is logged.
- **The log** (`scribe.rs`) is complete by itself: before each event and each decision
  the game logs what changed without an event of its own. Cards moved by `move_card`
  that no event reports become `Event::Moved` (naming a card only if everyone knew which
  it was: shown with `g.show` since it last moved, and not before its owner looked through
  the discard pile it lies in, or leaving or entering a public zone; Clean-up's discards
  stay silent, `g.move_unlogged`); counters and tokens (Coffers, Villagers, Favors,
  Debt, VP tokens, Adventures tokens, -1 Card / -$1 / Journey, pile tokens, Sun tokens,
  States returned) become `Counter` / `TokenMoved` / `Marker` / `Returned`. A triggered
  ability's `Resolved` header (unless the trigger is `labelled`) names its lasting
  effect's owner and is logged before the first thing it does, or as it ends if all it
  did was change what the play in progress does (Enchantress, Highwayman); one that did
  nothing has no line. An "In games using this" ability every player has
  (`Trigger::game_wide`: Shaman, Footpad) is headed `ResolvedFor` instead, as no card
  of the player's. `+Actions` / `+Buys` / `+$` given by a trigger, landscape or
  Boon rather than a card's own play are logged as `Bonus`. So never emit a move or
  counter event by hand; log what has its own event (draws, gains, discards, ...) with
  it. An exchange (Travellers, Changeling, Trader, ...) is `g.exchange`, logged as one
  `Exchanged` line. Public modes and alternatives are announced centrally as `Chosen`;
  decisions mark their labels public with `public_choice`, and a choice whose labels name
  a private `about` card is never announced. Set counters on Sinister Plot and Family of Inventors,
  and the tokens on a lasting effect's card (Garrison), are tallied as `CardCounter`. What is in the game changing during play (Divine Wind) is
  logged too: `PileRemoved` before the tokens leaving that pile; `setup::complete` logs
  what joined (`PileAdded`, `Added` for landscapes, Artifacts and cards put elsewhere,
  `Noted` for new `SetRules::notes`: a Bane, Druid's Boons) before what its setup gives.
- **Events.** `dominion/events@1` ([`protocol/events.md`](protocol/events.md)) is a game as
  a stream of events whose fold is the table, with no rules engine: `events::Table::apply`
  in dominion-protocol is the reference. A change to what the stream says or to what the
  engine does in the example games changes the examples: run `just events-examples`, fix
  the excerpts `events.md` quotes, and describe any new event, field or table state there
  (`tests/spec_examples.rs` fails until all three are done). `Game::new_journaled` records a journal
  (`journal.rs`): every trace entry with the rules' word for a move (`Verb`), the log's
  entries where they were logged, turns, phases, and counters read each time anything is
  recorded. `events::Recorder` in dominion-agent turns it into the full stream.
  Cards are written by name only, never by id: ordered zones (decks, discard piles,
  piles, the trash, Boons' and Hexes') are sequences and a move out of one says the
  position it left (`pos`, the topmost of a run of one name); the others are bags,
  written sorted. The recorder keeps ids privately (`Recorder::ids`) to work out
  positions and faces. Whatever must say which copy (an ability's card among several
  moved together, the way a set-aside card lies, an effect's cards) says it by position,
  effect id, an index into an event's cards or a field of its own: never a number per
  card. `tests/events.rs` holds the fold to the engine's table at every decision of random
  games: each zone with its order (bags as bags), each counter, the turn, effects (their
  cards as bags, with which of those set aside lie face up), faces per zone, extra turns
  waiting and the ending. So a card moves with
  `move_as(verb, ..)` where the rules have a word for it (a bare `move_card` is a `put`,
  or by its destination a top-deck, return, set-aside, look or exile), and code that
  rearranges cards without `move_card` (a shuffle in place, a pile rotated, cards ordered
  at the bottom of a deck) journals it with `journal_within`. A card given to another
  player is `Verb::Pass` (the fold test holds every move between two players' zones to
  it). A move between zones nobody owns is given to the player of the occurrence it
  happens in, so make it inside the play or ability that does it. A card that enters the
  game (`Game::create`) or changes identity (`Trace::Changed`, after `sync_journal`) is
  journaled before what it changes is read, so its cost follows it. A counter the stream
  should carry is a `Gauge`. Lasting effects are read like gauges (`Game::effects`: what
  `View::lasting` shows, with `Lasting::holds` as what it holds), so a change to one
  needs nothing; one removed is `resolved` unless its remover says why
  (`journal_effect_end` right after removing it, the journal synced before). An effect
  holds the cards of its data that are set aside when it is made; one that sets a card
  aside later, after it is made, says so with `g.hold(id, card)` (`continue_lasting`
  makes a new one, which holds what is set aside then). A holding ends by itself when
  the card leaves the set-aside zone. Never infer a holding from what an effect's data
  names: it may name a card for another reason (Necromancer's marker). The fold test
  holds every effect to holding only cards set aside, a card to at most one holder, and a
  card nobody holds to being no effect's. The trash's face-down cards
  (`Game::face_down_in_trash`) and each play area's cards some effect keeps are read at
  every record too. Phases
  change only through `set_phase` (never a write to `turn.phase`), a turn ends through
  `turn_over`, extra turns are queued only through `queue_extra_turn` (it gives each an
  id), and a card set aside or revealed face up is followed by `journal_face_up`, right
  after its move. Turns that don't happen (`journal_skipped`) and the game's end
  condition (`journal_game_ending`) are journaled where the turn loop decides them. The
  rest of the table (Adventures, −Card, −$1 and Journey tokens; Project cubes, Artifacts
  and States; pile properties and roles; landscapes and the Prophecy; notes; every card's
  cost and changed types) is read at every record too (`journal::Holdings`) and journaled
  where it changed: new state of that kind goes there and into the fold test, never into
  a card script. Boons and Hexes are cards in zones, named without handles, journaled
  where they move: draw them with `Game::draw_from(player, ..)`, discard them with
  `discard_fate`, and never change `Game::boons` / `hexes` directly. `journal::table_note`
  says which `SetRules::notes` the table keeps as notes: public state with no better
  place. Each event names its cause (`by`) from the effect stack: an occurrence (turn,
  phase, turn end, play, buy, triggered ability, Boon or Hex received, gain, trash,
  discard, shuffle) is marked `Step::Occurred` right after its step and stays open for
  as long as the frame it belongs to (`journal_opens` in that frame; `run` closes it when
  the frame finishes, a window when its ability has); `Step::Within` says which open
  occurrence the steps after it happen inside, and `Step::Closed` that one is over. A move
  event is one occurrence, or cards moved together within one: the recorder merges a move
  into the event before it only while that event's occurrence is open, so two gains are two
  events, while cards trashed or discarded together (all moved before their occurrences
  open) are one. Close occurrences only through `journal_close`. A phase or the turn's end
  takes over the Turn frame's occurrence (closing the phase before it), so what the turn
  does directly is inside its current phase.
  Everything read at every record is also read at every open and close, so a change made
  inside an occurrence must not wait to be read until after it has closed. A new
  occurrence opens with `journal_opens` (several together: `journal_occurred` for each,
  then `journal_open`); a lasting effect made outside `add_lasting` / `continue_lasting`
  records its origin with `journal_lasting`. The fold refuses an event out of place (its
  `seq`, `setup` only first, nothing after `game-end`, a cause that is no occurrence, a
  turn during a turn) and leaves the table as it was; `Table::change` applies an event's
  change alone, for building a table. Arena records every game it saves
  (unless `record_events` is off): `Table::new_recorded` journals the game and keeps a
  `Recorder`, saved with it, and every change a table makes to its game ends with its
  new events taken (`Table::record`, in `game_respond` and `resign`: anything new that
  changes the game must call it too), kept as `Table::unwritten` until the hub has
  written them. **Recording is a side record**: it never refuses an answer, changes
  what a seat sees, or loses a position. `Table::record` can't fail: a recorder error or
  panic stops the table's recording for good (`Table::stop_recording`: `Recording::
  Stopped(why)`, saved, the game's journal dropped, so a broken recorder never runs
  again), and the answer stands whole, so an answer is all or nothing (the engine
  refuses before changing anything; Way pre-answers and Autoplay Treasures runs stop
  at a play the engine would refuse rather than fail half done). The hub runs a change
  again without recording if the engine panics while journaling (`Hub::attempt`). What
  a table saves of its recorder and journal is versioned (`RECORDING_VERSION`: bump it
  whenever either changes what it keeps or means): a table saved by another build, or
  whose recorder, journal or unwritten events don't read, loads whole with its recording
  stopped (`Saved` in table.rs), and the game plays on unjournaled, which plays exactly
  as journaled (the fold tests hold a never-journaled twin to it). State the snapshot
  keeps must serialize as JSON: no map keyed by a tuple or other non-string (the
  journal's tokens are written as pairs); the fold tests save and reload the whole
  `Table` as JSON throughout each game. The recorder keeps only the occurrences later
  steps can name (`Game::journal_live`). `Hub::commit` serializes and saves the
  snapshot first and makes the change only once it is saved: a disk failure refuses
  the change (`HubError::Unsaved`), and recording state that won't serialize stops the
  recording rather than the save. Then `Hub::write_events` appends the events to
  `<game id>.events.<jsonl|cbor>` and marks them written; a failed write is tried again
  with the next, and after three running the recording stops. A stream that stops is
  renamed `<game id>.incomplete.events.<encoding>`, as it is, and reported at every
  start. Loading cuts the stream back to the events the snapshot says were written,
  and holds them, with those still to write, to the table its recorder keeps
  (`stream_state`); anything else stops the recording. The full stream is served only
  once the game can't change: over, and retired or allowing no undo (`Hub::recording`,
  which checks it is exactly the game's stream before serving it). Games without a whole
  stream (saved before recording, with `record_events` off, or whose recording stopped)
  get one from `backfill.rs`: `Table::rerecorded` plays the table's config and `history`
  again recording, and the stream is written only if that game's log, final state (the
  saved game's fields as written then) and outcome are the saved ones and the stream
  replays; an incomplete stream stays beside it. Its header carries `reconstructed`, with
  the history it was built from (`Table::history`: answers, undos and a digest of both as
  the snapshot keeps them), and the hub never writes to it: `stream_state` checks such a
  file as a whole (`check_reconstructed`: header, that history exactly the table's, fold,
  setup, ending) whatever the table's recording says, and so does `Hub::recording` before
  serving it. A game is determined by its config and answers, so the check needs no
  engine, and since an undo only adds to the undos, a stream of a game undone since, even
  one finished again the same way, is stale (`StreamError::Stale`). The backfill writes
  one for every game but a hosted one in progress, a finished game that can still be
  undone included: the hub keeps it (`StreamFile::built`) and serves it only once the
  game can't change. A commit that leaves the table another history sets the file aside
  (`Store::mark_stale`: `<id>.stale.events.<enc>`, as it is), and so do startup and the
  backfill when they find one stale; the backfill then writes the game's afresh, once it
  isn't in progress. Anything that changes a table's answers or undos changes its
  history: keep `Table::history` digesting all of them.
  The stream also holds what caused the game, so that `replay::replay` can play it again
  from the stream alone (its `setup`'s `config`, its chance outcomes, its answers) and
  hold the new stream to it event for event; the fold tests replay every game they play.
  So every random outcome is drawn at a named `chance::Site`: `shuffle_for` (a shuffle;
  a deck's or the Boons'/Hexes' discard pile's is shown by its `shuffle` event),
  `chance_of` (a random procedure: what it decided, which a game given its outcomes takes
  instead if it fits) or `chance_pick`. Never call `rng_shuffle` / `rng_index` outside
  the procedure of a site. Outcomes no shuffle shows are journaled (`Step::Chance`) and
  written as `setup`'s `chance` or a `chance` event. A question a seat is asked is
  journaled when `run` stops at it (`Step::Asked`, always the journal's last step: record
  after every answer) and its answer by `respond` (`Step::Answered`); the recorder writes
  them as `ask` (agent-view@2's decision as that seat sees it, `project::question`) and
  `answer` (indices into it). Replay gives the cards of a shuffle by name, so the engine
  must do the same for any copies of a name in the same places: never order a choice's
  options by `CardId` (sort by name, then position: `Game::shuffled_unordered`). Then
  which copy a "when you shuffle" choice takes must change nothing, so it ends with
  `g.reshuffle_unplaced(p, placed)`, `placed` being every card it placed or took out
  (nothing: the order stands): the cards left are shuffled again through the chance seam
  (a shuffle of the deck into itself, under the cards over them; a card with a back of
  its own keeps its place, as Stash placed by its own ability must). A site asked to shuffle or draw from fewer than two cards draws,
  takes and records nothing, and replay reads no outcome from a shuffle of fewer than
  two: never ask chance for something with one outcome elsewhere. What players are shown
  reaches the stream from the trace (`g.show`, `g.show_to`, `g.reveal`,
  `look_over_shuffled`, a hand revealed: a `show` event; `g.mixed`: a `mix`, unless a
  shuffle of just those cards follows): show and mix through those, never by hand. The
  recorder writes a `show` only of what no move beside it says (`Recorder::sighting`, with
  `What::seen` saying who sees a move's cards), and one needed for cards moved together
  before their move, so it never splits them.
- **Agent protocol.** `dominion-agent` projects a game and a seat's `Knowledge` onto
  agent-view@2 and maps option indices back to `Response`s. The schema is owned by
  `dominion-playbook/protocol/`; change it there first, then `just sync-protocol`. The
  tests validate every view, decision and answer against the vendored copy.
  `Table::answer_with` (the MCP `answer` tool's `way`) also answers the `Purpose::Way`
  questions of the physical card an answer plays and that card's consecutive replays,
  also after other seats are asked something first (Reactions to an Attack): the table
  keeps the pre-answer, saved with it, until its seat is asked anything else or the play
  is over; a different card's question remains open. The engine's questions and labels
  call players by seat ("P2 attacks you"); `project::named` puts the players' names in,
  for every question, label and announced choice. Decisions whose answer may play an
  Action in a game with Ways end their prompt with `WAY_HINT`, decided only from what the
  seat is shown: a play move or `Purpose::Play` question offering an Action, or a choice
  with `Decision::plays`. No hint where something hidden decides whether a play follows
  (Jester replayed by Throne Room). A pre-answer applies to the card its answer started
  playing, found on the real game after the answer.
- **Undo.** A `Table` keeps every answer it took (`Step`: the seat, the `Response` and
  Way pre-answer, or an Autoplay Treasures run), saved with it. `Table::rewind` goes back
  to before any answer by replaying the game from its config, which is exact because a
  game is determined by its config and responses; each step checks the log length and
  deciding seat, so a replay that went differently fails instead of diverging. Anything a
  table answers must go through a recorded step. The recorded event stream holds no undo:
  a recorded table's replay records afresh, so after a rewind `Table::unwritten` is the
  whole stream of the game as it now stands, from event 0, and replaces the file (only
  once the snapshot saying so is saved; until it has, the file is not served as the
  stream). A table whose recording stopped replays unjournaled and stays stopped.
  `Table::replay` (stepping through a finished game to look at it) never records: its
  table is never the game, and the hub writes nothing for it. Who
  may undo and whose permission it needs (`UndoRule`, requests waiting) is the hub's.

## Writing a set

A set module (`src/cards/<set>.rs`) has `State`, `Rules: SetRules` and its card
scripts. A card script is `fn(&mut Game, &mut CardFrame, Input) -> Flow` matching on
`f.pc`; see `cards/base.rs`. Conventions:

- Number each card's abilities with module consts (`const HAVEN_START: u8 = 0;`); match
  `(f.card, f.hook)` in `run`.
- Use frames for anything cards react to: `Frame::draw / reveal / look / gain /
  gain_card / trash / discard / play / receive / shuffle`. Primitive helpers
  (`g.move_card`, `top_deck`, `put_in_hand`, `set_aside`, `put_on_mat`,
  `return_to_pile`, `add_coins`) trigger nothing. A card such a helper takes from a
  Supply pile (Exiled, set aside) is followed at once by `cards::left_supply`, the
  window that answers it (Search on the pile it emptied, Invest).
- "When you discard ... from play" abilities answer `DiscardFromPlay { player }` for the
  cards in `g.leaving_play(player)`: in Clean-up the cards nothing keeps in play (each
  player's, not only the turn's), at other times the cards given to
  `Frame::discard_from_play` (Highwayman). Effects that only use that window as a
  moment of Clean-up check `g.cleaning_up(player)`.
- A card gained by name ("gain a Rats", "gain another Port") comes from its pile in or
  out of the Supply (Ferryman's): `g.pile_of(card)`. One gained by type or cost ("gain
  an Augur", "a card costing up to $4") comes only from the Supply.
- `+$` goes through `g.add_coins(p, n)` (the -$1 token), +Actions and +Buys through
  `g.add_actions(p, n)` and `g.add_buys(p, n)`: all three do nothing for a player whose
  turn it isn't, so never add to `g.turn` directly. Decisions are asked with the
  `CardFrame::ask_*` helpers.
- Way of the Chameleon makes a script's `g.add_coins` a draw that happens when the step
  returns, before the step's flow. So give +$ where the card's text does (after the
  discard of "discard 2 cards for +$2"), unconditionally (no test of whose turn it is),
  and end the step there (`Flow::Continue`) if the script goes on to list or move cards
  of the player's hand, deck or discard pile. "+N Cards" is a `Frame::draw` the script
  returns as its flow; $ that isn't "+$" (Fortune's doubling) is `g.get_coins`.
- "Draw until you have N cards in hand" is `Frame::draw_to(p, n)`, never a draw of
  `n - hand`: the -1 Card token replaces a draw without making the hand smaller.
- Set cards aside face up with `g.set_aside` (or `g.set_aside_revealed` for a card
  just revealed); `move_card` to `SetAside` leaves it face down, seen only by its owner.
  Public state kept in the set's `State` goes to agents through `SetRules::notes`.
- Respect the stop-moving rule: before moving a card an effect "expects" somewhere, ask
  the game whether it has stayed there, never `g.zone(id)` alone. An on-gain ability
  that moves the gained card (or plays it) checks `g.still_where_gained(id)`; an effect
  that goes on with the card it gained, `g.gained(p, id)`; with a card it trashed,
  discarded or played, `g.put(id)`; a "when you trash / discard this" ability,
  `g.still_where_trashed(id)` / `g.still_where_discarded(id)`; cards from `Frame::look`
  / `Frame::reveal`, which something may move while they are held, `g.held(p, id)`
  (`cards::looking` filters a list). A zone comparison is enough where the text names
  the place the card comes from ("from your hand", "discard this from play", a played
  card that moves itself: it expects to be in play), right after the script's own
  question, and for a card only the script's own lasting effect moves (one it set
  aside).
- `Frame::reveal` / `g.reveal` only where the text says "reveal" (Patron reacts to it);
  "discard / trash the top card" takes it with `Frame::look`.
- Follow the text in order: "trash a card; if it's an Action ..." reads the card's types
  once `Frame::trash` (or the discard, gain, ...) has returned, not when it is chosen.
  A Prophecy coming into effect in between can change them (Sacrifice, Transmute).
- Setup: `build_kingdom_pile` for unusual Kingdom piles, `modify_starting_deck` for
  Heirlooms/Shelters-like changes, and two phases (`setup::complete`). `ensure` adds
  what the cards in the game need (extra piles, Boons/Hexes, set-aside cards, an Ally
  or Prophecy): it asks `setup::in_game`, never which set added a card, and adds only
  what is missing, because it runs until nothing changes, at the start and again for
  cards joining mid-game (Divine Wind). `setup` then runs once for what joined
  (`Setup::joined`): tokens on piles, starting resources. Random setup choices go
  through `Setup::choose`, which applies `GameConfig::setup_choices`: pass it every
  card the rules allow (a configured choice can be any of them; a random one is never
  an unused removed card), and narrow only the random pick with `choose_or_random`.
  `Pile::removed` marks a pile out of the game: name lookups skip it. `Pile::holder` marks
  cards set aside in setup that are no pile by the rules (the Black Market deck,
  Riverboat's and the Mouse's cards): no lookup by name ever finds it. What marks a pile
  keeps applying to its cards (the Bane, Obelisk, Traits): ask `g.origin_pile(card)`. "In games using this" asks `setup::in_game`, not for a pile.
- A pile's types are those of the card it is named after (`Pile::card`: its randomizer
  or top card), whatever is in it now: that decides an "Action Supply pile".
- "In an Action phase" asks `g.in_action_phase()`: the start of a turn is part of it
  (for a gain, `g.gain_phase(id)` and `Phase::is_action`).
- "Play a card from your hand" offers `g.playable(p, types)`, which includes cards
  playable as if in hand (Shadow cards in the deck). "Return to your Action phase" is
  `Frame::return_to_action`, never a write to `turn.phase`: the Buy phase ends there
  (`EndBuyPhase`), and a turn can have several. `Turn::gained_this_buy_phase` is the
  current one's gains, `Turn::gained_in_buy_phase` every Buy phase's.

Tests: `src/tests/<set>.rs` (register it in `tests/mod.rs` and add the set to
`IMPLEMENTED`, which feeds the fuzz tests). Give every card with more than vanilla
bonuses a focused test, plus tests for tricky rulings and interactions. Tests use the
helpers in `tests/mod.rs` (`setup`, `hand`, `deck`, `play`, `choose_kinds`, `yes`, ...).

## Invariants

- Every physical card (`CardId`) is in exactly one zone and `Game::zones` agrees. The
  fuzz test checks this at every decision. Cards held by an effect go in a real zone
  (`SetAside`, a mat), never nowhere.
- `Game` is `Clone + Serialize` at every point. Frames and state hold plain data only.
- All randomness comes from `Game::rng`, drawn at a `chance::Site` (see Events).
- Primitive helpers on `Game` never trigger anything; anything a card can react to goes
  through its frame.
- One way to play a card: `Frame::play`.
- Rules code asks the game for types, costs and identity per card instance.
- No bots or AI strategies in this repo. Tests may use throwaway responders. The idle
  seats of a solo game (`solo.rs`) do the least each decision allows and choose nothing.

## References

- Official text: `data/cards`. Rulings: the Dominion Strategy wiki (one page per card),
  and `~/projects/dominion-playbook/context/rules.md` for the general rules.
- Prior art: DominionSim-v2 (Rust, no license: read its docs for rulings and pitfalls,
  never copy its code), pydominion, Geronimoo's DominionSim.
