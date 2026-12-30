# Running a server

`dominion serve` hosts games for people, bots and models. It serves the web client at `/`,
the [HTTP API](http-api.md) at `/api` and [MCP](mcp.md) at `/mcp`.

```sh
cargo run -p dominion-server -- serve                      # http://127.0.0.1:7317, no web client
nix run .#dominion-with-web -- serve                       # with the web client
cargo run -p dominion-server -- serve --ephemeral          # keep games in memory only
```

Card art comes from a local [asset cache](#card-art-and-sounds). Models play through [the
server's agents](agents.md), a separate process.

## Limits and a public server

What one address or account may do is limited: accounts registered and guests made per
hour, sign-in attempts, games created by hand, kingdoms dealt, table changes, messages.
Behind a reverse proxy set `trust_proxy` so the limits see the client's address, and
`public_url` so the session cookie is HTTPS-only. A request that changes something and
names another site as its `Origin` is refused. The server hosts at most `max_games`
unfinished games.

`registration = false` and `guests = false` close the server to strangers, and
[invites](lobby.md#invites) let in the people you choose.

## Saved games

The server saves each game to `state_dir/<game id>.json` after every change and resumes it
on startup. The file holds the seat tokens, so it is private to the server's user unless
`share_games` is set. One server uses the directory at a time.

The server acknowledges a change only after writing and syncing the snapshot. A failure
before the file is replaced leaves the game unchanged. If the file was replaced but the
directory could not be synced, the server reports an uncertain save and pauses that game
while it retries. Fetch the current view before submitting another move. See [snapshots
and streams](recording.md#snapshots-and-streams).

**Expiry.** The server stops hosting finished games after `keep_finished_days` and
unfinished ones nobody has touched after `keep_idle_days` (0: never), moving their files
to `state_dir/expired/`. No game file is ever deleted, and an expired game's id is never
reused. An expired game can still be opened: its players' seats and anyone allowed to
watch it see it as it was left, read from `expired/` when asked for, and nothing more can
be done in it.

**Backups.** Keep the hidden `state_dir/.game-epoch.json` file with the games when moving
or backing up the directory. Each server startup advances it before clients can reconnect.
A restored game's change counters then start above the values a page could still hold from
the previous run.

**Accounts and history.** Accounts, sessions and finished games' records are in
`state_dir/dominion.sqlite` (in memory with `--ephemeral`). A game's record and what it
does to its players' ratings and tallies are written together or not at all, and a server
that stopped in between finds the record there when it starts again. Tables, searches and
chat are the running server's only.

## Event streams

Every game the server saves is also recorded as a `dominion/events@1` stream, with every
card's face and every shuffle's order ([the format](../protocol/events.md)). It is beside
the snapshot: `<game id>.events.jsonl`, one JSON object per line, or `.events.cbor`, a
CBOR sequence, as `events_encoding` says when the game starts. Its first record says the
schema, the viewer (`full`) and the game. It is appended to as the game is played and goes
to `expired/` with the snapshot. It holds no undo: after one it is rewritten as the stream
of the game as it now stands. After a crash the server cuts it back to what the snapshot
says was written and goes on from there.

Recording is a side record. Whatever goes wrong with it (a recorder fault, a stream file
that doesn't hold what the snapshot says, a game saved by another build, writes that keep
failing) stops that game's recording, never the game. Its stream is then renamed `<game
id>.incomplete.events.<jsonl|cbor>`, as it is, and the game is reported at startup.

`record_events = false` (or `serve --record-events false`) records no new games, so a
server can be deployed with recording off and turned on later. Games already recording go
on. [`dominion games backfill`](#backfilling-event-streams) writes the streams of games
that have none.

## Settings

Settings live in `$XDG_CONFIG_HOME/dominion/config.toml`, or the file `--config` names.
Flags override them. It is one file for every `dominion` command. In TOML, plain keys must
come before the first `[table]`, so gather the tables below at its end.

Three groups are described elsewhere: [official dominion.games
accounts](../crates/dominion-online/README.md#setup) (`online_*`), [serving the
dominion.games client](official-client.md) (`official_*`), and the runner's
[`[clock_aware]`](agents.md#an-analyst), [`[clock_guard]`](agents.md#the-clock-guard) and
[`[t3code]`](agents.md#t3-code-agents).

### Serving

```toml
listen = "127.0.0.1"           # address to listen on
port = 7317
allowed_hosts = []             # extra Host header values to accept
public_url = "https://dominion.example"  # where people reach it, behind a proxy: accepted as Host; https makes cookies HTTPS-only
trust_proxy = false            # take clients' addresses from X-Forwarded-For (only behind a proxy that sets it)
session_idle_minutes = 1440    # close an MCP session after this long without a call (0: never)
web_dir = "/srv/dominion/web"  # the built web client served at / (default $DOMINION_WEB_DIR, else none)
assets_dir = "/srv/dominion/assets"  # asset cache, also for `assets sync` (default $XDG_CACHE_HOME/dominion/assets)
agent_socket = "/run/dominion/agents.sock"  # where the runner of the server's agents connects (default: none)
control_socket = "/run/dominion/control.sock"  # where `dominion games` reaches the server; owner only (default: none)
```

### Saving games

```toml
persist = true                 # save games and resume them on restart
state_dir = "/srv/dominion/games"  # where (absolute; default $XDG_STATE_HOME/dominion/games)
max_games = 1000               # the most unfinished games at once
keep_finished_days = 7         # move finished games this old to state_dir/expired (0: never)
keep_idle_days = 30            # and unfinished games nobody has touched for this long (0: never)
share_games = false            # let the server's group read the games' snapshots (an external agent's search)
record_events = true           # record new games as event streams (games already recording go on)
events_encoding = "jsonl"      # what new games' streams are written in: jsonl or cbor
```

### Accounts and play

```toml
registration = true            # new accounts can be registered
guests = true                  # people can play without an account
admins = []                    # registered accounts that manage invites, leaderboards and the agents' cards
banned_cards = []              # dominion.games' Banned cards list, for everyone who hasn't set their own
away_minutes = 5               # in a timed game, the deciding player forfeits after this long disconnected (0: never)
decision_minutes = 30          # or after this long over one decision (0: never)
leaderboard_hidden = []        # initial list of account names until leaderboard_file exists
# leaderboard_file = "/path/to/leaderboard.toml"  # default $XDG_CONFIG_HOME/dominion/leaderboard.toml
# pools_file = "/path/to/pools.toml"              # default $XDG_CONFIG_HOME/dominion/pools.toml
# table_seed = 1               # deal every lobby table's game with this seed, for reproducible tests (never on a server people play on)

# A bot made for a registered account and keyed from a file (`dk_...`), each start
# [[bots]]
# name = "Ada Matches"
# owner = "Ada"
# key_file = "/run/credentials/dominion.service/ada-matches-key"

# Players rated here and on dominion.games, with their skill (mu) there
# [[official_skill_anchors]]
# player = "Claude Opus"
# skill = 41.2
```

### Who may seat the server's agents

```toml
agent_seats_per_day = 5        # seats one registered player may fill with them a day (0: no limit)
agent_players = ["Ada", "Ada Agents"]  # the accounts (players' or bots') that may (default: every registered player)
superseded_by = { "gemini-4-hydrogen" = "gemini-helium", "gpt-6.2-astra" = "gpt-6.3-astra" }
# agent_cards_file = "/path/to/agent-cards.toml"  # the cards they don't play, as admins set them; default $XDG_CONFIG_HOME/dominion/agent-cards.toml

# An account that may seat them, with its bots, in this many games at once
# [[agent_limits]]
# player = "Bo"
# games_at_once = 1

# The cards and sets each of them doesn't play, until agent_cards_file exists
# [agent_excluded_cards]
# "TGG Search" = ["Arcana"]
```

### The web client

```toml
web_animations = true          # show cards moving
web_animation_speed = "standard"  # slow, standard, sprightly, swift, speedy or none (dominion.games' Animation Type)
web_move_kingdom = true        # on other players' turns the kingdom drops and their play row goes above it
web_confirm_single = false     # a single card to trash, discard, exile or topdeck waits for a button
web_background = "inheritance" # the painting under the table, from the asset cache's images/large ("" for none)
web_sounds = true              # play dominion.games' sounds (from the asset cache)
web_volume = 0.5               # their volume, 0.0 to 1.0
```

### The runner

`dominion agents` reads these, `agent_socket` and `server`.

```toml
agents_dir = "/srv/dominion/agents"  # where the agents run and log (default $XDG_STATE_HOME/dominion/agents)
playbook_dir = "/srv/dominion-playbook"  # a dominion-playbook checkout seats start in (read-only)
sandbox_path = ["/run/current-system/sw/bin"]  # put first on PATH in the seats' sandbox
network_allow = []             # hosts seats may reach beyond their provider's (`*.example.com` too)

# What the runner offers (default, with no catalogs: Claude Opus, Claude Sonnet, Codex).
# `command` (default claude, codex, or agy on PATH) and `about` (for the lobby) are
# optional too
# [[agents]]
# name = "Claude Opus"
# program = "claude"           # claude, codex, antigravity, openai or anthropic (direct API), external, or t3code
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

# Providers whose models are each offered, at each effort (see "Catalogs" in agents.md)
# [[catalogs]]
# program = "claude"           # claude, codex, antigravity or openai
# models = ["claude-opus-*", "claude-fable-*"]  # default: every model listed
# exclude = ["claude-*-4-*"]
# efforts = ["high", "max"]    # default: every effort the model has
# tag = "Codex"                # appended to the agents' names
# (and command, auth_dir, conversations_dir, instructions, response_seconds, api_key_env,
#  context_tokens, context_results)
```

### Terminal commands

```toml
server = "http://127.0.0.1:7317/mcp"  # play, agents, study: the endpoint to connect to (default: at listen and port)
reconnect_seconds = 30         # play: how long to keep trying to reach a server that went away
solo_dir = "/srv/dominion/solo"    # solo: where its games are kept (default $XDG_STATE_HOME/dominion/solo)
studies_dir = "/srv/dominion/studies"  # study: where its journals are kept (default $XDG_STATE_HOME/dominion/studies)
```

## NixOS

The flake's `nixosModules.default` runs the server as a service:

- `services.dominion.enable` turns it on, and `services.dominion.settings` holds the
  settings above. `state_dir` and `assets_dir` default to `/var/lib/dominion/games` and
  `/var/cache/dominion/assets`.
- `services.dominion.syncAssets` fills the asset cache at boot.
- `services.dominion.agents` runs the server's own agents as `user`, with that account's
  logins (and subscriptions). It sets `agent_socket` to `/run/dominion/agents.sock`,
  reachable by the `dominion` group, which the runner's service joins.
- `services.dominion.onlineAccounts` keeps [official
  accounts](../crates/dominion-online/README.md#on-nixos) connected.

The agent setup lives in the module, so a host's configuration only needs to choose:

```nix
services.dominion.agents = {
  enable = true;
  user = "alice";
  claude = pkgs.claude-code;      # for claude agents; default: the user's PATH
  codex = pkgs.codex;             # for codex agents (openai agents need only its login)
  antigravity = pkgs.antigravity-cli;
};
```

`profiles` defaults to [`nix/agents.nix`](../nix/agents.nix) and `catalogs` to
[`nix/catalogs.nix`](../nix/catalogs.nix). `playbook` defaults to the flake's
`dominion-playbook` input, which the agents start in. The runner's PATH gets the given
CLIs and bubblewrap, and the agents' sandbox a shell, coreutils, grep, sed, find and
python3 (`sandbox_path`). `services.dominion.agents.settings` still sets any runner
setting directly.

## Managing games

`dominion games` talks to a running server over `control_socket`, which only the server's
user can reach. The NixOS module sets it and installs `dominion-games` for root: `sudo
dominion-games list`.

| Command | |
| --- | --- |
| `list` | every game the server hosts: finished or not, how long idle, where it came from, players |
| `retire ID...` | stop hosting games at once, moving their files to `expired/` as `keep_idle_days` would. It refuses an unfinished game of a lobby table or the server's agents, which ends by resigning |
| `drain [--wait]` | before a planned restart, stop official accounts starting games. `--wait` returns once none is running |
| [`void ID...`](#voiding-games) | take finished rated games out of the ratings |
| [`rate ID...`](#rating-games) | rate finished unrated or voided games |
| [`seed-rating AGENT --from ACCOUNT`](#starting-an-agent-at-another-rating) | start a new agent at another account's rating |
| [`backfill`](#backfilling-event-streams) | write the event streams of games that have none, with the server stopped |

Drain before restarting because the official server's clock runs while ours is down, and a
restart mid-game can cost a seat the game. A restarted server starts undrained. `drain
--cancel` stops draining without a restart.

### Voiding games

`dominion games void ID... [--dry-run]` takes finished rated games out of the record and
off their players' tallies of games and wins. It works every rating out again from the
rated records left, each in its card pool, in the order the games ended, and prints each
rating (and its card pool) and tally it changes. It refuses unless the records as they
stand give exactly the ratings kept.

A rated game is voided as it ends when a seat of the server's agents is abandoned: that is
an agent failing to play, which says nothing of anyone's skill.

A voided game counts toward nothing: no rating, the leaderboard, a player's rated or Arena
games and wins, their head-to-head records, or the line of their rating. Nothing is
deleted. The game's files stay, and its record keeps when it was voided (`voided`, beside
`rated: false`), so it is told apart from a game that was never rated. The History (and a
player's games) leaves it out unless its Voided switch is on, and then shows it dimmed and
badged Voided. The Rated filter leaves it out whatever that switch says.

Games voided before records kept that say only `rated: false` and still count among their
players' Arena games. `dominion games void --record-only ID...` marks them voided (when it
is run) and takes them off those tallies, changing no rating. It refuses a game that is
rated, voided already, or had a seat of no account.

### Rating games

`dominion games rate ID... [--seat [GAME:]SEAT=ACCOUNT]... [--dry-run]` does the reverse.
It gives each token seat named by `--seat` (numbered from 0) that account, counts each
game for every account it didn't count for, and works every rating out again from the
rated records, these among them, in the order the games ended.

A voided game's seat may be given another account: void a game rated with the wrong
account on a seat, then rate it again. It refuses a game left with a seat of no account,
or with one account in two seats, and, like a void, unless the records give exactly the
ratings kept.

### Starting an agent at another rating

`dominion games seed-rating AGENT --from ACCOUNT` gives a house agent with no rated games
the current rating of an account with rated games. It copies only the rating, leaving the
agent with a new player's uncertainty and no inherited results. Arena stores the starting
value once and uses it when recalculating ratings, even if the source account's rating
changes.

### Backfilling event streams

`dominion games backfill` writes `dominion/events@1` streams for the saved games, in
`state_dir` and `expired/`, that have no whole stream. They were saved before the server
recorded them or while `record_events` was off, or their recording stopped. It takes the
state directory's lock, so stop the server first. `--dry-run` converts and checks every
game, writes nothing, and can run beside the server.

```sh
sudo dominion-games backfill --dry-run
sudo systemctl stop dominion && sudo dominion-games backfill; sudo systemctl start dominion
```

Each game is played again from its saved config and answers with recording on. Its stream
is written only if that is the saved game exactly: every log entry, the final state and
the outcome, with the stream replaying to it. It is written beside the snapshot,
atomically and synced, in `events_encoding` (`--events-encoding`), never over a stream
already there. Snapshots are never touched, and an incomplete stream is kept as it is.
Running it again changes nothing, and stopping it midway loses nothing.

**Reconstructed streams.** Such a stream's first record says it was `reconstructed`, when,
and the history it was built from: the number of answers and undos and a SHA-256 digest of
them as the snapshot keeps them. A stream is the game's only while that is the game's
history, and the server checks this at startup and before serving it. A game undone, even
one finished again the same way, has another history. Its stream is then stale: it is set
aside as `<game id>.stale.events.<jsonl|cbor>` and never served, and the next backfill
writes the game's afresh.

**Games still open.** A hosted game in progress is left for a later run, since its table
goes on unrecorded. A finished one is written even while its rules still allow an undo (as
games made directly do until retired), but the server serves its stream only once the game
can't change.

**The report.** Each game has a line:

- converted
- converted, undoable: written, served once it can't change
- has a stream
- stale stream: why, where it is set aside and what then happened to the game
- in progress
- not convertible, and why: answers not all kept, or where the game now plays differently,
  with the log entries that differ

The totals follow.

## Card art and sounds

`dominion assets sync` downloads the card art, frame templates, icons, fonts and sounds of
[dominion.games](https://dominion.games) into a local cache (`assets_dir`, or `--dir`) and
writes `manifest.json` there, which maps every card to its art and templates and lists
what couldn't be found. It reads the card tables out of the site's current client, skips
files it already has (`--force` fetches them again) and prints what is covered;
`--dry-run` only reports what it would fetch. `dominion assets path` prints the directory.
These assets belong to their owners: they are only cached locally for personal use and are
never part of this repository or its package.
