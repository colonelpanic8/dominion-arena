# HTTP API

`dominion serve` has a JSON API under `/api`. The web client uses it, and so can your own
clients and bots. Coached series and round robins have [routes of their own](series.md),
as do [official dominion.games
accounts](../crates/dominion-online/README.md#managing-accounts-over-http) and [seats
shared with a model](shared-seats.md#the-api).

## Requests and errors

The types are in `crates/dominion-protocol` (`api` and `lobby`). A seat authenticates with
its token as `Authorization: Bearer <token>` (or `?token=` on the event stream), like MCP
agents. An account authenticates with its session: the `dominion_session` cookie that
signing in sets, or the same token (or a bot's API key) as a bearer token. On the game
routes a session stands in for the token of a seat its account plays (`?seat=N` says
which, when it plays several). Errors are `{"error": "..."}` with 400 (bad request), 401
(not signed in, or a missing or wrong token), 403 (not yours to do; a request another
site's page made), 404 (unknown game, table, player or route), 409 (stale decision, not
this seat's, or it doesn't fit the state of things), 413 (a body over 64 KiB), 422
(invalid answer), 429 (too many lately, with `Retry-After`), 503 (the server is at
capacity or a game is waiting for snapshot recovery) or 500.

## Cards and settings

| Route | Body | Returns |
| --- | --- | --- |
| `GET /api/cards` | | every card-shaped object as printed |
| `GET /api/presets` | | `[{name, about, cards, kingdom, landscapes}]`: the featured-pool presets (see [Featured pools](#featured-pools)) |
| `GET /api/settings` | | the web client's settings: `{webAnimations, webAnimationSpeed, webMoveKingdom, webConfirmSingle, webBackground, webSounds, webVolume, bannedCards, registration, guests}`; `bannedCards` is the asker's own list once they have set one |
| `GET /api/version` | | the build the server runs: `{commit, commitTime, started}`: the commit (`-dirty` when built with changes; empty when unknown), its time as `YYYYMMDDHHMMSS` UTC, and when the server started in milliseconds since the Unix epoch |
| `PUT /api/settings/banned-cards` | `["Witch", ...]` | the settings, after replacing the asker's Banned cards list (signed in) |
| `PUT /api/settings/allowed-cards` | `["Base", "Moat", ...]` | the settings, after replacing the asker's Allowed cards list (signed in; a set's name stands for its Kingdom piles and landscapes; `[]` allows every card) |

## Games

| Route | Body | Returns |
| --- | --- | --- |
| `GET /api/games[?id=G][&running=true]` | | the games (only game `G`, only those still running), as `list_games` gives them, with `joined` (per seat, whether its token has been used since the server started), `source` (`direct`, `table`, `automatch`), `rated`, `watchable`, `users` (per seat, the account playing it), `agents` (per seat, the server's agent playing it) and, while it runs, `progress`: `{player, turn, phase, seats}`, the seat whose turn it is, its turn number and phase, and in a watchable game per seat its `vp` if the game ended now and the cards it `owned` by name |
| `GET /api/assessments` | | how the models judge their own games, by game id, in the running games anyone may watch (dominion.games ones too, as `dominion.games-<id>`): per seat with any, `{seat, history: [{turn, standing}], read}`, the last `standing` of each turn, oldest first, and the `read` given with the latest |
| `POST /api/games` | `create_game`'s arguments, including optional `agents` (profile name or `null` per seat) | 201, the game id and tokens for seats without agents |
| `POST /api/deal` | `{players, sets?, kingdom?, fromSets?, removedFrom?, landscapes?, slots?, banned?, featured?, seed?}` | `{kingdom, landscapes, seed}`: the kingdom those rules deal, without creating a game |
| `GET /api/seat` | | `{gameId, seat, name}` of the token |
| `GET /api/games/{id}/view[?logFrom=N]` | | `{view, version, deciding, table, undos, canUndo, undo, meta}`; with `logFrom`, the log from entry N. `table` holds what the graphical table draws beside the view: each player's cards in play in the order played and the top of their discard pile, as far as the seat may see them. `undos` counts the undos done: when it changes, the log may differ from what was held at any entry. `canUndo`: the seat may ask to take back its last answer now. `undo`: `{rule, request?, refusedBy?}`, the game's rule (`off`, `ask`, `free`), the undo waiting to be allowed (`{by, answers, waiting}`: the seat asking, how many answers it takes back, the seats yet to allow it), and the seat that refused the viewer's last request. `meta`: `{source, rated, voided?, watchable, timed, users, connected, forfeitAt?, clock?, watchers, ended?, now}` (`now`: the server's clock, to read `forfeitAt` and `clock` against; `clock`: see [chess clocks](lobby.md#chess-clocks)) |
| `POST /api/games/{id}/answer` | `{decision, indices}` or `{decision, name}` | the same, after it |
| `POST /api/games/{id}/undo` | `{logSeq?}` (optional) | the same with the whole log, after asking to take back the seat's last answer, or with `logSeq` the answer that led to that log entry, with every answer after it, every seat's. Under the `free` rule, or when every other seat is played by the server's agents (which allow every undo), it happens at once; under `ask` it waits for the other seats to allow it, and the seat answering withdraws it. The game is replayed from its start to that point, shuffles and all, so it comes back exactly; decision ids are never reused. Every answer is saved with the game, so an undo works across a restart (a request waiting does not survive one). 409 when the seat has nothing to take back or another seat's request is waiting; 403 under `off`, after a resignation, and in any lobby game once it is over |
| `POST /api/games/{id}/undo/allow` | | the same, after the seat allows the undo waiting for it; the undo happens once every seat asked has |
| `POST /api/games/{id}/undo/refuse` | | the same, after the seat refuses the undo waiting for it; the asking seat sees `refusedBy` until it acts again |
| `POST /api/games/{id}/undo/cancel` | | the same, after the seat withdraws its own request |
| `POST /api/games/{id}/resign` | | the same, after the seat has resigned |
| `GET /api/games/{id}/watch[?logFrom=N][&as=S][&step=K]` | | the same shape for someone watching (no account needed; the game must be watchable): no seat or decision; every player’s hand, deck and other owned cards visible. With `as`, what seat `S` knows instead (its view, `spectating`, without its decision). With `step`, a finished game replayed to just after its `K`th answer (`0` is its first decision), with `replay`: the step, how many there are and where each turn starts; the web client's `/game/{id}/replay` (a dominion.games game's from `/api/online/replays/{id}`) |
| `GET /api/games/{id}/recording` | | the game's recorded `dominion/events@1` stream as written, the file `state_dir/<game id>.events.jsonl` or `.events.cbor` beside its snapshot: `application/jsonl` or `application/cbor-seq`. It shows every hidden card and every shuffle's order, so only once the game can no longer change: over, and retired or allowing no undo (409 before; a game made here allows undo, so once it is retired), to its seats, or to anyone if it is watchable (403 otherwise); 404 for a game recorded without one, or whose recording stopped |
| `GET /api/games/{id}/events` | | server-sent `change` events with `{version, chat}`: on connect, after every change (also, within seconds, when a seat connects or leaves or the number watching changes), and when something is said in the game's chat. With a seat it keeps the seat connected; without one, for a watchable game, it is a watcher's |

## Accounts

| Route | Body | Returns |
| --- | --- | --- |
| `POST /api/auth/register` | `{name, password}` | 201, the account (`Me`), and the session cookie. From a guest's session the guest becomes the account (and keeps its name when `name` is left out) |
| `POST /api/auth/login` | `{name, password}` | the account and the session cookie |
| `POST /api/auth/guest` | `{name?}` | 201, a guest account and its session cookie |
| `POST /api/auth/logout` | | 204; the session is over |
| `GET /api/me` | | `{user: {name, kind, rating?, pools?, owner?}, rating: {rating, deviation, games, official?}, pools?, stats: {games, wins}, bots}`; `rating` is the one in the Wide card pool, `pools` those in the others once they have a game (`[{pool, rating}]`) |
| `PUT /api/me/password` | `{current, new}` | 204; the account's other sessions are over |
| `PUT /api/me/avatar` | a PNG, JPEG or WebP image, at most 64 KB | `Me`; the account's picture (the web client sends the middle square at 256 px) |
| `DELETE /api/me/avatar` | | `Me`, without a picture |
| `GET /api/me/games` | | the seats the account plays, with their tokens |

## Bots

| Route | Body | Returns |
| --- | --- | --- |
| `POST /api/me/bots` | `{name}` | 201, `{bot, key}`: a bot and its API key, shown this once |
| `POST /api/me/bots/{name}/key` | | a new key for the bot; the old one stops working |
| `DELETE /api/me/bots/{name}` | | 204 |
| `GET /api/bot/events[?games=N][&players=N][&about=text][&private=true]` | | with a bot's API key, server-sent events: `games` (`{games}`, the seats the bot holds in running games, with their tokens) on connect and whenever they change, and a last `closed` (`{reason}`: `replaced` or `revoked`) when the server ends it. While it is open others may play the bot ([writing a bot](bots.md)) |

## The lobby and tables

| Route | Body | Returns |
| --- | --- | --- |
| `GET /api/lobby` | | `{version, you, online, searching, tables, table, queue, games, house, bots?, official?}`: the lobby as the asker sees it; `bots` lists the players' bots connected now that the asker may play (`{user, offer, playing}`); `official` lists the dominion.games accounts the server keeps connected and their games |
| `GET /api/lobby/events` | | server-sent `change` events with `{version, chat}`; while it is open the account counts as connected |
| `POST /api/tables` | `{spec?, seats?, watch?}` | 201, the new table, hosted by the asker; with `watch` the host watches instead of sitting (the table must allow spectators), and `seats` are all its seats (default two open ones), so the server's agents may fill every one |
| `GET /api/tables/{id}` | | the table: `{id, host, spec, seats, spectators?, hostReady?, game?, lastGame?, match?}`; `match` is the one it plays or played last; an agent seat's `by` names who seated it |
| `PUT /api/tables/{id}/spec` | a `TableSpec` | the table, with its new rules (host) |
| `PUT /api/tables/{id}/seats` | `[{"player": name} \| "open" \| {"token": name}, ...]` | the table, with those seats (host) |
| `PUT /api/tables/{id}/seats/{seat}` | `{"agent": name}` \| `"open"` | the table, with one of the server's agents in that open seat (anyone at the table who may seat them), or an agent seat open again (whoever seated it, or the host) |
| `POST /api/tables/{id}/join` | `{seat?}` | the table, with the asker seated (also from watching it) |
| `POST /api/tables/{id}/spectate` | | the table, with the asker watching it: joined from the lobby, or their seat given up (it opens) |
| `POST /api/tables/{id}/ready` | `{ready}` | the table; its `game` once that has started |
| `POST /api/tables/{id}/leave` | | 204; a player of a running match concedes it by leaving |
| `GET /api/matches[?user=name][&vs=name][&running=true]` | | `{matches}`: the latest [table matches](lobby.md#matches), newest first |
| `GET /api/matches/{id}` | | a match with its `games`: who went first, the kingdom and the result of each |
| `POST /api/matches/{id}/pause` | | the match, paused before its next game until everyone is ready (a player or the host) |
| `POST /api/matches/{id}/concede` | | the match, lost by the asker, who also resigns its running game |
| `POST /api/matches/{id}/cancel` | | the match, ended with no winner (its host); a running game is played on |
| `POST /api/automatch` | `{players?, opponents?, pool?, rated?}` | the search: `{state, since, request, gameId?}` |
| `DELETE /api/automatch` | | 204 |
| `GET /api/chat/{channel}[?after=N]` | | `{messages: [{seq, at, from, kind, text}]}`; channels are `lobby`, `table-<id>` and `game-<id>` |
| `POST /api/chat/{channel}` | `{text}` | 204 |

## Players, leaderboards and history

| Route | Body | Returns |
| --- | --- | --- |
| `GET /api/users/{name}` | | a player's page: rating, tallies, latest games and `ratingHistory`, what every rated game did to their rating (`{ended, before, after}`, oldest first); both are of the Wide card pool, and `pools` has the others (`[{pool, rating, history}]`) |
| `GET /api/users/{name}/avatar` | | their picture; `UserRef.avatar` is the `v` that versions its URL |
| `GET /api/users/{name}/opponents[?venue=arena\|official][&rated=true]` | | their record against everyone they played, most games together first: `{opponents}`, each a `Matchup` (a win is finishing ahead of them, a loss behind); one of the server's agents that played under more than one model is a `Matchup` for each, its `model` saying which |
| `GET /api/leaderboard[?pool=ID][&limit=N][&offset=N][&only=people\|machines\|agents\|bots][&includeHidden=true][&includeSuperseded=true]` | | Rated accounts ranked within the selected group on one card pool's leaderboard (`wide` unless asked; see [card pools](lobby.md#card-pools)). Hidden accounts and superseded models are filtered independently before ranking and paging. The default limit is 50 and the maximum is 200. |
| `GET /api/leaderboard/pools` | | The current catalog, including retired leaderboards. Each pool has a stable `id`, display `name`, `sets`, `may_miss` and `retired` flag. |
| `PUT /api/leaderboard/pools` | `{previous, pool}` | Admin session only. Send the previous catalog and one new or updated pool. A stale catalog returns 409. |
| `GET /api/leaderboard/coverage` | | how much of each expansion the bots and agents with a rating play: `{expansions, players}`, each expansion, Arcana and the promos last, with whether Wide counts it (`counted`) and all its `cards` (`{piles, landscapes}`) and each player with what it `plays` of them, in the same order. It follows Allowed cards lists and what agents exclude, not Banned lists. Hidden accounts are left out |
| `PUT /api/agents/cards` | `{"agent":"TGG Search","excluded":["Arcana"]}` | the list as kept, after replacing the cards and sets one of the server's agents doesn't play (admin only; `[]` plays every card) |
| `PUT /api/leaderboard/visibility` | `{"name":"Opus Coached High","visible":false}` | 204, updates the shared Arena leaderboard for one account (admin only) |
| `GET /api/history[?user=name][&venue=arena\|official][&rated=true][&voided=true][&q=text][&vs=key[&vsModel=model]][&player=name][&style=pattern][&model=model][&boards=json][&before=ended[&afterId=id]][&limit=N]` | | finished games here and on dominion.games, newest first: `{games, next?, nextId?}`; voided games are left out unless `voided=true` (never with `rated=true`), and a voided game has `voided` (when); `q` matches a player, the account behind a seat, an agent's model or program, or a card; `vs` keeps the games against one opponent (a `Matchup`'s `key`), and `vsModel` those where it was played by one model (its `model`; empty for none); `player` those with a seat of that name (a player on dominion.games); continue with `before=next&afterId=nextId` even after an empty page. A timestamp alone skips all games at that millisecond |
| `GET /api/dominion.games/{name}` | | a player on dominion.games as the games recorded here know them: `{name, kept?, games, level?, playedBy, opponents}`; `kept` (`{id, owner}`) for one of the official accounts the server keeps, `playedBy` the agents and people here who played as it (`{seat, games, wins}`), `opponents` their record against each opponent (`Matchup`s). A player's `/api/users/{name}` lists the names they played under there as `officialNames` |

## Statistics

| Route | Returns |
| --- | --- |
| `GET /api/stats` | statistics over the finished games here and on dominion.games. `/api/stats/summary` and `/api/stats/cards` serve its two halves |
| `GET /api/users/{name}/stats` | one player's |
| `GET /api/dominion.games/{name}/stats` | those of a player on dominion.games, from the games recorded here |

All take the filters of `StatsQuery` in
[`dominion-protocol`](../crates/dominion-protocol/src/stats.rs): `venue`, `rated`,
`series`, `players`, `tags` and `cards`, the last two as comma-separated lists where `!`
excludes (`tags=trashing,!curser`). A player's also take `vs` and `vsModel`, as
`/api/history` does.

## Dealing a kingdom

`POST /api/deal` deals the way a dominion.games table does: the required `kingdom` piles
and `landscapes`, one random pile from each set in `fromSets`, then randomizers from
`sets` (default: every released set) shuffled into one stack fill the kingdom up to ten
piles, a landscape going to a free slot that takes its kind (`slots`: `{kinds: ["event",
"landmark", "project", "way", "trait"], optional}`; the default is the rulebook's two: any
kind, then any but Way, both optional; a slot that isn't optional is always filled). Cards
in `banned` are never dealt. Creating a game with the result's `kingdom`, `landscapes` and
`seed` sets up exactly that kingdom, and `sets` alone with a seed deals what `POST
/api/games` deals from those sets with that seed. Cards removed in second editions are
dealt at random only from the sets named in `removedFrom`, of those in `sets` and
`fromSets`.

## Featured pools

`featured: {preset?, cards?, kingdom?, landscapes?}` deals some of the kingdom from a pool
of cards chosen for it, to play games built around a few cards (a new expansion's
previews, a set to learn). `cards` names Kingdom piles and landscapes that a slot can be
dealt (Events, Landmarks, Projects, Ways, Traits); a set's name stands for all of its
implemented ones but those removed in second editions (`"Arcana"`: the 17 Kingdom cards
and 11 Projects previewed so far). After the required cards and `fromSets`, `kingdom`
random piles of the pool (default 3, at most 10) and `landscapes` of its landscapes
(default 1, at most the number of `slots`, each going to a slot that takes it) are dealt
from it, then the rest as usual, so a featured card is never dealt twice and may also come
up among the rest. A pool smaller than its counts deals what it has; `0` deals none of
that kind. Banned cards are never dealt from it. The same rules and seed deal the same
kingdom. The pool is kept with the game and shown with it in History. Only admins may use
a featured pool in a rated game.

A preset is a featured pool the server offers by name (`GET /api/presets` lists them):
`featured: {"preset": "Arcana Preview"}` is its cards and counts, any `cards` given are
added to them, and `kingdom` or `landscapes` given replace its own. An unknown name is
refused. A preset's cards are read from the card data when it is used, so a card
implemented later joins it. The game's record keeps the preset's name beside the cards and
counts it dealt, and History names it. The one preset:

- **Arcana Preview**: Arcana's implemented Kingdom cards and Projects (not the cards only
  named so far), dealing 3 Kingdom piles and 1 Project, as dominion.games' preview games
  do.

## Static files

`/assets/` serves the asset cache (`assets_dir`), then the web client's own bundled files
(`web_dir/assets`), and every other path the built web client (`web_dir`, falling back to
its `index.html`); without a cache, `/assets/manifest.json` is 204 No Content. These
routes accept the same Host headers as `/mcp`.
