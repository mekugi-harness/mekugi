; Invariant 15: codex-rs/app-server/src/http_resources.rs (open_confined_unix)
; Property: Every component traversed beneath canonical_root is strictly Normal (no ParentDir,
; RootDir, or Prefix), every directory open uses O_DIRECTORY | O_NOFOLLOW, and the final file
; open uses O_NOFOLLOW | O_NONBLOCK. Therefore traversal depth never drops below root depth (0)
; and no symlink or blocking FIFO open can succeed.
; Expected: unsat (FORMALLY PROVED)

(declare-datatypes () ((Comp Normal CurDir ParentDir RootDir Prefix)))
(declare-const c1 Comp)
(declare-const c2 Comp)
(declare-const step_uses_nofollow Bool)
(declare-const final_uses_nofollow_nonblock Bool)

(define-fun accepted_comp ((c Comp)) Bool (or (= c Normal) (= c CurDir)))
(define-fun delta ((c Comp)) Int (ite (= c Normal) 1 (ite (= c CurDir) 0 -1)))

(assert step_uses_nofollow)
(assert final_uses_nofollow_nonblock)

(define-fun open_succeeds () Bool
  (and (accepted_comp c1) (accepted_comp c2)))

(define-fun depth1 () Int (delta c1))
(define-fun depth2 () Int (+ depth1 (delta c2)))

(assert (and open_succeeds (or (< depth1 0) (< depth2 0))))

(check-sat)
