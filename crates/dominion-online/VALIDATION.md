# Validation log

What was checked against dominion.games while this backend was written, in November 2026,
with client 2.3.7. See [the guide](README.md#verification) for the checks to run now.

## Live validation (2026-11-15)

Using an authorized idle account, the native client authenticated and remained
connected through a 31-second heartbeat check. Two unrated games against Lord
Rattington completed through the stdio MCP tools with this required kingdom:
Village, Smithy, Market, Moat, Festival, Laboratory, Chapel, Cellar, Workshop,
Militia. The throwaway test responder bought money and Provinces; it did not
exercise every card in that kingdom. The official results were 43–33 after 23
turns and 36–21 after 20 turns, both won by the server bot.

The second run verified in-process socket reconnect, replacement snapshot and
rejection of an old decision without consuming its replacement. Restart recovery
was also exercised while correcting decoder mismatches. These runs found
migrated preference types, anonymous reordering, absent pile-top sentinels, and
duplicate snapshot requests; each has a synthetic regression test. There is no live evidence yet for every expansion or games with more than one bot.

A further Seaside/Intrigue game completed after restart recovery at turn 9,
finishing 59–11 for Lord Rattington. Its required kingdom was Haven, Native
Village, Fishing Village, Masquerade, Baron, Nobles, Courtyard, Mining Village,
Bridge, Upgrade. The responder bought and played Action cards, exercising
Duration bonuses, set-aside cards, passing, topdecking and modes. This exposed a
normal decision-log replacement incorrectly invalidating a newer question; a
regression test now preserves the question while replacing those log entries.

A separate live lifecycle check verified two consecutive games in one MCP
process: resigning returns the server's finished result, `new_game` leaves only
the completed table and waits for a different game snapshot, and the second
game can also be resigned cleanly.

## Offline adversarial validation (2026-11-16)

The [semantic campaign](../../tools/protocol-proof/README.md#adversarial-semantic-campaign)
compares nested answers with actual pinned upstream methods and checks reducer
knowledge against independent synthetic card-location traces. It found and fixed
partial/optional ordering, empty complex branches, untouched AND siblings,
card-name selection constraints, schema-invalid action values, and inspection
copy identities surviving shuffles or anonymous departures. Separately observed
copies now contribute to guaranteed composition without counting repeated reveals
twice. Turn changes also retire question-only visibility.

The default tests retain 20 focused upstream cases plus 128 deterministic seeds,
and 64 reducer streams of 96 transitions each. Larger ranges and single-seed
reproduction are documented with the tooling. These offline traces do not run
local Dominion rules and do not add live expansion coverage or prove official
server acceptance of every generated tree.

## Managed live validation (2026-11-16)

The deployed server's Terra agent completed two unrated official-server bot games
through the managed runner and common MCP tools. The Base kingdom listed above
finished 31–25 to Lord Rattington (15 turns for the bot, 14 for the agent), with
an explicit socket reconnect and agent resume during the game.

A Nocturne kingdom finished 46–42 for the agent after 18 turns each. Required
piles were Necromancer, Druid, Cemetery, Secret Cave, Shepherd, Monastery,
Devil's Workshop, Exorcist, Cobbler and Crypt, with Way of the Turtle and
Innovation. This run survived both an explicit socket reconnect and a full
server-process restart at turn 5: the same game was restored with a new decision
epoch, and the selected agent was reattached through management. Observed
interactive sources included Cemetery, Cobbler, Devil's Workshop and Shepherd;
Way of the Turtle's set-aside/replay choice was also used. A card's presence in
the kingdom alone is not evidence that its abilities were exercised: Druid's
Boons and Innovation's effect were not verified by this run.

The deployed browser flow verified all three game-type selectors, bot creation,
live table rendering, pause/resume, explicit resign, result display and reconnect.
A subsequent game after a completed-game reconnect exposed stale table
membership; the client now handles the server's already-left-table response
only while leaving a verified completed table. Browser checks also exposed a
cached generated-script URL and a missing shared-table context; both have
regression fixes. Native Arena chat and native rating/clock headers are omitted
from the official table; its active game mode comes from official management.

Public human matchmaking criteria, verified-roster/rating gates, queue capacity,
notification gaps and cancellation races have synthetic coverage. No public
human match was started during this live validation.
