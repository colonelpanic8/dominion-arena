# The server's agents

`dominion agents`, the runner, plays models for a server: Claude Code, Codex and
Antigravity through their CLIs, OpenAI and Anthropic through their APIs, T3 Code's agents,
and programs of your own. What they say and spend is in [transcripts](transcripts.md), and
a person can [share a seat](shared-seats.md) with one.

| `program` | What plays | Signs in with |
| --- | --- | --- |
| `claude`, `codex`, `antigravity` | the provider's CLI, [sandboxed](#isolation) | the CLI's own login |
| [`openai`](#direct-openai-agents) | OpenAI's Responses API | Codex's ChatGPT login or an API key |
| [`anthropic`](#direct-anthropic-agents) | Anthropic's Messages API | an API key |
| [`external`](#external-program-agents) | a program of yours over the HTTP API | the seat's token |
| [`t3code`](#t3-code-agents) | a T3 Code thread | T3 Code's own accounts |

## Offering agents

`dominion agents` connects to `agent_socket` and offers the configured `[[agents]]`
profiles in the lobby, along with every model its `[[catalogs]]` find. A registered player
can seat them at a table, request one in Bot Game, or assign any seats through ordinary
`POST /api/games` / MCP `create_game`:

```json
{"players":2,"agents":["Claude Opus","Gemini"],"seed":42,"turn_limit":100}
```

`agents` has one entry per player; `null` creates a token seat. The creator receives only
those token seats. A profile may play multiple seats. Existing game options configure the
kingdom, landscapes, seed, Colonies/Shelters, and turn limit. These games are unrated,
allow undo when the token seats' players allow it (the agents always do), and are
watchable through the server by default; an explicit `watchable: false` makes one private.
They appear in the normal lobby games listing.

`rated: true` makes a game with a different one of the server's agents in every seat count
for their ratings. It allows no undo. Use `pool` to select a leaderboard. The server deals
the cards at random unless an admin sets them (see [card pools](lobby.md#card-pools)).

**Who may seat them.** Each registered player fills `agent_seats_per_day` agent seats a
day (0: no limit). `agent_players` grants seating them to the accounts it names, players'
or bots', and to no one else; without it every registered player may. A bot it names can
set up agent games for an agent connecting with its API key as the bearer token. Guests
never can. `[[agent_limits]]` lets an account seat them whatever `agent_players` says, and
its bots too, but caps the running games with the server's agents that it and its bots
have together (ones they set up or play a seat of) at `games_at_once`.

### Catalogs

A catalog reads the models a provider lists: Claude Code's `cache/model-catalog/*-cc.json`
and Codex's `models_cache.json` (both kept by the CLI; `openai` reads Codex's, keeping its
API models), and `agy models`. It offers each model its `models` patterns allow (`*`
matches anything; default: all) and `exclude` doesn't, at each effort the model has and
`efforts` allows (default: all). Antigravity's ids name their effort
(`gemini-4-argon-high`): those are one model at several efforts. The runner reads the
catalogs again every 10 minutes, so a new model appears once its CLI lists it; one it
can't read keeps what it listed last. The lobby picks a model, then its effort (high by
default).

Each model and effort is an agent named after them ("Opus 5.5 High"; `tag` appends a word,
to tell two programs' agents of the same model apart), and an account of its own, made the
first time it is seated, so each has its own rating. An `[[agents]]` profile of the same
program, model and effort is offered in its place, under its own name and account; a
derived name that is a profile's, or that two models come to, is offered for none of them,
so no account changes hands.

An agent's account keeps the program, model and effort it was first offered with: a
profile later pointed at another model (the next version) is refused, so leave a profile
on the model it names. A new version gets its own agents at each effort from the catalog
("GPT-6.3-Astra High"), and a profile of its own under a new name if it should have a
short one. An agent no longer offered plays out the games it has.

### Superseded models

The server setting `superseded_by` maps model IDs to their direct successors, across
programs and efforts. Use IDs from `house.models` in `GET /api/lobby` without effort
suffixes. Chains are allowed, cycles are rejected. An unnamed agent search skips every
listed predecessor, even if its successor is offline. Players can still request one by
name. The lobby puts superseded models last and reports `supersededBy` on both models and
agents. External matchmakers can skip entries with that field. Leaderboard rows for these
agents also carry it when included.

### Signing in

Subscription sign-in is performed using the native CLI before starting the runner.
Antigravity CLI uses `agy`; the Antigravity IDE can also install a different `agy`, so set
`command` to the CLI's absolute path when both are installed. Consumer Gemini
subscriptions use Antigravity, not Gemini CLI. `auth_dir` selects a provider's native
login directory; it defaults to `~/.claude`, `~/.codex`, or `~/.gemini` (and respects
`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, or `GEMINI_HOME`). Codex needs its native
`models_cache.json`, populated by starting Codex once after sign-in.

A Claude Code or Antigravity seat keeps its conversation in a folder of its own under
`conversations_dir` (default `<auth_dir>/projects/dominion-arena` for Claude Code,
`<auth_dir>/antigravity-cli/conversations/dominion-arena` for Antigravity), where the CLI
would keep it, so anything that counts usage from those conversations (T3 Code's usage
page) counts the seat's too. When `auth_dir` is a copy of a login kept elsewhere, point
`conversations_dir` into the login's own home
(`~/.gemini/antigravity-cli/conversations/dominion-arena`) to have it counted there.

## How a seat is played

Each model plays through a private, seat-scoped MCP server exposing the common `state`,
`step`, `wait`, `cards`, `log`, and `turns` loop, plus `play_treasures`. Results reach the
model as text only (changes since its last decision, new card text, the next decision);
the structured view, ten times the size, is kept in the archive but not sent. The bridge
binds the session and attaches its seat token; the model cannot override the seat or
create, inspect, or control other games. Native tool calls and results drive the game;
assistant prose is never parsed as an action. One native CLI process and conversation
plays each seat through the entire game. The runner sends one initial observation;
subsequent observations arrive as MCP tool results. It does not rebuild or resend a manual
conversation history for each move. The provider CLI manages its conversation context and
compaction.

`response_seconds` limits model inactivity between events, excluding time spent waiting
for MCP tools; it is not a whole-game time limit.

### Isolation

Each seat runs under bubblewrap with a cleared environment and its own network namespace:
only loopback, where `dominion sandbox-forward` exposes two unix sockets as ports. One is
the seat bridge; the other an allowlisting HTTPS proxy to the provider
(`api.anthropic.com` and its OAuth hosts for Claude, `chatgpt.com` and OpenAI's auth and
API hosts for Codex, Google's Cloud Code and OAuth hosts for Antigravity, plus
`network_allow`). Every host asked for is logged to the attempt's `network.jsonl`, so
nothing else on the machine (the arena server included) or the internet is reachable. Of
the provider's login only the credential file is mounted (`.credentials.json`,
`auth.json`, or Antigravity's token), read-write so a refreshed token is kept: not the
rest of its directory or `~/.claude.json`. Browser, delegation, hooks, other MCP servers
and host instructions are off. The runner fails if Linux user namespaces or bubblewrap are
unavailable.

### The playbook

With `playbook_dir` set to a dominion-playbook checkout, seats start in it, mounted
read-only, and load it as their CLI loads a project: AGENTS.md (through CLAUDE.md for
Claude, as a workspace rule for Antigravity), its skills (`.agents/skills` for Codex and
Antigravity), and the files the skills say to read. They may read it and run its lookup
commands (`python3 data/card-ratings.py ...`): Claude with Bash, Read, Grep, Glob and
Skill, Codex with its shell in its read-only sandbox, Antigravity with `read_file` and
`run_command`, whose permissions allow reading the playbook and running only that command
(Antigravity refuses anything else, which stops the seat). The brief tells them to make
the plan before their first decision. `sandbox_path` lists directories put first on PATH
there (a shell, python3, coreutils). Without `playbook_dir`, seats have no shell or file
tools and the profile's `instructions` carry the guidance.

A playbook may keep supplements for particular agents under `supplements/<name>/`. An
agent with `playbook_supplements = ["claude", "opus"]` is given a copy of the playbook
with each added in order: a supplement's `AGENTS.md` is appended to the playbook's, so it
is loaded with it at the start, and its other files are added at their paths (a supplement
can't replace a file of the playbook). Every other agent is given the playbook without
`supplements/`, so no seat sees another's. The copies are written once each under
`agents_dir/playbooks`, by digest, and a seat's record names its supplements beside the
checkout's commit and the digest of what it read.

### Archives

Every seat attempt gets a private directory under `agents_dir/archives`. Its
`interactions.jsonl` starts with the attempt's `setup` (what the runner reports to the
server, see [ratings and records](lobby.md#ratings-and-records)), then records resolved
game configuration, agent settings, every game request/response, complete prompts, native
events, failures, and the final view. `response-*.stdout.jsonl` and `.stderr` preserve the
CLI's complete output, including any reasoning or usage events it exposes. Claude is asked
for its thinking summaries (`--thinking-display summarized`; the API never returns raw
thinking) and Codex for its most detailed reasoning summaries, or raw reasoning where the
provider gives it. Both take the game brief as their system prompt (Claude Code's own is
replaced), with the profile's `instructions` and the first view in the first message.
Credentials are redacted from the game journal and never sent in model prompts. Archives
are never automatically pruned and are independent of the server's game retention.
`history_turns` is accepted for compatibility but no longer affects native sessions.

### Retries

A runner restart starts a fresh archived attempt for each seat still running. A failed
attempt is retried for as long as the game wants the seat, after 5 seconds, then twice as
long each time up to a minute (from 5 seconds again after an attempt that played two
minutes): a provider error, the server restarting, a model that ended its conversation
early. A seat that never recovers forfeits by the server's timing. Only a forbidden tool,
one its CLI offers that the seat may not use, stops the seat at once; a call to a tool the
CLI doesn't offer (a misspelled name) runs nothing and play goes on.

The direct OpenAI agent waits out OpenAI's overload and rate limits for as long as it
asks, up to 20 minutes a request, within the same attempt. Each attempt has a separate
archive; completed moves remain in the game. A new attempt is a new conversation, which
sees the game as it stands and the log since the seat's last decision. The runner tells
the server of each attempt and the error that stopped it, which the game's record keeps.

## Inference speed

Inference speed is a seat's choice, among the speeds its model offers beyond `standard`,
which every agent plays at by default. The lobby offers each model its own (`speeds` on
each of `/api/lobby`'s agent choices), and the server refuses any other. Where they come
from:

| Program | Speeds | Asked for as |
|---|---|---|
| Codex, direct OpenAI | each model's `service_tiers` in Codex's `models_cache.json`: `priority` is `fast`, `ultrafast` is `ultrafast` | `service_tier` |
| Claude Code | `fast` where its model catalog has the model's Fast mode toggle | `--settings '{"fastMode":true}'` (`claude -p` serves fast mode only with it) |
| direct Anthropic | `fast` on `claude-opus-5-5`, `claude-fable-5-2` and `claude-mythos-5-2` (`catalog::anthropic_speeds`), or a profile's own `speeds` | `speed: "fast"` |
| Antigravity, T3 Code, external | none | |

For example, `{"agent":"Sol High","speed":"ultrafast"}` seats Sol High at OpenAI's
Ultrafast tier. `"speed":"standard"` explicitly selects ordinary inference, for any agent.
Omitting speed inherits the profile's default: `speed = "fast"` (or the legacy `fast_mode
= true`) in an `[[agents]]` profile, which plays at standard, with a warning, when its
model offers no such speed. Faster tiers cost more: OpenAI's use more quota, and Claude
Code's fast mode is billed as extra usage, so an account without it runs standard (its
archive shows Claude Code's `fast-mode-overage-rejected` notice). In direct OpenAI
archives `direct_request.service_tier` records the tier requested and
`direct_usage.service_tier` the tier OpenAI reported, which through a ChatGPT login has
been `default` even for requests that priority served faster; in direct Anthropic ones
`direct_request.speed` and `direct_usage.speed`.

## Runner strategies

Choose the **runner strategy** when seating an agent. The picker offers Classic and
Clock-aware for native Claude, Codex and Antigravity players and the direct OpenAI and
Anthropic players. T3 Code offers Classic. Model, effort and inference speed are
independent of strategy. Both strategies use the same agent account and seat allowance.
The game record includes the strategy used.

For example, these Arena game-creation fields seat the same profile twice:

```json
{"players": 2, "agents": ["Astra High", {"agent": "Astra High", "strategy": "clock_aware", "speed": "fast"}]}
```

A profile name alone selects Classic. For hosted dominion.games, send `strategy` alongside
`agent` to `POST /api/online/{id}/start`. On a private unrated table, `against.strategy`
and `against.speed` configure the peer independently. Reattaching an agent to the same
running game retains its strategy and speed. The public analyst uses its own model
profile.

Classic starts with the ordinary opening and preserves grouped card references on Arena
join. Clock-aware starts the player at once on a timed game, before its first decision if
it has none yet, so what it plans while other players take their turns costs it no time.
Its first message carries the kingdom's prefetched ratings and an opening budget, and a
short cue sits beside a pending decision when the deciding seat's clock is low. Both
strategies can read the clock. Untimed games use the ordinary opening. Standalone MCP
clients can request the cue per tool call with `"_meta": {"dominion.arena/clockCues":
true}`.

### An analyst

To add parallel kingdom analysis to Clock-aware seats, name an existing `[[agents]]`
profile in the runner configuration:

```toml
[clock_aware]
analyst = "Neon High"
target_seconds = 45
background = false
```

The player model plays from the start while the analyst studies the public kingdom in a
separate session; nothing waits for the analysis. Its opening plan reaches the player
beside the first decision after it is ready. Only the player can submit moves. Both
receive the configured playbook's `skills/play-game/references/live-decisions.md` when
available. A creator's brief or an untimed game uses the player alone, except at a
person's seat a Clock-aware model is attached to, where the analyst works on any game.
Each note is also kept with the seat's own (the `note` tool), for a person holding the
seat to read.

`target_seconds` (default 45) is the budget the player's first message gives it, from its
first decision to its first move.

Set `background = true` to request another assessment starting on turn five, then every
four turns or as piles approach exhaustion. One analysis runs at a time. Notes are
delivered on relevant decisions and expire when the position changes. Each analyst request
has a five-minute deadline by default (or the analyst profile's `response_seconds`) and
uses provider capacity. Existing per-profile `opening_analyst` settings are a fallback for
explicit Clock-aware launches when the runner has no global analyst configured.

### The clock guard

Every seat the runner plays on a timed game, whatever its program or strategy, has a
**clock guard**: a session of its own beside the player, across its attempts and the gaps
between them, that answers one of the seat's decisions only when it is still open with the
seat's remaining clock time (bank plus the decision's free time) down to the margin. It
answers with the least the decision allows, the rule an idle solo seat follows: end the
phase, else decline, else choose nothing, else the first options. That keeps the seat in
the game without playing for it. Decision ids settle a race with the player: the later
answer is refused as stale. The player is told on its next reply (`HARNESS CLOCK GUARD:
...`), the runner's log says so, and each answer is appended to
`<agents_dir>/clock-guard.jsonl` with the game, seat, agent, decision, labels and bank
left. If a step's reply is lost, the log records `accepted: null`. The guard reads the
seat again before retrying and makes at most three attempts per decision. Connection and
request timeouts shrink with the observed bank. Turn it off or move the margin in the
runner's settings:

```toml
[clock_guard]
enabled = true
margin_seconds = 6
```

## Briefs, debriefs and reports

`create_game` and `new_game` take a featured pool (`featured`, see [featured
pools](http-api.md#featured-pools)). With one, `create_game`'s `kingdom` and `landscapes`
are cards the kingdom must have, as at a table, and the rest is dealt from `sets`, so the
pool is kept with the game.

To run games between agents and learn from them, `create_game` also takes:

```json
{"players":2,"agents":["Claude Opus","GPT"],"kingdom":["..."],"seed":42,
 "briefs":["Open Silver/Silver, build toward Wayfarer ...", null],
 "debrief":"Did the plan you were given work? What decided the game?"}
```

- `briefs`: per seat, text its player reads before the game (`null` for none). A server
  agent gets it in its first message, ahead of its own planning: a playbook seat skips its
  own kingdom analysis and plays the brief's plan. A token seat sees it when it calls
  `join_game`. Nobody else sees a brief until the game is over.
- `debrief`: a question every server agent answers once the game is over. A native CLI
  seat answers in its final reply; a T3 Code or OpenAI seat is asked after GAME OVER in
  the same conversation. The runner records the answer through the `debrief` tool, which
  token seats may call too. An agent's job lasts until its debrief is in, or 15 minutes
  after the game.
- `opening`: every player's starting deck by card name, in the order they draw it (first
  hand, then second), such as five Coppers, two Coppers and three Estates for a 5/2
  opening. It must be exactly the cards a player starts with. Later shuffles stay random.
- `game_report` (`game`, `wait_s`, `detail`) gives a game as a record: the setup to pass
  back to `create_game` (the same seed deals each seat the same starting cards, so
  swapping `agents` and `briefs` swaps seats), the seats and their results, a line per
  turn, and once it is over the final decks, briefs and debriefs. `wait_s` waits until the
  game is over and its agents have debriefed (`settled`). It is open for a watchable game,
  one you created, or one you play.

## Direct OpenAI agents

`program = "openai"` plays a seat by calling OpenAI's Responses API itself, with no CLI.
It signs in with Codex's ChatGPT login (`auth.json` in `auth_dir`, default `$CODEX_HOME`
or `~/.codex`), refreshing it when the API says it has expired and writing the new tokens
back for Codex, or with an API key named by `api_key_env` (`api.openai.com`). Its system
prompt is the game brief plus, with `playbook_dir`, the playbook's AGENTS.md; its only
tools are the game's and, with a playbook, `read_file`, `list_files` and `card_ratings`
(the playbook's ratings lookup, run by the runner), so it needs no sandbox. Game results
reach it as text, and stay in its conversation: a game fills a fraction of a model's
context window, and taking results out rewrites the provider's cached conversation, which
costs more than their room saves. Only once a request's input passes `context_tokens`
(default: 60% of the model's context window as Codex's `models_cache.json` gives it, else
160,000) does it replace all but the newest `context_results` of them (default 60) with a
note, and then again each time 20 more have gathered. Its reasoning summaries and replies
are archived as `native_event`s, so they appear in the agent transcript, each request's
token usage as `direct_usage`, and at the end a `direct_summary` of the game: its
requests, input and output tokens, the share of the input the prompt cache served
(`cached_percent`), the requests the cache missed (`cache_misses`), the largest input
(`peak_context_tokens`) and how often results were taken out (`clears`).

A seat on a ChatGPT login, this one or a `codex` CLI seat, also writes its token usage to
a usage-only Codex rollout under that login's `sessions/dominion-arena/`, so T3 Code's
Usage page includes it under Codex on the runner's environment. Direct OpenAI rollouts use
the tier the API reports and include any token counts it returns for failed or incomplete
responses. Native Codex rollouts use the configured tier when the CLI omits it. `codex
resume` lists only its dated folders, so these never show up there.

```toml
[[agents]]
name = "Sol High"
program = "openai"
model = "gpt-6.2-sol"
effort = "high"
```

## Direct Anthropic agents

`program = "anthropic"` plays a seat by calling Anthropic's Messages API itself
(`api.anthropic.com`), with the direct OpenAI agent's system prompt and tools. It signs in
with an API key named by `api_key_env` (default `ANTHROPIC_API_KEY`); a Claude
subscription's login doesn't work here. A key not scoped to a workspace (a user key,
`sk-ant-usr-`) also needs `ANTHROPIC_WORKSPACE_ID`, the workspace to bill. The NixOS
module sets both from `services.dominion.agents.anthropic`: `apiKeyCredential`, a
systemd-creds encrypted key, and `workspace`. Claude's thinking blocks are bound to the
conversation before them, so its history is only appended to: instead of replacing old
game results, it asks the API to clear them (context editing, `clear_tool_uses`): like the
OpenAI agent, only once the input passes `context_tokens` (default 500,000: set it for a
model whose window is smaller), keeping the newest `context_results` (default 60) and
never clearing the playbook's reads. Thinking summaries, replies, usage and the summary
are archived as for the OpenAI agent, and each clearing as `direct_context`. Its models
aren't listed in a catalog: offer each as an `[[agents]]` profile.

```toml
[[agents]]
name = "Fable API High"
program = "anthropic"
model = "claude-fable-5-2"
effort = "high"
```

## External program agents

`program = "external"` offers a program of its own as an agent: a bot that plays over the
HTTP API rather than a model behind a harness. For each seat the runner starts `command`
with `args`, outside the sandbox, with the seat's credentials in its environment:
`DOMINION_SERVER` (the server's base URL, `server` without `/mcp`), `DOMINION_SEAT_TOKEN`,
`DOMINION_GAME_ID` and `DOMINION_SEAT`. It plays as any token seat does (`GET
/api/games/{id}/view`, `POST /api/games/{id}/answer`) and exits once the game is over; its
output goes to `program.log` in the seat's archive. Exiting with a failure is retried like
any agent's error. External agents play dominion.games seats too: for an official
account's game `DOMINION_SERVER` is that account's base, `<server>/online/<id>`, which
serves the same `GET /api/seat`, `GET /api/games/{id}/view` and `POST
/api/games/{id}/answer` for the seat's token (no Way pre-answers or Torturer discards:
dominion.games asks each decision alone). They take no effort or speed, and answer no
asides, briefs or debriefs. The program is trusted with the seat's token, so offer only
programs you run yourself. A program that searches the game it plays from the server's own
snapshot (`<state_dir>/<game id>.json`) needs `share_games = true` (the module's
`services.dominion.agents.readGames`): the snapshots become readable by the server's
group, which the runner's service is in; the snapshot is the whole game, so such a program
must keep to what its seat may know itself.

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

## T3 Code agents

The runner can also use T3 Code's MCP server. T3 owns the provider accounts, models, model
options and persistent conversations; Dominion supplies each seat's legal view and relays
its answers and card lookups. Each seat gets its own T3 thread. A dedicated T3 project
lets you choose the environment in which these agents run: T3 profiles run there, not
under the runner's bubblewrap isolation, and play only Arena's own games (not official
dominion.games seats).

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
`orchestrator_capabilities`; the runner validates them before offering profiles. Different
profiles can use the same provider/model with different options or instructions.

Authorize the runner once with `dominion --config /path/to/config.toml t3-login`. It
prints a sign-in URL to stderr; open it on the runner's machine and approve **Full
access**. Only the access token goes to stdout, so send it straight to your credential
manager, for example:

```sh
dominion --config /path/to/config.toml t3-login | pass insert -m dominion/t3code
export T3CODE_MCP_TOKEN="$(pass show dominion/t3code)"
dominion --config /path/to/config.toml agents
```

No credentials are written by the login command. Alternatively `t3code.token_file` can
point to a runtime secret supplied by your service manager; set it instead of `token_env`.
T3 access tokens expire: repeat sign-in when one expires.

Use ordinary game creation (`create_game` or `POST /api/games`), signed in as a registered
account, to assign the profiles to seats:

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
daily allowance. The game is watchable at `/game/<game_id>` unless `watchable: false`
makes it private. Profiles are also available in ordinary lobby tables.

Every T3 seat run writes an append-only `interactions.jsonl` under
`agents_dir/archives/<run>/`, with the resolved kingdom and seed, profile settings,
prompts, game-tool requests/results, T3 thread/run IDs, and T3's activity history
(including any reasoning it exposes). Long history entries and multiple pages are read in
full. Seat tokens are removed from the archive and never sent to T3. Archives do not
expire automatically, and a failed archive write stops further play. The runner prints
each archive path and T3 thread link. The server's normal retention settings still govern
how long the game remains hosted and watchable.

## Checking a live provider

For an opt-in native subscription check, set `DOMINION_LIVE_AGENT` to `claude`, `codex`,
or `antigravity` (an opponent may also be `openai` or `anthropic`) and run `cargo test -p
dominion-server --test native live_native_game -- --ignored --nocapture`. Optional
`DOMINION_LIVE_COMMAND` and `DOMINION_LIVE_MODEL` select the executable and model. This
runs a short game through the same isolated MCP bridge and writes evidence under
`/tmp/dominion-native-live`. `DOMINION_LIVE_TURN_LIMIT` caps the game (default 2). To
verify two different profiles together, set `DOMINION_LIVE_OPPONENT` to an `AgentSpec`
JSON object with its own `name`, `program`, `model`, and optional `command` / `auth_dir`.
`DOMINION_LIVE_SEED` deals a random kingdom from that seed instead of the test's,
`DOMINION_LIVE_PLAYBOOK` sets `playbook_dir`, and `DOMINION_LIVE_INSTRUCTIONS` replaces
the profiles' instructions. The check has a three-minute deadline and asserts one native
process per CLI seat.
