-------------------------- MODULE Matchmaking ----------------------------
EXTENDS Naturals, FiniteSets

(* Project the lobby onto one account. Compatible partners are available
   nondeterministically. Odd searches accept house agents, even searches
   require humans. Search identities distinguish even same-millisecond calls.
   Game 0 is a timed game started at a table. *)

CONSTANT Searches
Ids == 1..Searches
VARIABLES serial, wanted, queue, pick, starting, running, shown, house

Init ==
    /\ serial = 0 /\ wanted = 0 /\ queue = {} /\ shown = 0
    /\ pick = 0 /\ starting = {} /\ running = {} /\ house = {}

Search(hold) ==
    /\ serial < Searches /\ running = {}
    /\ ~hold \/ starting = {}
    /\ serial' = serial + 1
    /\ wanted' = serial' /\ queue' = {serial'} /\ shown' = 0
    /\ UNCHANGED <<pick, starting, running, house>>

(* cancel_search and leave_all dismiss the result, even for a match that
   has already taken its players. They do not resign a game. *)
Cancel ==
    /\ wanted' = 0 /\ queue' = {} /\ shown' = 0
    /\ UNCHANGED <<serial, pick, starting, running, house>>

Ready(hold) ==
    /\ 0 \notin starting /\ running = {}
    /\ ~hold \/ starting = {}
    /\ starting' = starting \cup {0}
    /\ wanted' = 0 /\ queue' = {} /\ shown' = 0
    /\ UNCHANGED <<serial, pick, running, house>>

(* match_house chooses a candidate, then reserves outside the lock. *)
PickAgent(s) ==
    /\ s \in queue \ starting /\ s % 2 = 1 /\ pick = 0
    /\ pick' = s
    /\ UNCHANGED <<serial, wanted, queue, starting, running, shown, house>>

DropPick ==
    /\ pick # 0 /\ pick' = 0
    /\ UNCHANGED <<serial, wanted, queue, starting, running, shown, house>>

(* A normal group claims its entries together. A house match must also
   check that the entry is the very one that requested its candidate. *)
Claim(s, agent, hold) ==
    /\ s \in queue \ starting
    /\ agent => (pick # 0 /\ (~hold \/ s = pick))
    /\ pick' = IF agent THEN 0 ELSE pick
    /\ starting' = starting \cup {s}
    /\ house' = IF agent THEN house \cup {s} ELSE house
    /\ queue' = IF hold THEN queue ELSE queue \ {s}
    /\ UNCHANGED <<serial, wanted, running, shown>>

Failed(s, hold) ==
    /\ s \in starting
    /\ starting' = starting \ {s}
    /\ queue' = IF hold \/ s = 0 THEN queue ELSE queue \cup {s}
    /\ house' = house \ {s}
    /\ UNCHANGED <<serial, wanted, running, shown, pick>>

Hosted(s, hold) ==
    /\ s \in starting
    /\ starting' = starting \ {s}
    /\ running' = running \cup {s}
    /\ shown' = IF s # 0 /\ (~hold \/ s \in queue) THEN s ELSE shown
    /\ queue' = IF hold THEN queue \ {s} ELSE queue
    /\ UNCHANGED <<serial, wanted, pick, house>>

Finish(s) ==
    /\ s \in running
    /\ running' = running \ {s}
    /\ house' = house \ {s}
    /\ UNCHANGED <<serial, wanted, queue, shown, pick, starting>>

Step(hold) ==
    \/ Search(hold) \/ Cancel \/ Ready(hold) \/ DropPick
    \/ \E s \in Ids : PickAgent(s) \/ Claim(s, TRUE, hold) \/ Claim(s, FALSE, hold)
    \/ \E s \in 0..Searches : Failed(s, hold) \/ Hosted(s, hold) \/ Finish(s)

Next == Step(TRUE)
LegacyNext == Step(FALSE)

TypeOK ==
    /\ serial \in 0..Searches /\ {wanted, pick, shown} \subseteq 0..serial
    /\ queue \subseteq 1..serial /\ (starting \cup running) \subseteq 0..serial
    /\ house \subseteq (starting \cup running) \ {0}

OneGame == Cardinality(running) <= 1
CurrentQueue == queue \subseteq {wanted}
CurrentResult == shown = 0 \/ shown = wanted
RequestedOpponent == \A s \in house : s % 2 = 1
Exclusive == /\ Cardinality(starting) + Cardinality(running) <= 1
             /\ running # {} => queue = {}
             /\ shown # 0 => queue = {}
============================================================================
