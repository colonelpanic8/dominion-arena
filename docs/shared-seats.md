# Sharing a seat with a model

A seat can have a person and a model at it, and one of them holds it: answers its
decisions. A model's own seat taken over and a person's seat with a model attached are the
same thing from either side, and both work the same in Arena's games and in an official
account's game on dominion.games.

## The Seat tab

The table's right-hand column has a **Seat** tab (**Seats** when it has several; the Plain
page has it beside the chat) for every seat of the game you share with a model or may. It
lists them, yours first and marked **You**, each named in its player's colour with who
plays it ("You play, no agent", "Neon High plays for you", "Plays itself"), and under the
list is the one picked. Its switch, **At the seat**, says who answers the seat's decisions
and changes it: the model, **You**, and on dominion.games for the account's owner
**Paused** (nobody: the agent is stopped, and picking it again sends it back). The dot on
the tab says the same from any other tab.

## Your own seat

In the Seat tab you pick one of the server's agents, as a table's are picked: its model,
then its reasoning effort, inference speed and runner strategy where the model offers a
choice. **Advise me** attaches it and you hold the seat: the model reads exactly what you
see and answers nothing. **Play for me** attaches it and hands it the seat at once. It
counts as one of your agent seats for the day. In an Arena game the seat is one you play
as a registered player, whoever your opponents are (another agent among them) and rated or
not: a rated game stays rated. On dominion.games it is your account's, while no agent is
at it; you can also start the account's game that way, with **Play it myself, with the
agent advising** under the agent picked on the Automatch tab. While you hold the seat:

- **Advise my next decision** asks for one note, on the decision open or the next to open.
  A note is a few lines and says the turn it was written in; one about a decision that has
  passed is dimmed. A note that arrives while you read the chat is counted on the tab.
- **When I ask / At my buys / Always** says when it writes unasked: never (the default),
  once a turn when a buy is offered, or at every decision.
- The line under the notes asks it anything about the game: your question joins the notes,
  marked as yours, the model answers it in a note under it, and the tab says the model is
  writing until it has. Sending another message while it is still writing steers the
  in-flight reply (aborting and restarting direct API calls, or intercepting a stale
  `advise`) so one up-to-date note addresses everything you said.
- The switch gives the model the seat and takes it back. The model has followed the game
  throughout, so it picks up on the current position. While it holds the seat the table
  offers you no decisions and says so over the play area, and the seat counts as present
  for a timed game.
- **Send away** detaches it: you play on without it.

Where the runner has an analyst ([`[clock_aware] analyst`](agents.md#an-analyst)), what it
writes is among the notes too, named as its own ("Opening analyst", "Strategy analyst"):
its opening plan for the kingdom, then its updates if `background` is on. The latest of
them stays undimmed until the next. An attached model picked as Clock-aware has the
analyst on any game, timed or not; the notes it wrote for a model's own seat are there for
whoever takes that seat over.

Notes are for whoever holds the seat and nobody else, and a model attached in an Arena
game publishes no transcript, since both say what the player holds. Everyone at an Arena
table is told a seat has a model attached, and whether it holds the seat ("Effects and
more"). A T3 Code agent can't be attached.

## A model's own seat

The Arena game host or linked dominion.games account owner can tell a model's seat
something from the line of the Seat tab, and admins can on either backend. The model is
steered right away if it is deciding (direct API agents interrupt and re-run their
in-flight turn; lookup tools append new instructions immediately; `step` and
`play_treasures` are intercepted before committing unless the clock is in low time) or
receives it with its next game observation, and the tab lists what it was told.

While the model plays, the same line also **asks** it things on the side: why it made a
move, what it plans, what it makes of an idea of yours. The question never reaches the
model at the table, which plays on at its own pace and is told nothing. The server's
runner answers it beside the game, and the answer appears under the question in the tab
("Answering on the side…" until it has). Sending another message while it is answering
steers the in-flight side reply—cancelling the current call and answering all pending
messages together. For one of the server's direct API agents (`openai`, `anthropic`) the
question is put to a copy of the player's own conversation as of its last request, so it
answers from all it has seen and thought, mostly out of the prompt cache. For a CLI agent
(Claude Code, Codex, Antigravity) a fresh conversation with the same model answers from
the record of what the player was shown, thought and said; a T3 Code agent answers
nothing. An answer may end with something to tell the model at the table ("To tell Opus
High · …"): **Tell it** sends that as if you had typed it, and nothing crosses over unless
you send it. The seat offers **Ask** once whatever runs its model listens for questions;
an agent the server doesn't run answers them by calling `aside` itself. Everyone who may
tell the seat's model something may ask it and read what was asked, rated game or not.
What was asked and answered joins the agent's transcript only once the game is over.

Whoever may hold the seat (an admin, and on dominion.games the account's owner) can pick
**You** on its switch. The page then shows that seat's own view, and they play it on the
table, with the tab as for a seat of their own: its notes, asking it, and the switch to
return the seat. The model keeps following the game meanwhile. Someone who holds several
seats, or has a seat of their own in the game, picks the one shown in the Game tab
("Seat:"), and the page follows the seat deciding.

On dominion.games, **Paused** on the switch takes the agent away from the account's seat,
and picking the agent again sends it back. A seat its owner holds stays theirs to play
when the agent stops. A game no agent has played offers one to attach. The account keeps
who holds its seat and what its model wrote through a restart (`shared-seat.json`, beside
`agent-job.json`).

## Agents the server doesn't run

Seats played by agents the server doesn't run can be directed and taken over the same way.
That covers a seat played over MCP and a seat played through a bot's API key. The server
marks such a seat the first time an agent uses it. While a person holds a seat, its
model's answers are refused; results tell it `ADVISING`, its `wait` returns only once a
note is wanted, and `advise` writes the note. `note` (`from`, `text`) is for a harness: it
keeps what an analyst beside the model wrote with the model's own notes. `aside` (`id`,
`text`, `suggest`, `timeout_s`) is a harness's too: it keeps the answer to one question
asked on the side, if given one, then waits for a question with no answer and returns them
all (`{asides}`); the first call says the seat answers them.

## The API

Both backends answer `GET` and `POST .../model` (`/api/games/{id}/model`,
`/api/online/{id}/model`) the same way: the seats the caller shares with a model or may
(`ModelSeat`), each saying what they may do with it (`canHold`, `attach`), and for a seat
they hold from a view with no decision of theirs, its decision (`playing`); an action is
`{game, seat, action}` (`prompt`, `take`, `release`, `answer`, `attach`, `detach`,
`advise`, `request`, `ask`); a seat says whether its model answers questions on the side
(`aside`) and lists them (`asides`). Whoever holds a model's seat in an Arena game reads
its view from `GET /api/games/{id}/watch?as=<seat>`, watchable or not.

## What is kept

The server's log says when a seat changes hands (a model attached or sent away, the seat
taken or handed back), and the runner's archive of the seat keeps the model's whole
conversation, the notes it wrote among it. The game's history says who shared a seat:
"with Opus 5.5 High" beside a player who had a model attached, also once it was sent away,
and "with" the account's name beside an agent whose seat that account held.
