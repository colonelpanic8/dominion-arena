# Recording and replay

This describes local games. The [official client](code-map.md#official-protocol)
replays the inputs it received through its reducer. See [engine rules](engine.md)
for the public log and player knowledge.

## Events and the engine journal

`dominion/events@1` ([`protocol/events.md`](../protocol/events.md)) is a game as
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
waiting and the ending.

A card moves with
`move_as(verb, ..)` where the rules have a word for it (a bare `move_card` is a `put`,
or by its destination a top-deck, return, set-aside, look or exile), and code that
rearranges cards without `move_card` (a shuffle in place, a pile rotated, cards ordered
at the bottom of a deck) journals it with `journal_within`. A card given to another
player is `Verb::Pass` (the fold test holds every move between two players' zones to
it). A move between zones nobody owns is given to the player of the occurrence it
happens in, so make it inside the play or ability that does it. A card that enters the
game (`Game::create`) or changes identity (`Trace::Changed`, after `sync_journal`) is
journaled before what it changes is read, so its cost follows it.

A counter the stream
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
place.

Each event names its cause (`by`) from the effect stack: an occurrence (turn,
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
change alone, for building a table.

## Snapshots and streams

Arena records every game it saves unless `record_events` is off.
`Table::new_recorded` journals the game and keeps a
`Recorder`, saved with it, and every change a table makes to its game ends with its
new events taken (`Table::record`, in `game_respond` and `resign`: anything new that
changes the game must call it too), kept as `Table::unwritten` until the hub has
written them.

**Recording is a side record**: it never refuses an answer, changes
what a seat sees, or loses a position. `Table::record` can't fail: a recorder error or
panic stops the table's recording for good (`Table::stop_recording`: `Recording::Stopped(why)`, saved, the game's journal dropped, so a broken recorder never runs
again), and the answer stands whole, so an answer is all or nothing (the engine
refuses before changing anything; Way pre-answers and Autoplay Treasures runs stop
at a play the engine would refuse rather than fail half done). The hub runs a change
again without recording if the engine panics while journaling (`Hub::attempt`).

What a table saves of its recorder and journal is versioned (`RECORDING_VERSION`: bump it
whenever either changes what it keeps or means): a table saved with another version, or
whose recorder, journal or unwritten events don't read, loads whole with its recording
stopped (`Saved` in table.rs), and the game plays on unjournaled, which plays exactly
as journaled (the fold tests hold a never-journaled twin to it). State the snapshot
keeps must serialize as JSON: no map keyed by a tuple or other non-string (the
journal's tokens are written as pairs); the fold tests save and reload the whole
`Table` as JSON throughout each game. The recorder keeps only the occurrences later
steps can name (`Game::journal_live`).

[Hub persistence](../crates/dominion-server/src/hub/persistence.rs) commits a
snapshot before acknowledging a change. If only the recorder fails serialization,
the table stops recording and the game can still be saved.

- A failure before rename returns `HubError::Unsaved` and leaves the previous
  position in memory and on disk.
- If directory sync fails after rename, `Store::save_snapshot` retries the full
  write once. If that also fails, the visible snapshot is already the new
  position. The hub installs it, wakes readers and returns
  `HubError::Indeterminate`. Refetch before trying another move. For a new
  game, no seat tokens have been handed out. The hub instead moves that
  snapshot to `expired/` and leaves it out of the active games.
- While durability is uncertain, the game cannot advance, forfeit, expire or
  serve its recording. The Arena sweep calls `Hub::retry_snapshots` to save
  the visible position again, flush its pending events, restart timing and
  deliver any deferred end callback after releasing the table lock. A restart
  uses whichever snapshot survived and reconciles the stream against it.

Run `cargo test -p dominion-server --lib store_cost -- --ignored --nocapture`
to time real saves in a temporary directory. Each CSV row measures one answer.
Queue time includes dispatch to the blocking pool, execution includes the
table clone, and sync measures the snapshot file and directory. Total time
also includes event writes and other work outside those intervals.

After a successful snapshot, `Hub::write_events` appends the events to
`<game id>.events.<jsonl|cbor>` and marks them written; a failed write is tried again
with the next, and after three running the recording stops. A stream that stops is
renamed `<game id>.incomplete.events.<encoding>`, as it is, and reported at every
start. Loading cuts the stream back to the events the snapshot says were written,
and holds them, with those still to write, to the table its recorder keeps
(`stream_state`); anything else stops the recording. The full stream is served only
once the game can't change: over, and retired or allowing no undo (`Hub::recording`,
which checks it is exactly the game's stream before serving it).

## Backfill

Games without a whole stream (saved before recording, with `record_events` off, or whose recording stopped)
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
one finished again the same way, is stale (`StreamError::Stale`).

The backfill writes
one for every game but a hosted one in progress, a finished game that can still be
undone included: the hub keeps it (`StreamFile::built`) and serves it only once the
game can't change. A commit that leaves the table another history sets the file aside
(`Store::mark_stale`: `<id>.stale.events.<enc>`, as it is), and so do startup and the
backfill when they find one stale; the backfill then writes the game's afresh, once it
isn't in progress. Anything that changes a table's answers or undos changes its
history: keep `Table::history` digesting all of them.

## Chance and replay

The stream also holds what caused the game, so that `replay::replay` can play it again
from the stream alone (its `setup`'s `config`, its chance outcomes, its answers) and
hold the new stream to it event for event; the fold tests replay every game they play.

Every random outcome is drawn at a named `chance::Site`: `shuffle_for` (a shuffle;
a deck's or the Boons'/Hexes' discard pile's is shown by its `shuffle` event),
`chance_of` (a random procedure: what it decided, which a game given its outcomes takes
instead if it fits) or `chance_pick`. Never call `rng_shuffle` / `rng_index` outside
the procedure of a site. The config's `excluded` may hold players' own card lists, so it
is never written: a choice it narrows goes through `chance_among`, which records what was
left even when that is one card or none, and on replay takes any outcome some exclusions
explain. Outcomes no shuffle shows are journaled (`Step::Chance`) and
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
takes and records nothing (unless the config's `excluded` left so few), and replay reads no outcome from a shuffle of fewer than
two: never ask chance for something with one outcome elsewhere. What players are shown
reaches the stream from the trace (`g.show`, `g.show_to`, `g.reveal`,
`look_over_shuffled`, a hand revealed: a `show` event; `g.mixed`: a `mix`, unless a
shuffle of just those cards follows): show and mix through those, never by hand. The
recorder writes a `show` only of what no move beside it says (`Recorder::sighting`, with
`What::seen` saying who sees a move's cards), and one needed for cards moved together
before their move, so it never splits them.

## Agent protocol

`dominion-agent` projects a game and a seat's `Knowledge` onto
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

## Undo

A `Table` keeps every answer it took (`Step`: the seat, the `Response` and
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
