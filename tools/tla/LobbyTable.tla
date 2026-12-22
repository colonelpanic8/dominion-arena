--------------------------- MODULE LobbyTable ----------------------------
EXTENDS Naturals

(* A host who stays and a second person who can seat an agent. readyAt
   remembers the size when the host marked ready. Begin abstracts the
   final vote and any other seats. Leaving changes only the next roster. *)

VARIABLES present, agent, size, readyAt, setup, game, hub
vars == <<present, agent, size, readyAt, setup, game, hub>>
Editable == setup = "idle" /\ ~game

Init ==
    /\ present = TRUE /\ agent = FALSE
    /\ size = 2 /\ readyAt = 0
    /\ setup = "idle" /\ game = FALSE /\ hub = "none"

Ready ==
    /\ Editable /\ readyAt = 0 /\ ~agent
    /\ readyAt' = size
    /\ UNCHANGED <<present, agent, size, setup, game, hub>>

Resize(reset) ==
    /\ Editable /\ size = 2
    /\ size' = 3
    /\ readyAt' = IF reset THEN 0 ELSE readyAt
    /\ UNCHANGED <<present, agent, setup, game, hub>>

SeatAgent ==
    /\ Editable /\ present /\ ~agent
    /\ agent' = TRUE
    /\ UNCHANGED <<present, size, readyAt, setup, game, hub>>

(* The host can also remove a player directly or via a seat edit. *)
Leave(removed, clear) ==
    /\ present /\ (removed => Editable)
    /\ present' = FALSE
    /\ agent' = IF clear \/ (~removed /\ Editable) THEN FALSE ELSE agent
    /\ readyAt' = 0
    /\ UNCHANGED <<size, setup, game, hub>>

Join ==
    /\ ~present /\ Editable
    /\ present' = TRUE
    /\ UNCHANGED <<agent, size, readyAt, setup, game, hub>>

Begin ==
    /\ Editable /\ agent
    /\ setup' = "starting"
    /\ UNCHANGED <<present, agent, size, readyAt, game, hub>>

Abort ==
    /\ setup = "starting"
    /\ setup' = "idle" /\ readyAt' = 0
    /\ UNCHANGED <<present, agent, size, game, hub>>

Host ==
    /\ setup = "starting"
    /\ setup' = "hosted" /\ hub' = "running"
    /\ UNCHANGED <<present, agent, size, readyAt, game>>

(* The hub makes the game visible before the lobby acquires its lock. *)
Publish(recheck) ==
    /\ setup = "hosted"
    /\ game' = (~recheck \/ hub = "running")
    /\ setup' = "idle" /\ readyAt' = 0
    /\ UNCHANGED <<present, agent, size, hub>>

End ==
    /\ hub = "running"
    /\ hub' = "ended"
    /\ UNCHANGED <<present, agent, size, readyAt, setup, game>>

Notify ==
    /\ hub = "ended"
    /\ hub' = "notified"
    /\ game' = FALSE
    /\ UNCHANGED <<present, agent, size, readyAt, setup>>

(* An unfinished, idle game is archived without an end callback. *)
Expire(release) ==
    /\ hub = "running" /\ game
    /\ hub' = "expired" /\ game' = ~release
    /\ UNCHANGED <<present, agent, size, readyAt, setup>>

Step(recheck) ==
    \/ Ready \/ Resize(recheck)
    \/ SeatAgent \/ Leave(FALSE, recheck) \/ Leave(TRUE, recheck) \/ Join
    \/ Begin \/ Abort \/ Host \/ Publish(recheck) \/ End \/ Notify \/ Expire(recheck)

Next == Step(TRUE)
LegacyNext == Step(FALSE)

TypeOK ==
    /\ {present, agent, game} \subseteq BOOLEAN
    /\ size \in {2, 3} /\ readyAt \in {0, 2, 3}
    /\ setup \in {"idle", "starting", "hosted"}
    /\ hub \in {"none", "running", "ended", "notified", "expired"}

SponsorPresent == agent => present
ReadyRoster == readyAt = 0 \/ readyAt = size
NoStuckTable == hub = "notified" => ~game
NoExpiredLock == hub = "expired" => ~game
Attached == hub = "running" => (game \/ setup = "hosted")

(* Setup returns and end callbacks are eventually delivered. *)
Spec == Init /\ [][Next]_vars /\ WF_vars(Publish(TRUE)) /\ WF_vars(Notify)
ReleasesTable == (hub = "ended") ~> (~game /\ setup # "hosted")
============================================================================
