----------------------------- MODULE Decision -----------------------------
EXTENDS Naturals, Sequences

(* Game::run controls a stack of frames. Only its depth and suspension
   points matter here. Each public Table::respond consumes one ID, even
   inside a batch. Forced engine responses do not cross that boundary.
   Replaying a history prefix restores the frame and seat that asked. *)

CONSTANTS MaxDepth, MaxId
VARIABLES depth, mode, pending, history, id, closed
vars == <<depth, mode, pending, history, id, closed>>
Inputs == {"start", "return", "response"}
Seats == {1, 2}
None == [seat |-> 0, frame |-> 0, number |-> 0]
Tickets == [seat : Seats, frame : 1..MaxDepth, number : 1..MaxId]

Init ==
    /\ depth = 1 /\ mode = "start"
    /\ pending = None /\ history = <<>> /\ id = 1 /\ closed = {}

(* Continue and a forced Ask both return to the same frame. *)
Resume ==
    /\ mode \in Inputs
    /\ mode' \in {"start", "response"}
    /\ UNCHANGED <<depth, pending, history, id, closed>>

Call ==
    /\ mode \in Inputs /\ depth < MaxDepth
    /\ depth' = depth + 1 /\ mode' = "start"
    /\ UNCHANGED <<pending, history, id, closed>>

Done ==
    /\ mode \in Inputs
    /\ depth' = depth - 1
    /\ mode' = IF depth = 1 THEN "finished" ELSE "return"
    /\ UNCHANGED <<pending, history, id, closed>>

Ask(p) ==
    /\ mode \in Inputs
    /\ pending' = [seat |-> p, frame |-> depth, number |-> id]
    /\ mode' = "waiting"
    /\ UNCHANGED <<depth, history, id, closed>>

(* Invalid, misdirected and stale responses stutter. *)
Respond(p, number) ==
    /\ mode = "waiting" /\ id < MaxId
    /\ pending.seat = p /\ pending.number = number
    /\ history' = Append(history, pending)
    /\ closed' = closed \cup {pending.number}
    /\ id' = id + 1 /\ pending' = None /\ mode' = "response"
    /\ UNCHANGED depth

Rewind(n) ==
    /\ mode \in {"waiting", "finished"} /\ id < MaxId
    /\ n \in 1..Len(history)
    /\ history' = SubSeq(history, 1, n - 1)
    /\ id' = id + 1
    /\ pending' = [history[n] EXCEPT !.number = id']
    /\ mode' = "waiting" /\ depth' = history[n].frame
    /\ closed' = IF mode = "waiting" THEN closed \cup {pending.number} ELSE closed

Resign ==
    /\ mode = "waiting"
    /\ pending' = None /\ mode' = "resigned"
    /\ closed' = closed \cup {pending.number}
    /\ UNCHANGED <<depth, id, history>>

Next ==
    \/ Resume \/ Call \/ Done \/ Resign
    \/ \E p \in Seats : Ask(p) \/ \E n \in 1..MaxId : Respond(p, n)
    \/ \E n \in 1..Len(history) : Rewind(n)
    \/ mode \in {"finished", "resigned"} /\ UNCHANGED vars

TypeOK ==
    /\ depth \in 0..MaxDepth /\ id \in 1..MaxId
    /\ mode \in Inputs \cup {"waiting", "finished", "resigned"}
    /\ history \in Seq(Tickets) /\ pending \in Tickets \cup {None}
    /\ closed \subseteq 1..MaxId

Suspension ==
    /\ (mode = "waiting") = (pending # None)
    /\ pending # None => (pending.frame = depth /\ pending.number = id)
    /\ (mode = "finished") = (depth = 0)
FreshDecision == pending.number \notin closed
OrderedHistory ==
    \A n \in 1..Len(history) :
        /\ history[n].number \in closed
        /\ history[n].number < id
        /\ n > 1 => history[n - 1].number < history[n].number
============================================================================
