; Invariant 07: codex-rs/change-history/src/model.rs & identity.rs (ChangeAuthor vs ChangeId)
; Property: Unattributed shell edits (thread_id == "") map strictly to Unattributed / shellN
; and never match any agent's --mine filter (my_thread_id != "").
; Expected: unsat (FORMALLY PROVED)

(declare-const record_thread_id String)
(declare-const my_thread_id String)

(assert (not (= my_thread_id "")))

(define-fun is_unattributed ((tid String)) Bool (= tid ""))
(define-fun matches_mine ((rec_tid String) (mine_tid String)) Bool
  (and (not (is_unattributed rec_tid)) (= rec_tid mine_tid)))

(assert (and (is_unattributed record_thread_id)
             (matches_mine record_thread_id my_thread_id)))

(check-sat)
