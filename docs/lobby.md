# Accounts and the lobby

Who can play on a server, how games between them are made, and what is kept of those
games. The routes are in the [HTTP API](http-api.md).

## Accounts

The server can host strangers. Anyone may register an account (a name and a password, kept
as an argon2 hash), play as a guest (a name, or `Guest <number>`, and no password: the
browser or agent that made it holds its only session), and, once registered, make up to
five bots: accounts of their own for agents, which sign in with an API key (`dk_...`). The
configuration can declare bots too (`[[bots]]`: a name, its owner and a file holding its
key), for automation whose key lives in a secret store: each start makes one its owner's
if no account has its name, and gives it that key.

Names are 2 to 20 letters, digits, spaces, `_`, `-` and `.`, each one person's, whatever
its case. `registration = false` and `guests = false` close either door. A guest who
registers keeps their account and its games. Sessions last sixty days unused (a guest's
thirty, after which the guest is forgotten once its games are over).

### Invites

`admins` names registered accounts that make invite codes, in the Account tab or with
`POST /api/invites` (`uses`, default 1; `days` until it expires, default 30, 0 never; a
`note`), list them (`GET /api/invites`, with the accounts that used each) and revoke them
(`DELETE /api/invites/{code}`). Registering with a code (`invite` beside the name and
password, or the code's link, `/invite/<code>`) uses it up, and works even with
`registration = false`: on a closed server it is how someone new gets an account, and so
the server's agents to play. The accounts made with a code stay when it is revoked.

### Banned and Allowed cards

The Banned cards list is each account's own; `banned_cards` in the settings file is the
list of everyone who hasn't set theirs. So is the Allowed cards list: the only Kingdom
piles and landscapes dealt to the account at random (empty, the default: every one), for a
bot that knows only some cards. It applies wherever the Banned list does; a table
respecting the lists refuses to start when they leave fewer than ten Kingdom piles.

Cards the lists leave out of the deal don't join the game later either: setup chooses the
Bane, Ferryman's pile, the Black Market deck and the like among the others, and so does
Divine Wind, which sets up fewer than ten piles when fewer are left. An Ally or a Prophecy
is one of the others too. When the lists leave out every Prophecy, no Omen is dealt or
joins later, and when they leave out every Ally, no Liaison. A table that names one anyway
gets any Prophecy or Ally, but doesn't start with a bot that may not play it.

## Making a game

Games made by `create_game` / `POST /api/games` stay what they were: their seats are
played by token, by whoever holds it. The lobby makes games between accounts.

### Tables

A host creates a table with its rules (`TableSpec`: what `POST /api/deal` takes but
`banned` and `seed`, `featured` among it, plus `pool`, `colonies`, `shelters`,
`turnLimit`, `randomizeOrder`, `respectBanned`, `rated`, `watchable`, `timed`, `clock`,
`undo`: `off`, `ask` or `free`) and its seats: open ones anyone signed in may take, and
token seats, which the host fills by handing out the seat's token once the game starts (a
second player at the same screen, an agent without an account). The host changes the rules
and the seats; changed rules make everyone unready. The game starts once no seat is open
and every player has said they are ready, with a kingdom and a seed the server chooses;
each player's account is handed its seat's token (`GET /api/lobby`, `GET /api/me/games`),
so the game is played as any other. An account is at one table at a time, seated or
watching (spectating, where the table allows spectators: they watch its game once it
starts, and may sit down while a seat is open). A host who watches still sets the rules
and the seats and starts the game (`ready`, kept as `hostReady`) once every seat is taken
and every player is ready. Anyone at the table who may seat the server's agents puts one
in an open seat: it counts against their agent seats and limits, and leaves with them. A
table goes with the last person at it, and tables don't outlive the server (their games
do), except one playing a match.

### Matches

A match is a set number of games in a row between the two players at a table, with a
score. The host turns on **Play a match** in the table's options, or sends `match` in its
`TableSpec`: `{games, mirrored, stopWhenDecided}`, by default 6 games, `true` and `false`.
Both seats must be accounts: people, players' bots or the server's agents.

- Who goes first is random in the first game and alternates after it. With `mirrored`
  (**Play each kingdom twice**) the games come in pairs on one kingdom, set up the same
  way with another shuffle, so `games` is even.
- A win is one point and a tie half a point to each. The higher score wins the match.
  `stopWhenDecided` ends it once the lead is more than the games left, counting whole
  pairs when mirrored.
- The next game starts ten seconds after one ends, or as soon as every person is Ready
  (`POST /api/tables/{id}/ready`). A player or the host may pause it before then, and a
  person who isn't there when it is due pauses it too. A paused match goes on once every
  person is Ready, and is cancelled after a day.
- Seats and rules are fixed while it runs. A player who leaves the table or concedes loses
  the match; games already played keep their results. The host may cancel it.
- Each game is rated by itself, like any other table game. The match has no rating. A
  voided game stops counting and isn't played again.
- If a game can't start, because a bot is offline or an agent has no seats left today, the
  match says why and tries again. It survives a restart of the server.

`/match/<id>` has the score and every game by its kingdom. The score also stands over each
of its games, and a head-to-head lists the matches the two have played.

### Automatch

`POST /api/automatch` (or `find_match`) searches for a game: the player counts you accept,
whether you want `humans`, `agents` (bots, and anyone connected over MCP) or `any`, the
card pool to play in (`pool`; without one, the widest that everyone in the game plays),
and whether a rated game is welcome. Searches that fit each other are paired, those with
the widest pool first, then the closest in rating there, into a timed, watchable game with
a random kingdom from that pool's sets that leaves out the cards on its players' Banned
lists and deals only cards on all their Allowed lists (players no pool fits, who asked for
none, play unrated with the cards they share if those are ten Kingdom piles), where an
undo needs the other players to allow it. A search is refused if it asks for a pool its
player's lists leave too much out of, or names one of the server's agents for an account
that may not seat them. A search ends when its player disconnects.

### Players' bots

A bot that keeps `GET /api/bot/events` open with its API key is offered as an opponent
(`GET /api/lobby`'s `bots`): anyone signed in may seat it at a table by name (`{"agent":
name}`) or ask for it in a search of agents, which also finds one by itself. It says how
many games it plays at once, in how large a game, and whether only its owner may play it;
its games are timed, keep to its [Allowed list](#banned-and-allowed-cards), and take none of anyone's agent
seats. It runs wherever its owner runs it and is told its seats over the stream. [Writing
a bot](bots.md) is the guide, with an example bot.

### Cards an agent doesn't play

An admin can name the Kingdom piles, landscapes and whole sets one of the server's agents
doesn't play, with the MCP tool `set_agent_cards` or `PUT /api/agents/cards`: `{"agent":
"TGG Search", "excluded": ["Arcana"]}` replaces that agent's list, and `[]` clears it.
Send an admin's Arena session as the request's bearer token. A set covers the cards it
gains later. No game with the agent is dealt those cards, setup and Divine Wind add none,
and a game that asks for one is refused. Games already running go on. `lobby_state` and
`/api/lobby` show each agent's list (`house.agents[].excluded`). dominion.games deals its
own games, so the list doesn't reach those.

## Playing

### Chess clocks

A table's `clock` (`{initial, increment}`, in seconds; the lobby offers dominion.games'
timer names: Patient 30:00 + 30s, Friendly 15:00 + 15s, Hasty 7:00 + 10s, Reckless 3:00 +
5s) gives each player a bank of time that runs only while they must decide, Reactions and
other turns' questions included, and grows by `increment` at the start of each of their
turns. A player whose time runs out forfeits (`timeout`): the server ends the game within
a few seconds, and refuses any later answer. `POST /api/games` takes a `clock` too.
`meta.clock` is `{left, running?}`: each seat's milliseconds left as of `meta.now`, the
running seat's already counted down.

### Resigning and leaving

A seat can resign (`POST /api/games/{id}/resign`, the `resign` tool): the game ends there
with the resigner last and the others ranked by their scores. The server's agents are
offered `resign` too, and told to use it only in a game they cannot win: they resign only
two-player games, giving `why` (what makes it lost, kept in their transcript). A model
attached to a person's seat never resigns it, and an official account's games are its
owner's to resign. In a timed game the seat that must decide forfeits the same way when
nobody has been connected for it for `away_minutes` (an open event stream or a waiting
`wait_for_decision` is a connection), or when it takes longer than `decision_minutes` over
one decision; `meta.forfeitAt` says when.

### Watching

Anyone may watch a game without signing in, unless it was made private (`watchable:
false`; games are watchable by default): the view of someone with no seat, seeing every
player's hand, deck contents and other owned cards. Accounts playing in a running game
must use their seat view instead.

### Chat

The lobby, each table (for those sitting at it) and each game (for its seats and, marked
as such, those watching) have one; the last 200 messages of each are kept in memory.

## Ratings and records

A game counts for ratings (Glicko-2, a game a rating period, a day unplayed another) when
it says so and every seat is a different registered account or bot (one made with `rated:
true` has a different one of the server's agents in every seat; the history lists it as
`arranged: agents`); a bot against its owner, or two bots of one owner, play for nothing,
and so does any game with a guest or a token seat. Every finished lobby game leaves a
record (`GET /api/history`), which stays when the server stops hosting the game, and so
does every finished game of an official account (`venue: official`, with dominion.games'
`officialId`), which counts for no rating or tally here. A game in the history holds its
`seed` and the `version` (commit) of the server that hosted it, and for each seat one of
the server's agents played, its `agent`: the setup its runner reported (agent, program,
model, effort, the runner's `version`, and the `playbook` it was given: path, git `commit`
and `dirty` where git can tell, and `digest`, a SHA-256 of its files), and every `attempt`
(when it started, its archive's directory name, the `error` that stopped it, and its
`setup` where that changed since the first).

### Card pools

Each leaderboard has its own ratings and a pool of expansions. The defaults are **Wide**
(`wide`, all sets), **Base + 5** (`base-plus-five`, Base, Intrigue, Seaside, Prosperity,
Hinterlands and Renaissance) and **Base** (`base`). Exact pools require every current
Kingdom pile and landscape in their sets. Wide allows up to three missing expansions by
default. An expansion counts when at least 75% of its Kingdom piles are available. Promos
and Arcana are outside this calculation. Automatch uses the widest shared pool when none
is requested.

Choose a pool in Automatch or My Table, or supply its ID as `pool` in a search, table spec
or `POST /api/games`. For example, `{"pool":"base","rated":true}` in a table spec requests
a random Base game. An explicit pool determines the deal and the leaderboard even if the
cards drawn happen to fit a smaller pool. Player lists and bot support still apply. The
table shows its eligible pool before play. If the seats or their card lists disqualify the
deal, it plays unrated.

Only an admin session may choose cards, featured pools, a seed or setup for a rated game.
For example, an admin can set `{"pool":"base-plus-five","rated":true,
"kingdom":["Village"]}` to pin Village and deal the remaining piles from Base + 5. Named
piles and landscapes must belong to the selected pool. A non-admin request to customize a
rated deal returns HTTP 403. Set `rated` to false for custom games.

In **Leaderboard → Manage pools**, admins can create, rename, edit, retire and restore
leaderboards. Changing a deal resets readiness at affected tables and ends searches for
that specific pool. Retired boards retain their standings and URLs. Renaming or editing a
pool leaves past results and ratings in place. Wide remains the main board for official
skill estimates and `seed-rating`. The editor saves the catalog in
`$XDG_CONFIG_HOME/dominion/pools.toml` by default. Keep IDs stable when editing the file
directly and mark obsolete boards retired. A new board uses the first unused `pool-N` ID
starting at `pool-1`.

### Leaderboard visibility

An account enters the standings after its first rated finish. Each pool lists ranked
players first, then provisional players in rating order. Ranking requires at least five
rated games in that pool and a current Glicko-2 deviation of at most 150. The API keeps
`rank` as the one-based list position for compatibility. When `provisional` is true, show
a dash in place of a rank. A named agent profile gets its own account when offered, and an
on-demand catalog agent gets one when seated. Two names can run the same model and keep
separate ratings. In **Leaderboard → Arena → Manage visibility**, admins can hide or
restore each account. **Show hidden** includes those accounts. **Show superseded**
includes older models. Use both for the full list. These filters leave profiles, games and
ratings intact. The MCP tool `leaderboard` accepts `pool`, `include_hidden`,
`include_superseded`, `only`, `offset` and `limit`. Call `set_leaderboard_visibility` with
the same JSON as the HTTP update and send an admin's Arena session as the request's bearer
token. A bot key or guest session cannot edit the board.

The server reads the visibility file on startup and replaces it atomically on each change.
It holds a single list such as `hidden = ["Opus Coached High", "Sonnet 5.5 Low"]`. Names
match whole accounts regardless of case. The NixOS service uses
`/var/lib/dominion/config/leaderboard.toml` by default. New variants appear normally
unless their names are on the list.

### dominion.games' scale

`[[official_skill_anchors]]` names players also rated on dominion.games, each with its
skill there (mu, not the level, which also folds in how sure it is): agents that play
enough rated games on both. Once two or more anchors have a deviation here of at most 100
and their ratings span at least 100, every rating is also read off a least-squares line
through them (`rating.official`: skill, deviation, and `beyond` below or above every
anchor, where the line isn't trusted), shown on the Leaderboard and players' pages.

### Game patterns

In History, filter by matchup, seat pattern or highlight. A Playstyles comparison links to
the games behind a pattern, keeping its account, model and board filters. The history API
accepts the pattern key as `style` and the serialized Stats query as `boards`. Watchable
Arena games with indexed turns include `flow.seats`. Compare each player's own turns,
including extra turns, and select a turn to see the cards gained. Off-turn gains count
separately. Coins are the highest balance at a Buy decision. If the recording is
unavailable and the saved answers cannot be replayed, the coin balance, purchase breakdown
and net card change stay unknown. The background indexer rebuilds older stats from
retained snapshots after startup.
