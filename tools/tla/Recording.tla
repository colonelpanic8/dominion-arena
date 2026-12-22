---------------------------- MODULE Recording -----------------------------
EXTENDS Naturals, Sequences

(* One symbol per batch of events. 0 is setup. 1 and 2 distinguish two
   histories of equal length. saved is the snapshot's committed history,
   prefix the count it says is on disk. written can advance beyond prefix
   after that snapshot. The next snapshot picks up the new count. *)

CONSTANTS MaxAnswers, RetryLimit
VARIABLES saved, prefix, written, pending, file, flushing, failures

Take(s, n) == SubSeq(s, 1, n)
Rest(s, n) == SubSeq(s, n + 1, Len(s))
Recording == failures < RetryLimit

Init ==
    /\ saved = <<0>> /\ prefix = 0
    /\ written = 0 /\ pending = saved /\ file = <<>>
    /\ flushing = TRUE /\ failures = 0

(* A failed snapshot is a stutter. Only a successful save changes the
   table. A rewind rebuilds all the events, including setup. *)
Answer(a) ==
    /\ ~flushing /\ Len(saved) <= MaxAnswers
    /\ saved' = Append(saved, a) /\ prefix' = written
    /\ pending' = IF Recording THEN Append(pending, a) ELSE <<>>
    /\ flushing' = Recording
    /\ UNCHANGED <<written, file, failures>>

Rewind(n) ==
    /\ ~flushing /\ n < Len(saved)
    /\ saved' = Take(saved, n) /\ prefix' = 0 /\ written' = 0
    /\ pending' = IF Recording THEN saved' ELSE <<>>
    /\ flushing' = Recording
    /\ UNCHANGED <<file, failures>>

(* A write truncates any extra tail before appending. With written = 0
   this represents replacing the entire file by rename. *)
Flush ==
    /\ flushing
    /\ file' = Take(file, written) \o pending
    /\ written' = written + Len(pending) /\ pending' = <<>>
    /\ flushing' = FALSE /\ failures' = 0
    /\ UNCHANGED <<saved, prefix>>

Fail ==
    /\ flushing
    /\ flushing' = FALSE /\ failures' = failures + 1
    /\ IF failures' = RetryLimit
          THEN (* A stopped recorder sets aside its file. *)
               /\ file' = <<>> /\ written' = 0 /\ prefix' = 0 /\ pending' = <<>>
          ELSE /\ UNCHANGED <<written, prefix, pending>>
               /\ IF written = 0
                     THEN file' \in {file, pending}
                     ELSE \E n \in 0..Len(pending) :
                              file' = Take(file, written) \o Take(pending, n)
    /\ UNCHANGED saved

(* A restart reconstructs the in-memory tail from the snapshot. A
   successful flush may have happened without a subsequent snapshot. *)
Restart ==
    /\ written' = prefix
    /\ pending' = IF Recording THEN Rest(saved, prefix) ELSE <<>>
    /\ failures' = IF Recording THEN 0 ELSE RetryLimit
    /\ flushing' = FALSE
    /\ UNCHANGED <<saved, prefix, file>>

Next ==
    \/ \E a \in {1, 2} : Answer(a)
    \/ \E n \in 1..MaxAnswers : Rewind(n)
    \/ Flush \/ Fail \/ Restart

TypeOK ==
    /\ saved \in Seq({0, 1, 2}) /\ Len(saved) \in 1..(MaxAnswers + 1)
    /\ pending \in Seq({0, 1, 2}) /\ file \in Seq({0, 1, 2})
    /\ prefix \in 0..written /\ written \in 0..Len(file)
    /\ failures \in 0..RetryLimit /\ flushing \in BOOLEAN

Recoverable == Recording => Take(file, prefix) = Take(saved, prefix)
SameHistory == Recording => Take(file, written) \o pending = saved
Stopped == ~Recording => (~flushing /\ pending = <<>> /\ file = <<>>)
============================================================================
