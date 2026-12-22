--------------------------- MODULE Retirement -----------------------------
EXTENDS Naturals

(* A durable game eligible for idle expiry. Lookup returns an Arc, then
   the writer waits for the table. A crash or a restart is outside this
   model. A failed move here means the snapshot rename did not happen. *)

VARIABLES indexed, live, archived, writable, writer, idle, scanned, expiredFresh
vars == <<indexed, live, archived, writable, writer, idle, scanned, expiredFresh>>

Init ==
    /\ indexed = TRUE /\ live = TRUE /\ archived = FALSE /\ idle = TRUE
    /\ writable = TRUE
    /\ writer = FALSE /\ scanned = FALSE /\ expiredFresh = FALSE

Lookup ==
    /\ indexed /\ ~writer
    /\ writer' = TRUE
    /\ UNCHANGED <<indexed, live, archived, writable, idle, scanned, expiredFresh>>

(* A commit updates last_active and writes to the live directory. *)
Commit ==
    /\ writer
    /\ writer' = FALSE
    /\ IF writable
          THEN /\ live' = TRUE /\ idle' = FALSE
          ELSE UNCHANGED <<live, idle>>
    /\ UNCHANGED <<indexed, archived, writable, scanned, expiredFresh>>

Scan ==
    /\ indexed /\ idle /\ ~scanned
    /\ scanned' = TRUE
    /\ UNCHANGED <<indexed, live, archived, writable, writer, idle, expiredFresh>>

(* expire acts on a scan. An explicit retire also works on a fresh game.
   With the lock held from the age check to the move, a completed write
   can only be before both (fresh) or after both (retired). *)
Retire(automatic, moved, guard) ==
    /\ indexed
    /\ automatic => (scanned /\ (~guard \/ idle))
    /\ indexed' = (guard /\ ~moved)
    /\ writable' = (~guard \/ ~moved)
    /\ live' = ~moved /\ archived' = moved
    /\ expiredFresh' = (automatic /\ moved /\ ~idle)
    /\ scanned' = FALSE
    /\ UNCHANGED <<writer, idle>>

Step(guard) ==
    \/ Lookup \/ Commit \/ Scan
    \/ \E automatic, moved \in BOOLEAN : Retire(automatic, moved, guard)
    \/ ~indexed /\ ~writer /\ UNCHANGED vars

Next == Step(TRUE)
LegacyNext == Step(FALSE)

TypeOK == {indexed, live, archived, writable, writer, idle, scanned, expiredFresh} \subseteq BOOLEAN
NoResurrection == ~(live /\ archived)
StillReachable == indexed \/ archived
NoStaleExpiry == ~expiredFresh
SingleHome == indexed = live /\ archived = ~live
ReadOnly == writable = indexed
============================================================================
