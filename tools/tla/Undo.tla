------------------------------ MODULE Undo --------------------------------
EXTENDS Naturals

(* An Ask game. Each action holds the table lock. The request is volatile,
   but readers use the version notification to know when to refresh it.
   announced records the last value at a notification or a fresh connection. *)

CONSTANTS Players, MaxAnswers
VARIABLES agents, answers, request, announced
Seats == 1..Players
None == [by |-> 0, cut |-> 0, waiting |-> {}]
Voters(p) == Seats \ (agents \cup {p})

Init ==
    /\ agents \in SUBSET Seats
    /\ answers = 0
    /\ request = None
    /\ announced = None

Notify(r) == /\ request' = r
             /\ announced' = r
             /\ UNCHANGED agents

(* A new answer withdraws its author's own request. Other players may
   play on, but the rewind target stays the same. *)
Answer(p) ==
    /\ answers < MaxAnswers
    /\ answers' = answers + 1
    /\ Notify(IF request.by = p THEN None ELSE request)

(* cut is the number of answers retained, e.g. from a log selection. *)
Ask(p, cut) ==
    /\ request.by \in {0, p}
    /\ cut < answers
    /\ IF Voters(p) = {}
          THEN /\ answers' = cut
               /\ Notify(None)
          ELSE /\ UNCHANGED answers
               /\ Notify([by |-> p, cut |-> cut, waiting |-> Voters(p)])

Allow(p) ==
    /\ p \in request.waiting
    /\ IF request.waiting = {p}
          THEN /\ answers' = request.cut
               /\ Notify(None)
          ELSE /\ UNCHANGED answers
               /\ Notify([request EXCEPT !.waiting = @ \ {p}])

(* Last voter, but replay or commit fails. No new version was sent. *)
FailedRewind(p, keep) ==
    /\ request.waiting = {p}
    /\ request' = IF keep THEN request ELSE None
    /\ UNCHANGED <<agents, answers, announced>>

CancelOrRefuse(p) ==
    /\ p = request.by \/ p \in request.waiting
    /\ Notify(None)
    /\ UNCHANGED answers

Restart ==
    /\ Notify(None)
    /\ UNCHANGED answers

Step(keep) ==
    \/ Restart
    \/ \E p \in Seats :
        \/ Answer(p)
        \/ \E cut \in 0..MaxAnswers : Ask(p, cut)
        \/ Allow(p)
        \/ FailedRewind(p, keep)
        \/ CancelOrRefuse(p)

Next == Step(TRUE)
LegacyNext == Step(FALSE)

TypeOK ==
    /\ agents \subseteq Seats
    /\ answers \in 0..MaxAnswers
    /\ request \in [by : 0..Players, cut : 0..MaxAnswers, waiting : SUBSET Seats]
ValidRequest ==
    request = None \/
        /\ request.by \in Seats
        /\ request.cut < answers
        /\ request.waiting # {}
        /\ request.waiting \subseteq Voters(request.by)

VisibleRequest == request = announced
=============================================================================
