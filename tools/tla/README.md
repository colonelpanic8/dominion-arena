# State machines in Dominion Arena

The most useful boundaries to check are the places where the server releases a
lock, saves a snapshot, or hands work to another component. For example,
`Hub::host` can expose a game before its lobby table knows the game ID. If the
game ends in between, a callback alone cannot release the table.

## Reproduce the checks

From the repository root, with Nix and Just available, run these separately.

```sh
just model-check
just model-check --traces
```

The first command checks the current transitions in every `.cfg`. The second
checks 25 earlier failure cases separately against the old transitions, prints
a shortest counterexample in each case, and fails unless TLC reports the expected
invariant violation. The runner also requires each replayed property in the
current configuration. A syntax error or a different failing property fails
the run. `SerialLegacyNext` requires setup and seat charges to finish before
another request starts, isolating the undo path. `UnmaskedLegacyNext`
allows group access at creation so a restrictive umask cannot hide a
permission error on retry. The models share actions
between versions so the changed guards are visible in one place. The legacy
actions describe the earlier code, so this mode works without reverting Rust
files.

The Just recipe takes TLC from the flake's pinned nixpkgs. With TLC on PATH,
`bash tools/tla/check.sh` and `bash tools/tla/check.sh --traces` work too. To
inspect one model, run e.g. `tlc -config Undo.cfg Undo` inside this directory.
TLC explores breadth first. It prints the initial state, the variables changed
by each action and the complete failing state. TLA+ sets are unordered. One
step represents an atomic observation or update. A Rust call may span several
steps.

## Map from a decision to an archived game

| Machine | State and transitions | Implementation |
| --- | --- | --- |
| Engine execution | Popping a frame resumes it. `Continue` restores it, `Call` stacks the parent and child, and `Done` passes a return value to the parent. `Ask` immediately answers a forced decision or suspends with the frame on the stack. A valid response resumes that frame. A rejected response leaves the decision open. Resignation terminates play. | [Game::run, respond and resign](../../crates/dominion-engine/src/game.rs) |
| Turn | Start → Action → Buy → Night → Cleanup → end of turn. Actions and buys can loop. Effects can return Buy to Action. The game frame chooses another turn, including extra turns and the Fleet round, or ends the game. | [resume_turn and resume_game](../../crates/dominion-engine/src/frame.rs) |
| Trigger window | An occasion opens a window. Scan for eligible triggers, ask if ordering or an optional choice is needed, resolve a child or decline, then scan again. The window remembers the triggers resolved and declined. It returns when none remain. | [Window::resume](../../crates/dominion-engine/src/trigger.rs) |
| Agent table | At decision `dN`, check the seat, ID and response. A successful answer extends history. Rewind replays a prefix and issues a fresh ID even at an old position. Read-only replay may reuse a matching prefix. A resignation closes the game to rewind. | [Table::check_decision, respond, rewind and replay](../../crates/dominion-agent/src/table.rs) |
| Shared seat | A person plays their own seat or attaches a model. The controller can take the seat, invite advice and hand it back. The current holder may answer. Detachment returns the owner's seat. The model's messages and the decision are separate. | [ModelControl::turn and direct](../../crates/dominion-server/src/model_control.rs), [Hosted::turn_of](../../crates/dominion-server/src/hub.rs) |
| Lobby | A player can queue, sit at a table, spectate or leave. Starting a game takes a claim on its players while the hub builds it. A successful start publishes a game ID. Failure releases the claims. | [Matchmaking](Matchmaking.tla), [LobbyTable](LobbyTable.tla) |
| Hub | A reservation holds capacity until setup succeeds or fails. A running game can finish by play, resignation or forfeit. Undo can reopen an eligible finished direct game. Retirement makes the snapshot read-only. | [Admission](Admission.tla), [Undo](Undo.tla), [Forfeit](Forfeit.tla), [Retirement](Retirement.tla) |
| Recording | A snapshot commits the change and its pending events. Stream writes advance the recorded prefix. A failed write is retried, repeated failures stop recording, and a replayed history replaces the stream. A reconstructed stream becomes stale if the history changes. | [Hub::commit_meta, write_events and stream_state](../../crates/dominion-server/src/hub/persistence.rs), [Store](../../crates/dominion-server/src/store.rs) |
| Snapshot publication | Create a private temporary file, write it, apply the chosen sharing policy, sync and rename. A failed attempt can leave a temporary file and open readers. The next attempt starts with a fresh file. | [Snapshot](Snapshot.tla), [Store::publish and private_file](../../crates/dominion-server/src/store.rs) |
| Agent runner | A runner connects and offers agents. The server sends the desired jobs. For each game and seat, keep a matching task, cancel a removed or changed one, and start a missing one. A cancelled task can still be finishing. | [Arena::dispatch and runner_gone](../../crates/dominion-server/src/arena/house.rs), [reconcile](../../crates/dominion-server/src/runner.rs) |
| Official connection | On reconnect, choose the endpoint, attempt session authentication or log in, then wait for confirmation and a fresh snapshot if play was in progress. A timeout or connection error enters the failure path. | [Runtime::reconnect, restore_connection and confirm_connection](../../crates/dominion-server/src/online/runtime.rs) |
| Browser view | A change event triggers a fetch. A current view replaces the board. An older reply can fill a log gap. A missing tail needs a refetch, a new undo count needs the full log, and an old undo count is ignored. An official account can use a whole replacement view. | [refresh and sent](../../crates/dominion-web/src/game/mod.rs), [GameState::apply and apply_whole](../../crates/dominion-web/src/game/state.rs) |

The models below each project part of this map. They are independent state
spaces. For example, admission treats an undo as a request for a slot, while
the undo model treats a full server as one possible failure of rewind. A
counterexample is a sequence to test in Rust. A successful bounded check does
not prove that every Rust interleaving, card effect or crash is covered.
Turn and trigger details, shared-seat policy, the runner and official
connections are mapped for context and have no separate specification here.

## What TLC checks

| Specification | Finite scope | Properties | Distinct states |
| --- | --- | --- | ---: |
| [Decision](Decision.tla) | Two seats, stack depth 1–3, IDs 1–4 | A suspended frame owns exactly one pending decision. Consumed and discarded IDs stay closed. The answer history is ordered. | 5,022 |
| [Admission](Admission.tla) | Three games, one account, up to two agent seats each, two seats per day, two running games and an optional cap of one game with agents | Published games respect all three caps. Each cap still holds when its pending reservations are counted. | 9,890 |
| [Matchmaking](Matchmaking.tla) | One player, three successive searches, one table start, compatible opponents supplied nondeterministically | At most one timed game can start or run. The queue and the result refer only to the current search. House opponents require consent from that search. | 74 |
| [LobbyTable](LobbyTable.tla) | An enduring host, one other account, one sponsored agent, two or three seats | An agent has a sponsor. Readiness belongs to this table size. A published game has a live table until end or expiry. | 98 |
| [Undo](Undo.tla) | Four seats, all 16 subsets of agent seats, up to five answers | A request refers to an earlier answer and waits for eligible voters. Its value agrees with the last notification. | 2,376 |
| [Forfeit](Forfeit.tla) | Two seats, initial banks of four ticks and one tick, five ticks of time | A loss matches the seat and reason currently due. A clock flag precedes a later resignation and eventually ends the game. | 714 |
| [Recording](Recording.tla) | Setup and four answer batches with two possible values, three consecutive stream failures | The file prefix and pending tail reconstruct the committed history both in memory and on restart. Stopped recorders stay off. | 7,562 |
| [Snapshot](Snapshot.tla) | One key, private or group access, two umask settings, one reader and repeated interruptions | Each published file has the requested group access. A reader of an earlier temporary file cannot read a private retry. | 25 |
| [Retirement](Retirement.tla) | One game, one writer already holding a reference, an expiry scan or explicit retirement, successful or failed snapshot move | The snapshot has one home. A failed move leaves it reachable. A fresh write prevents idle expiry. Archived handles are read-only. | 12 |
| [ViewSync](ViewSync.tla) | One Arena page, two restarts, three changes per process and one delayed response at a time | A successful refresh catches up to the server. A delayed response cannot take the page back to an earlier position. | 2,715 |

TLC 2.19 found 28,488 distinct states across the ten independent models
with the checked-in configurations. Both temporal properties use weak
fairness. `Forfeit.TimeoutEnds` assumes a recurring sweep
and successful forfeit saves. `LobbyTable.ReleasesTable` assumes publication
returns and the end callback is eventually delivered. Other checks are safety
properties. There is no claim that opponents appear, voters agree, or arbitrary
card scripts terminate.

## Transitions and failure cases

### Admission and the hub

```mermaid
stateDiagram-v2
    [*] --> Reserved: reserve seats
    Reserved --> Starting: claim game slot
    Reserved --> [*]: busy or cancel
    Starting --> [*]: setup or save fails
    Starting --> Running: publish snapshot
    Running --> Finished: end or forfeit
    Finished --> Reopening: eligible undo and free slot
    Reopening --> Finished: replay or save fails
    Reopening --> Running: commit rewind
    Finished --> Archived: retire or expire
    Running --> Archived: idle expiry or allowed retirement
```

[Reservation](../../crates/dominion-server/src/arena/house.rs) counts a seat
from acceptance until release. Success changes the pending seat to a dated
charge. Failure releases it. Finishing a game frees its game slot and leaves
the daily charge in place. [GameSlot](../../crates/dominion-server/src/hub.rs)
holds capacity under the hub index, including while saving outside that lock.
A running game already in the set of claims counts once.
[Arena::refresh_agent_limits](../../crates/dominion-server/src/arena/house.rs)
resolves each limited account and its bots at startup and when reserving
agent seats. The hub checks these groups when starting a game, attaching a
model or reopening a finished game.

| Property | Earlier sequence | Effect |
| --- | --- | --- |
| `DailyLimit` | Publish a one-seat game. Before settling the charge, admit a two-seat game. | Three seats consumed against a limit of two. |
| `GameLimit` | With one game running, two more starts both observe the last free slot, then publish. | Three games run at once. |
| `GameLimit` with serialized starts | Finish one game, fill both slots, then undo the finished game. | Reopening exceeds capacity even without simultaneous starts. |
| `AccountLimit` with serialized starts | Finish a game with an agent, start another, then undo the first. | The account now has two agent games against a limit of one. |

The model represents a group by a single account within one rolling-day
window. Resolving group membership, attaching models to running games,
time-based pruning, changing server limits and rebuilding the in-memory
counters across restarts are outside its scope.

### Searches and table starts

```mermaid
stateDiagram-v2
    [*] --> Queued: search
    Queued --> Queued: replace
    Queued --> [*]: cancel or leave
    Queued --> Claimed: compatible group or revalidated agent
    Claimed --> Queued: setup fails
    Claimed --> Dismissed: cancel or leave
    Claimed --> Matched: publish result
    Dismissed --> [*]: setup returns
    Matched --> [*]: dismiss or expire result
```

[Matching](../../crates/dominion-server/src/arena/matching.rs) keeps a claimed
entry in its original queue position. `State::launching` prevents another
group or [table](../../crates/dominion-server/src/arena/tables.rs) from
starting for the same player. A cancellation after a claim hides any result.
A game already being set up can still start for all its participants. Cancel
does not resign that game. A reference to an entry identifies the particular
search, including two searches made within one millisecond.

| Property | Earlier sequence | Effect |
| --- | --- | --- |
| `OneGame` | Claim a match, then start a table before the match publishes. | The same player enters two timed games. |
| `CurrentQueue` | Claim a search, replace or cancel it, then fail setup. | The old search reappears. |
| `CurrentResult` | Claim a search, replace or cancel it, then finish setup. | An obsolete result is published. |
| `RequestedOpponent` | Select an agent, replace the search with humans only, then claim by account. | The old choice consumes the new search. |

The host and the players mark a table ready. With no open seat and all
required votes, the server freezes a separate roster and marks the table
starting. Setup runs outside the lobby lock. A failed setup resets readiness.
On success, publication attaches the game and checks whether it still
holds the table. A running game or an ending still awaiting durable storage
holds its table. Release is conditional on the game ID, so a late callback
cannot release a subsequent game. The model's end transition represents a
durable ending. A Rust test exercises a delayed directory sync.

| Property | Earlier sequence | Effect |
| --- | --- | --- |
| `SponsorPresent` | Remove an agent's sponsor, or let them leave during play. | The agent could be seated and charged again for a rematch. |
| `ReadyRoster` | Mark ready at two seats. Clone the seats, resize and install the clone after clearing the old votes. | The old Ready flag survives at three seats. |
| `NoStuckTable` | Host, end, deliver the callback, then publish the game ID. | The table waits for a callback already delivered. |
| `NoExpiredLock` | Publish an unfinished game, then expire it for inactivity. | No end callback arrives to unlock the table. |

The match model represents one account's view of competing starts. It
abstracts away the rating algorithm, banned-card lists and other players'
queues. The table model represents the final vote and remaining seats with
`Begin`. It checks a resize, departure and rematch, with the host staying.

### Decisions and undo votes

```mermaid
stateDiagram-v2
    [*] --> Resuming
    Resuming --> Resuming: call, return, continue or forced response
    Resuming --> Waiting: public decision
    Waiting --> Waiting: invalid answer
    Waiting --> Resuming: valid answer
    Waiting --> Waiting: replay prefix with fresh ID
    Waiting --> Resigned: resign
    Resuming --> Finished: root frame returns
    Finished --> Waiting: permitted rewind
```

[Decision](Decision.tla) retains frame depth and the seat that asked. It
abstracts the frame contents, legality of individual answers and card rules.
The engine's forced choices stay inside `Game::run`. Each external response
that reaches `Table::game_respond` advances the decision ID. Rewind drops a
suffix of the history but advances the ID again. The set of closed IDs is
model bookkeeping, so the check can catch reuse even for discarded answers.

For an eligible `Ask` undo, `Hub::undo` records a requester, a fixed history
cut and the other non-agent seats. With no voters it rewinds immediately.
Otherwise each approval removes one voter. A refusal, withdrawal, answer by
the requester or restart clears the request. The last approval must commit
the rewind before clearing it. A different seat can play while the request
waits. This model assumes the game remains eligible and abstracts away how a
valid log position was picked.

`VisibleRequest` checks that readers can see a change to the request.
Previously the last approval took the request out of memory before saving.
If the save failed, the request disappeared with no new version for readers.
The request and earlier votes now survive a failure before publication.
The last voter can retry. Once a rewind is published, even if directory
sync fails, readers see a new version and the vote is cleared. The
[recovery path](../../docs/recording.md#snapshots-and-streams) blocks
further changes until the snapshot is durable. The model treats publication
as a successful rewind and leaves the sync retry to the Rust tests.

### Forfeits

The [hub](../../crates/dominion-server/src/hub.rs) holds the table lock
from the deadline check through the change. The sweep computes the deciding
seat and cause in that same critical section. A clock flag takes precedence
over abandonment and voluntary resignation. End callbacks run after release.

The model allows a longer delay between noticing a possible loss and acting
on it. The corrected transition requires the same seat and cause to be due
at commit. That also checks the case where nothing changes between the
observations, as in the current sweep.

| Property | Earlier sequence | Effect |
| --- | --- | --- |
| `CurrentForfeit` | Notice an absent seat, let it reconnect, then apply the old finding. | A player who had returned could lose for absence. A move could also change the deciding seat. |
| `RealTimeout` | Spend one tick on seat 1. Write seat 2's bank of one tick. Check before updating the decision start. | Subtracting seat 1's elapsed time from seat 2's bank could end the game immediately. |
| `FlagFirst` | Seat 2 runs out of time. Seat 1 resigns before the sweep. | The wrong player could lose. A voluntary resignation now checks the clock first. |

Time is discrete, with zero increment. The model combines the away grace
and last-seen tests into one threshold. A returning player stays present.
The model separates updates to the bank and its start time to expose a
torn read. It omits time spent performing I/O and reconnects during a save.

### Recording, restart and retirement

[Recording](Recording.tla) distinguishes the committed snapshot, the durable
event file and the live unwritten tail. On success a stream write consumes
the tail. On restart only the prefix promised by the snapshot counts. A
subsequent append cuts back any excess. Rewind resets the prefix to zero
and the next write replaces the whole stream. The model allows partial
appends and a failed replacement leaving either the old or the new file.
It assumes atomic snapshot replacement and a successful transition to
stopped after three failures. Encoding, reconstructed streams, failed
directory syncs and a second failure while marking a stream incomplete are
outside this check.

[Snapshot](Snapshot.tla) follows the temporary file between opening it and
publishing it by rename. The server may restart with a different
`share_games` setting or umask after an interruption. A group reader can
keep a file open across that restart.

| Property | Earlier sequence | Effect |
| --- | --- | --- |
| `SharedReadable` | Enable sharing and save under umask `077`. | The mask removes the requested group read bit. |
| `SharedReadable` with group reads allowed at creation | Interrupt a private save, then retry with sharing enabled. | Truncating the existing file preserves its private mode. |
| `PrivateStaysPrivate` | Interrupt a shared save, then retry with sharing disabled. | The new snapshot still has group access. |
| `ReaderIsolated` | A reader opens a shared temporary file. The save fails and a private retry writes into the same file. | The old handle can read the new contents, even if permissions change later. |

[Store::publish](../../crates/dominion-server/src/store.rs) starts each
attempt with a fresh private file. It sets mode `0640` after writing only
when sharing is enabled. The model tracks the group read bit and whether
an open reader follows the retry. It assumes serialized saves per key and
ordinary Unix file permissions. It omits ACLs and failures after rename.

[Retirement](Retirement.tla) separates finding a game in the index from
acquiring its table lock. A reference obtained during lookup can outlive
index membership. The lock covers checking eligibility, moving the snapshot
and marking the game archived. A writer checks that status under the same
lock. The stream files move after the snapshot. An error at that point is
reported and the archived game stays read-only.

| Property | Earlier sequence | Effect |
| --- | --- | --- |
| `NoResurrection` | Find a game, retire it, then commit through the old reference. | A second live snapshot could appear beside the archive and reload on restart. |
| `StillReachable` | Remove the game from the index, then fail to move the snapshot. | A live file remained but the server no longer served the game. |
| `NoStaleExpiry` | Decide a game is idle, commit a move, then apply the earlier idle decision. | An active game was archived. |

The retirement model treats the snapshot rename as the point of retirement.
It covers completed writes and failed moves, with one pending writer. The
Rust tests also exercise a stream move failing after the snapshot moved.
A process crash during the multi-file move and independent token touches
during an expiry scan are outside the model.

### Reconnecting viewers

[ViewSync](ViewSync.tla) separates the committed change from the version
sent to a page. A feed event with the held version skips the fetch. A
response older than the held version can contribute log entries but cannot
replace the board. An answer reply can replace the board at an equal version.

| Property | Earlier sequence | Effect |
| --- | --- | --- |
| `CurrentView` | A page holds version 0. A change commits, the server restarts and the page reconnects at 0. | The page misses the change. A page holding a higher version also ignores new positions until the counter catches up. |
| `NoRollback` | Delay a reply at version 1. Restart, commit another change, show that new version 1, then deliver the old reply. | An older position replaces a newer one. A finished game can appear live again. |

[Store::next_game_version](../../crates/dominion-server/src/store.rs) saves a
new epoch under the directory lock before the hub serves restored games.
New games start at zero. Each restored game gets the epoch in the upper bits
of its counters and 32 bits for changes in that run. The largest safe
JavaScript integer is reserved for an immutable archive. Startup fails if an
existing epoch is unreadable or the next range would overlap the archive.
This allows 2,097,150 persistent hub starts. The check assumes fewer than
2³² changes per counter per run, an intact state directory, a successful
fetch and an unchanged undo count. It omits log merging and network retries.

## Rust checks

The tests exercise real components at the boundaries represented in the
models. They stage the relevant interleavings with reservations, saved
references and callbacks instead of relying on scheduler timing. Reproducing
the original races also used temporary pauses between clock reads, before
expiry and around matchmaking and table publication. The permanent
`--traces` command reproduces the abstract schedules in TLC.

```sh
cargo test --locked -p dominion-server --lib -- store::tests:: arena::tests:: arena::tables::tests:: arena::matching::tests:: hub::
cargo test --locked -p dominion-server --test arena --test house --test hub --test lobby --test persist --test recording --test backfill
cargo test --locked -p dominion-agent --test protocol --test typed_response --test recording -- \
  undo_goes_back_to_any_earlier_answer bad_answers_are_rejected_with_reasons \
  typed_and_agent_answers_share_knowledge_log_cursors_and_undo \
  typed_rejections_leave_the_entire_table_unchanged \
  a_replay_to_look_at_never_records_and_an_undo_records_afresh
```

The [store tests](../../crates/dominion-server/src/store.rs) change the
sharing policy after an interrupted save and keep an old reader open.
The [arena tests](../../crates/dominion-server/src/arena/tests.rs) cover
provisional charges, concurrent agent limits, simultaneous table and match
starts, departing sponsors and idle expiry. The
[matching tests](../../crates/dominion-server/src/arena/matching.rs)
cover cancellation, search replacement and late completions. The
[table tests](../../crates/dominion-server/src/arena/tables.rs) cover roster
replacement and early callbacks. The [hub tests](../../crates/dominion-server/src/hub.rs)
exercise failed saves, sync recovery, undo retries, slot reuse, forfeits, archive
failures and stale writers. The [agent tests](../../crates/dominion-agent/tests/protocol.rs)
exercise real decision IDs and history replay. The [persistence tests](../../crates/dominion-server/tests/persist.rs)
deliver real hub responses to the browser's `GameState` across restarts and
check the last live version range. The
[recording tests](../../crates/dominion-server/tests/recording.rs) cover
restart, cutting back a file to the snapshot and replacing it after an undo.
