--------------------------- MODULE Admission -----------------------------
EXTENDS Naturals, FiniteSets

(* One account making concurrent direct games within one rolling day.
   The account can be limited to one game with agents. A game costs
   zero, one or two agent seats. A finished direct game can
   be reopened by undo. The table, file and engine work between the lock
   acquisitions can fail. *)

CONSTANTS Games, Daily, Capacity
VARIABLES phase, seats, charged, limited
Ids == 1..Games
At(states) == {g \in Ids : phase[g] \in states}
Cost(group) == Cardinality({g \in group : seats[g] >= 1})
             + Cardinality({g \in group : seats[g] = 2})
AgentGames(group) == {g \in group : seats[g] > 0}
Published == At({"running", "finished", "reopening"})
Running == At({"running"})
InFlight == At({"starting", "reopening"})

Settled == InFlight = {} /\ At({"reserved"}) = {} /\ charged = Published

Init ==
    /\ phase = [g \in Ids |-> "idle"]
    /\ seats = [g \in Ids |-> 0]
    /\ charged = {}
    /\ limited \in BOOLEAN

(* Arena::reserve. A reservation survives until keep or drop. *)
Reserve(g, hold, serial) ==
    /\ serial => Settled
    /\ phase[g] = "idle"
    /\ \E n \in 0..2 :
        /\ Daily = 0 \/ Cost(IF hold THEN Ids ELSE charged) + n <= Daily
        /\ (limited /\ n > 0) =>
             AgentGames(IF hold THEN Running \cup InFlight
                        ELSE Running \cup At({"reserved", "starting"}) \cup (Published \ charged)) = {}
        /\ seats' = [seats EXCEPT ![g] = n]
    /\ phase' = [phase EXCEPT ![g] = "reserved"]
    /\ UNCHANGED <<charged, limited>>

Room(g, hold) ==
    /\ Cardinality(IF hold THEN Running \cup InFlight ELSE Running) < Capacity
    /\ (hold /\ limited /\ seats[g] > 0) => AgentGames(Running \cup InFlight) = {}

(* Hub::host and the finished -> live branch of Hub::rewind. *)
Start(g, hold, serial) ==
    /\ phase[g] = "reserved"
    /\ serial => InFlight = {}
    /\ Room(g, hold)
    /\ phase' = [phase EXCEPT ![g] = "starting"]
    /\ UNCHANGED <<seats, charged, limited>>

Undo(g, hold, serial) ==
    /\ phase[g] = "finished"
    /\ serial => Settled
    /\ ~hold \/ Room(g, hold)
    /\ phase' = [phase EXCEPT ![g] = "reopening"]
    /\ UNCHANGED <<seats, charged, limited>>

Publish(g) ==
    /\ g \in InFlight
    /\ phase' = [phase EXCEPT ![g] = "running"]
    /\ UNCHANGED <<seats, charged, limited>>

(* Busy, setup or snapshot failure. A failed undo leaves the finished
   game and its original seat charge intact. *)
Abort(g) ==
    /\ phase[g] \in {"reserved", "starting", "reopening"}
    /\ IF phase[g] = "reopening"
          THEN /\ phase' = [phase EXCEPT ![g] = "finished"]
               /\ UNCHANGED seats
          ELSE /\ phase' = [phase EXCEPT ![g] = "idle"]
               /\ seats' = [seats EXCEPT ![g] = 0]
    /\ UNCHANGED <<charged, limited>>

Keep(g) ==
    /\ g \in Published \ charged
    /\ charged' = charged \cup {g}
    /\ UNCHANGED <<phase, seats, limited>>

Finish(g) ==
    /\ g \in Running
    /\ phase' = [phase EXCEPT ![g] = "finished"]
    /\ UNCHANGED <<seats, charged, limited>>

Step(hold, serial) ==
    \E g \in Ids :
        \/ Reserve(g, hold, serial) \/ Start(g, hold, serial) \/ Undo(g, hold, serial)
        \/ Publish(g) \/ Abort(g) \/ Keep(g) \/ Finish(g)

Next == Step(TRUE, FALSE)
LegacyNext == Step(FALSE, FALSE)
SerialLegacyNext == Step(FALSE, TRUE)

TypeOK ==
    /\ limited \in BOOLEAN
    /\ phase \in [Ids -> {"idle", "reserved", "starting", "running",
                         "finished", "reopening"}]
    /\ seats \in [Ids -> 0..2]
    /\ charged \subseteq Published
    /\ \A g \in At({"idle"}) : seats[g] = 0

DailyLimit == Daily = 0 \/ Cost(Published) <= Daily
GameLimit == Cardinality(Running) <= Capacity
AccountLimit == limited => Cardinality(AgentGames(Running)) <= 1
HoldsFit == /\ Daily = 0 \/ Cost(Ids) <= Daily
            /\ Cardinality(Running \cup InFlight) <= Capacity
            /\ limited => Cardinality(AgentGames(Running \cup InFlight)) <= 1
============================================================================
