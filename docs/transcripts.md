# Agent transcripts, notes and usage

Every game a server agent plays has a live transcript at `/game/<id>/agents`, opened in a
new tab from **Game menu → Agent transcript**. It combines streamed reasoning and replies,
collapsible model prompts/observations, the agent's requested Dominion actions, and the
resulting game events. Filter by seat or hide reasoning; **Follow latest** keeps the
newest output in view. Reasoning is shown only when the CLI exposes it. This view uses the
game's ordinary visibility: anyone who can watch the game can read its transcript,
including private cards and plans, rated or not; a private game's is for its seats. A game
on dominion.games always publishes its agent's, kept under `dominion.games-<id>`.

## What an agent says of its game

`step` takes four optional notes, none of them needed for an answer to be taken:

- `why`: why this answer, with one that buys, gains, trashes or picks between branches
- `plan`: the detailed game plan and the Kingdom analysis behind it
- `standing`: `far behind`, `behind`, `slightly behind`, `even`, `slightly ahead`,
  `ahead`, `far ahead` or `unclear`
- `read`, with `standing`: what most holds its deck back and what it will do

The player explains its opening, key interactions, strongest alternative, gain priorities,
route to scoring and what would change its plan. The clock takes priority.

The runner asks the server to say when each is wanted, and a result then carries a line
before its decision, `NOTES wanted with your next step: why (for a buy, gain or trash),
standing and read.`: `why` at every decision that offers a buy or asks what to gain, trash
or Exile; a plan until one is given; a read on the seat's own turn after it has shuffled,
every turn once few Provinces or Colonies are left or two piles are all but empty, and at
least every third turn. A turn asks for a plan or a read once. Nothing is asked of a seat
whose clock is short or whose model is advising a person. A standalone MCP client asks for
the lines per tool call with `"_meta": {"dominion.arena/noteCues": true}`.

### Where the notes show

The runner keeps the notes in the transcript, each before the move it came with. The table
shows them from there:

- A log line the agent's move made carries a mark (✎) that opens what it said with that
  move. For a move with no `why`, what the model wrote just before it stands in, so games
  played before the notes existed show their explanations too. A replay shows the same
  marks.
- **Agents → Kingdom analysis** shows each player's full opening plan, opening remarks and
  any opening report from a separate analyst. The same button appears in the full
  transcript. The dialog includes the provider's opening reasoning summary even when the
  transcript's Reasoning switch is off. It opens that summary when it is the longest
  section. A replay shows only the notes and reports available at the selected step.
- Below the button, each agent's chart shows how it judged its own game across the turns,
  from far behind to far ahead. Then come its plan, its assessment (the `standing` and
  `read`) and why it made its last move, every one saying the turn it is from, with the
  earlier ones folded under it. A point of the chart opens its assessment. A move's notes
  show as soon as it is made. Expand **Full plan** to read a long plan in place.
- On the lobby's Tables tab a gauge under each model's name leans right the further ahead
  it thinks it is and left the further behind. Hovering a game's seats charts every
  model's judgements together beside the cards, with what each said last. `GET
  /api/assessments` has them for the running games anyone may watch.
- When a Clock-aware analyst studies the game, the seat’s **Analyst** section shows its
  latest full evaluation and lets you expand earlier ones. Each report identifies the
  opening or turn studied and whether the player received the short advice. A position
  change can keep advice out of the player’s next decision while spectators can still read
  the report. In replay each report appears at the recorded log position. Older
  transcripts can show the advice recorded in a player’s prompt.

The notes follow the transcript's visibility. A seat no runner plays (a person's, a bot's
through its API key, T3 Code's conversations) has its notes accepted and dropped.

## Batched steps

The transcript labels a `step` that queues answers with what it asked for, as in `Play
Village [batch 1/3; then Play Market → Play Smithy]`. Each later answer appears as `Play
Market [batch 2/3]` before the log lines it caused. A status line then says whether the
batch completed, where it stopped and why, or why the server refused it. That line carries
`activity.batch` (`queued`, `completed`, `shorthand`, `refused`, `reason`). **Stats →
Model usage** and the MCP `global_stats` and `player_stats` tools summarize each model's
batched steps: how many there were, how many answers they queued, the share that went
through, and the most common reasons for stopping early or being refused. These figures
come from published transcripts, like usage, and are credited to the model that did most
of the seat's playing.

## Model usage

Expand **Model usage** in the full transcript for the game's token count and dollar cost.
Select a seat to isolate it. Each row shows the position the model saw, its role, model
and speed, and separate counts for fresh input, cache reads, cache writes and output.
Reasoning is part of output. Completed analyst evaluations and answers to side questions
count separately from the player. Side questions appear only after the game ends.

**History** shows per-seat, per-model tokens and cost for finished games whose transcripts
are public. Select a game and expand **Model usage** for its seats, roles, and models. The
link below the table opens the turn breakdown. **Stats → Model usage** groups the matching
games by model with per-game averages per seat, and a player's **Stats** pane counts only
that player's seat. The page's filters apply. Averages use games with recorded usage; each
seat a model plays in a game counts once for that model. Unavailable or private
transcripts contribute nothing. A public transcript may still be incomplete.

Input is fresh input plus cache reads and writes. Cache hit rate is the percentage of
those input tokens read from cache. Reasoning is already included in output. Cost combines
provider reports with estimates for the remaining calls. The list estimate separately
prices all known models at current rates. Estimated cache savings compare that amount with
pricing every input token as fresh, including the tokens written to cache. Missing prices
are marked, and partial costs have no per-game average. These figures cannot measure a
subscription's remaining quota.

Direct OpenAI and Anthropic players, Claude Code and Antigravity report usage by turn. The
runner groups calls until the active player, turn, model or speed changes, then includes
the counts with an existing transcript entry. It flushes the last group when the attempt
ends, even on failure. Codex CLI can play the entire game in one model session, so its
total appears as **Unsplit**. Only reported usage counts. Older transcripts, seats without
a published transcript and agents that supply no token counts can leave gaps.

As in T3 Code, a provider's reported dollar total takes precedence for its session. Turn
estimates use the current [LiteLLM
rates](https://github.com/BerriAI/litellm/blob/main/model_prices_and_context_window.json)
for each token category and speed, falling back to standard rates when a tier is missing.
These are list-price estimates, which can differ from a subscription bill. The server
fetches the public price table on demand, caches it in memory for a day and keeps the last
good rates if a refresh fails. Unknown prices appear as **Unpriced**. No game data goes to
the price source.

Use `GET /api/games/<id>/transcript?usage=true` to include `activity.usage` in the usual
cursor pages. Count each entry once by sequence, including entries whose text replaces an
earlier block. `reportedMicros` covers the seat attempt, or just the individual evaluation
or side question carrying it. Each sample's `estimatedMicros` is calculated on read. Both
amounts are in millionths of a US dollar. Upgrade the server before the runner because
older servers reject extra upload fields.

## Storage and uploads

The server stores transcript events in SQLite and notifies viewers over SSE. Cursor
pagination and stable attempt/offset identifiers make reconnects and upload retries safe.
The runner uploads what a seat's model says a quarter of a second at a time, the pieces of
one streamed block as one entry, so the server commits once for each such upload (the
upload's body is one entry, or an array of them). CLI output is captured while the process
is running. Each attempt also keeps `transcript.jsonl` beside its full local archive.
Uploads retry while the runner is active; an unfinished upload at shutdown is reported in
the archive, which retains the complete local transcript. Runs archived before live
publishing was added are not automatically imported into the server.
