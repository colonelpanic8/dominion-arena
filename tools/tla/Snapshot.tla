----------------------------- MODULE Snapshot -----------------------------
(* One snapshot key. Each attempt can follow a restart with a different
   share_games setting and umask. A reader holds a particular open file,
   even after its temporary name is removed. *)

VARIABLES phase, requested, masked, mode, reader, exposed
vars == <<phase, requested, masked, mode, reader, exposed>>
Access == {"owner", "group"}

Init ==
    /\ phase = "new" /\ mode = "absent"
    /\ requested = "owner" /\ masked = FALSE
    /\ reader = FALSE /\ exposed = FALSE

(* Store::publish calls private_file before writing. Previously an open
   with truncation kept any leftover file's mode and open readers. *)
Open(fresh, masks) ==
    /\ phase \in {"new", "published", "interrupted"}
    /\ requested' \in Access /\ masked' \in masks
    /\ phase' = "open"
    /\ mode' = IF fresh THEN "owner"
               ELSE IF phase = "interrupted" THEN mode
               ELSE IF masked' THEN "owner" ELSE requested'
    /\ reader' = (~fresh /\ phase = "interrupted" /\ reader)
    /\ UNCHANGED exposed

(* A chmod after writing cannot revoke an existing handle. *)
Write(fresh) ==
    /\ phase = "open"
    /\ phase' = "ready"
    /\ exposed' = (exposed \/ (reader /\ requested = "owner"))
    /\ mode' = IF fresh THEN requested ELSE mode
    /\ UNCHANGED <<requested, masked, reader>>

HoldReader ==
    /\ phase = "ready" /\ mode = "group" /\ ~reader
    /\ reader' = TRUE
    /\ UNCHANGED <<phase, requested, masked, mode, exposed>>

Interrupt ==
    /\ phase \in {"open", "ready"}
    /\ phase' = "interrupted"
    /\ UNCHANGED <<requested, masked, mode, reader, exposed>>

Rename ==
    /\ phase = "ready"
    /\ phase' = "published"
    /\ UNCHANGED <<requested, masked, mode, reader, exposed>>

Step(fresh, masks) ==
    Open(fresh, masks) \/ Write(fresh) \/ HoldReader \/ Interrupt \/ Rename

Next == Step(TRUE, BOOLEAN)
LegacyNext == Step(FALSE, BOOLEAN)
UnmaskedLegacyNext == Step(FALSE, {FALSE})

TypeOK ==
    /\ phase \in {"new", "open", "ready", "interrupted", "published"}
    /\ requested \in Access /\ mode \in Access \cup {"absent"}
    /\ masked \in BOOLEAN /\ reader \in BOOLEAN /\ exposed \in BOOLEAN
    /\ reader => mode = "group"

SharedReadable == (phase = "published" /\ requested = "group") => mode = "group"
PrivateStaysPrivate == (phase = "published" /\ requested = "owner") => mode = "owner"
ReaderIsolated == ~exposed
============================================================================
