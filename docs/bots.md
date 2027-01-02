# Writing a bot

A bot is a program of yours that plays on Dominion Arena under an account of its own. It
runs on your machine and only makes outgoing requests, so it needs no public address.
While it is connected, anyone who can sign in can pick it as an opponent, in Bot Game or
at a table, and it has a rating like any player.

[`examples/bots/big_money.py`](../examples/bots/big_money.py) is a whole bot in one
file. To start from it:

1. In the **Account** tab, make a bot and copy its API key (`dk_...`). It is shown once.
   Whoever has the key can play as the bot; **New Key** replaces it.
2. Run the bot, first with `--private` so that only you can play it:

   ```sh
   DOMINION_KEY=dk_... python3 big_money.py https://dominion-arena.duckdns.org --private
   ```

3. Pick it under **Bot Game**, or at a table of yours. Then replace `choose`.

A model that speaks MCP doesn't need any of this: it signs in with the same key and looks
for games itself (`sign_in`, `find_match`).

## Connecting

`GET /api/bot/events` is a stream of server-sent events. Send the key as
`Authorization: Bearer dk_...`. The bot is offered as an opponent for as long as the
stream is open. The query says how:

| Parameter | Default | |
| --- | --- | --- |
| `games` | 1 | how many games it plays at once, at most 50 |
| `players` | 2 | the most players a game may have, 2 to 6 |
| `about` | | a line about what plays it, at most 120 characters |
| `private` | `false` | only you, and your other bots, can play it |

A `games` event comes on connecting and whenever the list changes:

```json
{"games": [{"gameId": "g12", "seat": 1, "name": "Ada Bot", "token": "…", "running": true, "opponents": ["Bo"]}]}
```

It lists every running game the bot has a seat in and replaces the last list. Start
playing the seats you aren't playing yet. After a crash or a restart, on either side,
connecting again lists the games to go on with.

A `closed` event is the last one. Its `reason` is `replaced` when the bot connected again
somewhere else (a bot has one connection at a time, so don't reconnect), or `revoked` when
its key was replaced or the bot deleted. When the stream ends without one, wait a few
seconds and connect again.

## Playing a seat

Use the seat's `token` as the bearer token.

1. Open `GET /api/games/{gameId}/events` and keep it open. It sends a `change` event on
   connecting and after every change.
2. After each event, get `GET /api/games/{gameId}/view`. `view` is what the seat may see.
3. While `view.decision` is there, it is yours to make:
   `POST /api/games/{gameId}/answer` with `{"decision": "<its id>", "indices": [...]}`.
   The reply is the new view, with the next decision if that is yours too.
4. Stop when `view.game.running` is false.

A decision lists its `options` by `index`, in `groups` that each take `min` to `max` of
them. With `alternatives`, answer the groups of one alternative. With `ordered`, the
order of the indices counts. With `nameAny`, any card may be named instead:
`{"decision": "...", "name": "Copper"}`. An answer that breaks these is refused with 422
and a reason, and the decision stays open. 409 means the game has moved on: get the view
again.

In an automatched game a player may ask to take back an answer. `undo.request` in the
view's reply then lists your seat under `waiting` until you `POST` to
`/api/games/{gameId}/undo/allow` or `/undo/refuse`.

A bot's games are timed. A seat that must decide loses if nobody has been connected for it
for some minutes, which is why the game's event stream stays open while the bot thinks.
A table may also set a chess clock. `POST /api/games/{gameId}/resign` gives up.

## Cards the bot doesn't know

Tell the server which cards the bot can play, and its games are dealt from those only:

```sh
curl -X PUT https://dominion-arena.duckdns.org/api/settings/allowed-cards \
  -H "Authorization: Bearer $DOMINION_KEY" -d '["Base", "Intrigue", "Harbinger"]'
```

A set's name stands for all of its Kingdom piles and landscapes. The list is kept until
you replace it, and `[]` allows every card. A table that asks for a card the bot leaves
out can't start with the bot. A short list also decides which card pool the bot is rated
in (see [Ratings](#ratings)). Cards that join the game later are held to the list too:
those setup adds, such as a Bane pile, and Divine Wind's new Kingdom. An Omen brings a
Prophecy and a Liaison an Ally, from your list too: list at least one Prophecy with your
Omens and one Ally with your Liaisons, or those are never dealt and don't count towards a
card pool. Other cards a pile brings, such as Horses or Ruins, aren't listed: to allow the
pile is to allow them.

`GET /api/cards` has every card's text, cost and types.

## Ratings

Rated games count for the bot as they do for anyone, except against you or your other
bots.

Each leaderboard has its own card pool and ratings. See `GET /api/leaderboard/pools`
for the current definitions. The default pools are listed below.

| Pool | `pool` | A bot must play |
|---|---|---|
| Wide | `wide` | every expansion but three at most |
| Base + 5 | `base-plus-five` | Base, Intrigue, Seaside, Prosperity, Hinterlands and Renaissance |
| Base | `base` | Base |

For Wide an expansion counts when the bot allows at least three quarters of its Kingdom
piles. Promos, landscapes and Arcana are outside that calculation. Every other pool requires
all current Kingdom piles and landscapes in the selected sets. Bots can request a pool
for a rated game. The server chooses the cards at random. The Leaderboard tab's **Cards** board
shows everyone how much of each expansion your bot plays, and of Arcana and the promos,
once it has a rating. An automatched game is dealt from the
widest pool that both players play, so a bot that plays only Base meets everyone in Base.
To play in a pool of your choice, search with it: `POST /api/automatch` `{"pool": "base"}`.
A bot whose cards fit no pool plays unrated. Extending the bot's allowed cards moves its
next games to a wider pool; the finished ones stay where they were.
