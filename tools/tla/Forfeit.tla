---------------------------- MODULE Forfeit -------------------------------
EXTENDS Naturals

(* Two seats, zero increment. Time is measured in ticks. The two initial
   banks can differ after earlier turns. The table lock covers the split
   write of the new clock in commit_meta and its origin in changed. *)

CONSTANTS Horizon, Away, Slow
VARIABLES now, since, deciding, bank, connected, writing, candidate, ended
vars == <<now, since, deciding, bank, connected, writing, candidate, ended>>
Seats == {1, 2}
None == [seat |-> 0, cause |-> "none"]
Flag == [seat |-> deciding, cause |-> "timeout"]
AwayLoss == [seat |-> deciding, cause |-> "abandoned"]
Expired == since + bank[deciding] <= now
Due ==
    IF Expired THEN Flag
    ELSE IF now >= since + Slow \/ (now >= since + Away /\ deciding \notin connected)
         THEN AwayLoss ELSE None

Init ==
    /\ now = 0 /\ since = 0
    /\ deciding = 1 /\ bank = <<4, 1>>
    /\ connected = {}
    /\ writing = FALSE /\ candidate = None /\ ended = None

Tick ==
    /\ ended = None
    /\ ~writing /\ now < Horizon
    /\ now' = now + 1
    /\ UNCHANGED <<since, deciding, bank, connected, writing, candidate, ended>>

(* A connection keeps the seat present for this trace. *)
Reconnect ==
    /\ ended = None
    /\ connected' = connected \cup {deciding}
    /\ UNCHANGED <<now, since, deciding, bank, writing, candidate, ended>>

Answer ==
    /\ ended = None
    /\ ~writing /\ ~Expired
    /\ deciding' \in Seats
    /\ bank' = [bank EXCEPT ![deciding] = @ - (now - since)]
    /\ writing' = TRUE
    /\ UNCHANGED <<now, since, connected, candidate, ended>>

FinishAnswer ==
    /\ ended = None
    /\ writing
    /\ since' = now /\ writing' = FALSE
    /\ UNCHANGED <<now, deciding, bank, connected, candidate, ended>>

(* A resignation can arrive before the next sweep, after the other
   player's clock already ran out. *)
Resign(p, locked) ==
    /\ ended = None /\ ~writing
    /\ ended' = IF locked /\ Expired THEN Flag ELSE [seat |-> p, cause |-> "resigned"]
    /\ candidate' = None
    /\ UNCHANGED <<now, since, deciding, bank, connected, writing>>

(* Allow a candidate to go stale. The current sweep holds the lock
   through settlement, which rules out these intervening changes. *)
Scan ==
    /\ ended = None
    /\ ~writing /\ candidate = None /\ Due # None
    /\ candidate' = Due
    /\ UNCHANGED <<now, since, deciding, bank, connected, writing, ended>>

(* A caller checking the clock without the table lock can read the next
   seat's bank relative to the previous seat's start time. *)
CheckClock(locked) ==
    /\ ended = None /\ ~locked
    /\ candidate = None /\ Expired
    /\ candidate' = Flag
    /\ UNCHANGED <<now, since, deciding, bank, connected, writing, ended>>

Settle(recheck) ==
    /\ ended = None
    /\ ~writing /\ candidate # None
    /\ ended' = IF recheck /\ candidate # Due THEN None ELSE candidate
    /\ candidate' = None
    /\ UNCHANGED <<now, since, deciding, bank, connected, writing>>

Step(locked) ==
    \/ ended # None /\ UNCHANGED vars
    \/ Tick
    \/ Reconnect
    \/ Answer
    \/ FinishAnswer
    \/ \E p \in Seats : Resign(p, locked)
    \/ Scan
    \/ CheckClock(locked)
    \/ Settle(locked)

Next == Step(TRUE)
LegacyNext == Step(FALSE)

TypeOK ==
    /\ now \in 0..Horizon /\ since \in 0..now
    /\ deciding \in Seats /\ bank \in [Seats -> 0..4] /\ connected \subseteq Seats
    /\ writing \in BOOLEAN
    /\ candidate \in {None} \cup [seat : Seats, cause : {"timeout", "abandoned"}]
    /\ ended \in {None} \cup [seat : Seats, cause : {"timeout", "abandoned", "resigned"}]

CurrentForfeit == ended.cause = "abandoned" => ended = Due
RealTimeout == ended.cause = "timeout" => ended = Due
FlagFirst == ended.cause = "resigned" => ~Expired

(* Once the clock has expired at a stable decision, a recurring sweep
   with successful saves must eventually end the game. *)
Spec == Init /\ [][Next]_vars /\ WF_vars(Scan) /\ WF_vars(Settle(TRUE))
TimeoutEnds == (~writing /\ Expired) ~> (ended # None)
============================================================================
