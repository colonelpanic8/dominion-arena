----------------------------- MODULE ViewSync -----------------------------
EXTENDS Naturals

(* One Arena game, a page that stays open and an answer reply that may be
   delayed across a restart. A view is <<committed change, wire version>>.
   The change number is a witness for the actual contents, invisible to the
   page. No undo or gap in the log. A feed notification and its successful
   GET are one Refresh, with no intervening writes. *)

CONSTANTS Restarts, Changes
Stride == Changes + 1
VARIABLES boot, tick, commit, held, reply, refreshed, latest
vars == <<boot, tick, commit, held, reply, refreshed, latest>>

Version(guard) == IF guard THEN boot * Stride + tick ELSE tick
View(guard) == <<commit, Version(guard)>>

Init ==
    /\ boot = 0 /\ tick = 0 /\ commit = 0
    /\ held = <<0, 0>> /\ reply = <<>>
    /\ refreshed = TRUE /\ latest = 0

Change ==
    /\ tick < Changes
    /\ tick' = tick + 1 /\ commit' = commit + 1
    /\ refreshed' = FALSE
    /\ UNCHANGED <<boot, held, reply, latest>>

Restart ==
    /\ boot < Restarts
    /\ boot' = boot + 1 /\ tick' = 0
    /\ refreshed' = FALSE
    /\ UNCHANGED <<commit, held, reply, latest>>

(* is_news skips equal versions. GameState::apply takes the view when
   the version is at least the one held. *)
Refresh(guard) ==
    /\ held' = IF Version(guard) > held[2] THEN View(guard) ELSE held
    /\ refreshed' = TRUE
    /\ latest' = IF held'[1] > latest THEN held'[1] ELSE latest
    /\ UNCHANGED <<boot, tick, commit, reply>>

Delay(guard) ==
    /\ reply = <<>> /\ tick > 0
    /\ reply' = View(guard)
    /\ UNCHANGED <<boot, tick, commit, held, refreshed, latest>>

(* sent delivers the answer reply directly, even at an equal version. *)
Deliver ==
    /\ reply # <<>>
    /\ held' = IF reply[2] >= held[2] THEN reply ELSE held
    /\ reply' = <<>> /\ refreshed' = FALSE
    /\ latest' = IF held'[1] > latest THEN held'[1] ELSE latest
    /\ UNCHANGED <<boot, tick, commit>>

Step(guard) == Change \/ Restart \/ Refresh(guard) \/ Delay(guard) \/ Deliver
Next == Step(TRUE)
LegacyNext == Step(FALSE)

Views == (0..((Restarts + 1) * Changes)) \X (0..(Restarts * Stride + Changes))
TypeOK ==
    /\ boot \in 0..Restarts /\ tick \in 0..Changes
    /\ commit \in 0..((Restarts + 1) * Changes)
    /\ held \in Views /\ reply \in Views \cup {<<>>}
    /\ refreshed \in BOOLEAN /\ latest \in 0..commit
CurrentView == refreshed => held[1] = commit
NoRollback == held[1] = latest
============================================================================
