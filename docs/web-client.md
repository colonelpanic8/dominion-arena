# The web client

`crates/dominion-web` is a browser client (Dioxus, compiled to wasm) for the same server:
a lobby to set up games and take seats, and a game page that shows a seat's view and
answers its decisions. [DESIGN.md](../DESIGN.md) has its visual language and [the code
map](code-map.md#web-client) its source.

## The lobby

The lobby is laid out and behaves like dominion.games': a tab column on the left over its
painting, with who is signed in at its foot. Nobody has to sign in to look around: what
needs an account (sitting down, searching, speaking, a Banned list) signs a guest in where
the server takes guests, and otherwise asks for a login.

- **Automatch** finds a game: against anyone, or against the server's agents and bots.
- **New Table** / **My Table** is where you set a game up and sit down to it.
- **Tables** lists every table and running game.
- **Cardlists** edits your account's Banned and Allowed cards lists.
- **Leaderboard** ranks the rated players.
- **Stats** has statistics over finished games, one player's among them.
- **Coach's Pick** runs [coached series and round robins](series.md).
- **History** lists the finished games, each with its replay.
- **Account** is where you log in, register, keep a guest account by giving it a password,
  change the password, and make bots, whose API key is shown once with the line to give an
  agent.
- **About** says what Dominion Arena is.

### My Table

**My Table** is the server's table you sit at. Its host sets the rules and everyone else
sees them. Changes reach the server once the editing pauses, and what it refuses is said
under the rules. The last rules you hosted are remembered in the browser for your next
table.

**Rules.** The host sets:

- the ten Kingdom slots (cards you require, a random card from one set, or left to
  chance), with the kingdom written out under them
- the landscape slots, each set to the kinds it may be dealt, or emptied
- the expansions random cards come from, and whether those also deal the cards their
  second editions removed (Removed Cards: "Current only" to start, "Include all", or
  expansion by expansion)
- Colonies and Shelters (Random, Yes, No)
- whether the players' Banned cards lists apply, a turn limit, and whether the game is
  rated, may be watched and is timed

**Select Kingdom Cards** opens dominion.games' card selector: the expansions, a search
(Enter adds a typed list, `smithy, witch, Colonies` as the table writes it), Replay Last
Kingdom, and Randomize, which deals the random slots at once (`POST /api/deal`) so the
kingdom can be changed before Ready.

**Featured cards**, in Game Options, is the table's [featured
pool](http-api.md#featured-pools). Add cards by name (Enter adds a typed list of card and
set names, each the best match), a whole set from "Add a set…", or a preset from "Preset…"
(its cards and counts, editable after; editing its cards makes it a pool of its own). It
also sets how many Kingdom and landscape slots are dealt from the pool (3 and 1 to start),
and says when the pool holds fewer than those. Randomize deals the pool and empties it.

**Players** are listed with their rating, whether they are here and whether they are
ready. The host adds and removes slots, removes a player, and can fill a slot with:

- a token seat played at this screen too (hot seat)
- a token seat whose token is handed out when the game starts (an agent without an
  account, another browser), with its link and `join_game` line beside the players
- one of the server's own agents, picked in the empty slot (a registered host, while the
  server offers them)

Anyone else at the table who may seat the server's agents picks one there too, and changes
or removes the agents they seated. Spectate gives up your seat to watch (listed under the
players; Sit Down takes an empty slot again), and a host watching has Start in place of
Ready. The table has a chat.

**Starting.** Ready says you are. The game starts when everyone is and no slot is empty,
and everyone is taken to it, those watching too. While it runs, My Table shows its kingdom
and players, locked, with Play to return to it. When the game waits on a token seat nobody
has joined, the table and the game page say so, with the line to give that seat's agent.

### Automatch and Bot Game

**Automatch** searches for a game (player counts; anyone, people or agents; a card pool or
any; rated or not) and goes to it when one is found. The tab also has the lobby's chat,
Create Table, and joining a seat by its token.

**Bot Game** is the same search for agents only, and says which of the server's own agents
a 1 Bot game may get (any, or the one picked).

**Watch**, under it, starts a game between two of the server's agents picked there: a
table with both seated, the host watching, started at once with the last rules hosted (the
Automatch box's rated switch applies).

For the owner of a dominion.games account the server keeps connected, the tab also sends
one of the server's agents to play there as that account.

### Tables

The lobby's tables (Join where a slot is empty, else Spectate where spectators are
allowed), the games played without one (Play where this browser holds a seat, Watch where
watching is allowed) and the official accounts' running dominion.games games (Watch).

### Leaderboard

Rated players by [card pool](lobby.md#card-pools): **Wide** (`/leaderboard`), **Base + 5**
(`/leaderboard/pool/base-plus-five`) or **Base** (`/leaderboard/pool/base`). Beside them
are **Cards** (`/leaderboard/cards`, which expansions each bot and agent plays), **Coach's
Pick** (`/leaderboard/coachs-pick`) and dominion.games' own board
(`/leaderboard/dominion.games`). Each name leads to that player's page (`/user/<name>`:
rating, tallies, latest games).

## The game page

The game page is a table laid out and behaving like dominion.games': player bars and the
basic piles on the left, the kingdom sorted by cost with the turn player's play row under
it, the status bar with the prompt and the phase's end button, a row of named buttons
above it, your hand at the bottom, and the log on the right in dominion.games' wording.

**Playing.** Cards are clicked where they lie, their borders coloured by what a click
does; revealed or looked-at cards open in a window; right-click studies a card; hovering a
tab opens the trash or a mat. Enter confirms, Escape clears, E ends a phase and T
autoplays Treasures. A Plain toggle shows the same game as text and buttons.

**Motion and sound.** Cards move as dominion.games moves them, at its Animation Type
speeds (`web_animation_speed`, `web_animations`; none with `prefers-reduced-motion`), and
its sounds play when it plays them: your turn coming back to you and the end of the game
(`web_sounds`, `web_volume`, and a mute toggle on the page for the session).

**Whose view.** Opening `/game/<id>` shows the seat this browser holds, else the seat the
account signed in plays there (no token in the address), else, when the game is watchable,
the game as someone watching sees it (no account needed): the same table with the first
player where your own would be, every hand face up and nothing to answer.

**Decks and points.** Clicking any player’s deck opens its composition: all owned cards,
remaining deck, hand, discard, in play, mats and set-aside cards. Seated players see only
their knowledge, including deductions and uncertain locations; spectators see the full
contents. Hovering the VP shield on a player's bar shows where their points come from
(each card that scores with how many they own, Landmarks and the like, VP tokens), and
clicking it keeps that window open, with every player's side by side a click away.

**Player bars.** In a game between accounts each player's bar has their rating (or
`guest`, `bot`) and whether they are connected; when the player who must decide has left,
the status bar counts down to their forfeit ("Bo has left: forfeits in 0:47"), as it does
for anyone's last minute, your own included. In a game with a chess clock each bar shows
that player's time, ticking for whoever must decide and coloured once under a minute and
under ten seconds. Where the counters leave little room for a rating, as on a phone, it
goes without its deviation, then without `guest` or `bot`, rather than being cut off.

**Tabs.** The right-hand column is a strip of tabs, each a pane at the column's whole
height: **Log** (with Undo and Decks under it), **Chat** (the lines of those watching
marked; its tab counts what was said since you looked), **Seat** and **Agents** where the
game has them, and **Game**: which game it is, whose view is shown, Table or Plain, the
sound, and at its foot Lobby and Resign, which asks once more before it ends the game; the
end notice and the score say who resigned or forfeited.

**After a game** the score page has the table's Ready (another game at the same table),
Edit Table and Leave Table, as dominion.games has.

### Following two players

`/watch/<one>/<two>` follows two players: it shows the game between them that anyone may
watch, and ten seconds after that ends opens the next they have started, however it was
arranged (Watch now goes at once, Stay waits). Between games it says it is waiting. Over
the game stands the score of those they have played in a row, with no more than half an
hour between one and the next. A [match](lobby.md#matches)'s game shows the match's own
score, and its next game opens three seconds after it starts. **Follow both players** in a watched game's Game tab goes
there, as does **Watch Their Games** on a head-to-head. A coached series' games are
neither shown nor counted there: the Game tab of one links to the series' page instead.

## Seats, links and card art

The client keeps the seat tokens it holds in the browser's localStorage; a seat link
`/game/<id>#token=<token>` opens a seat in another browser. Cards are drawn like
dominion.games' own from the asset cache (`dominion assets sync`), which the client only
references by URL; without a cache they are drawn in CSS and the table is silent.
`/gallery` shows every card at each size.

## Building it

```sh
just web-build                  # release build into target/web-client
just web-serve --port 7317      # build, then: dominion serve --web-dir target/web-client ...
just web-dev 127.0.0.1:7317     # dx dev server with hot reload, proxying /api and the
                                # asset cache to a dominion server at that address
```

The flake builds it too: `nix build .#web` is the same bundle as `just web-build`, and
`nix run .#dominion-with-web -- serve` runs `dominion` with it. That wrapper sets
`DOMINION_WEB_DIR` to the packaged client, which `serve` uses only when neither
`--web-dir` nor `web_dir` says otherwise. Neither package contains the asset cache: fill
it with `dominion assets sync`.
