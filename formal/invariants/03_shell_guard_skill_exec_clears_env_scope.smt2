; Invariant 03: codex-rs/shell-guard/src/rewriter.rs (lines 125-131, 392, 417)
; Property: Suppressing with_skill_read_path (via bare_skill_exec_clears_env) should only
; happen when no other bare skills-mgr command in the script relies on the PATH shim.
; Model encodes collect_edits ORing bare_skill_exec_clears_env across two commands cmd1, cmd2.
; Expected: sat (COUNTEREXAMPLE FOUND: cmd1 is exec -c skills-mgr, cmd2 is bare skills-mgr get)

(declare-const cmd1_is_exec_c_bare_skill Bool)
(declare-const cmd2_is_bare_skill_needing_shim Bool)
(declare-const receipt_present Bool)

(define-fun bare_skill_exec_clears_env () Bool cmd1_is_exec_c_bare_skill)
(define-fun with_skill_read_path_applied () Bool
  (and (not bare_skill_exec_clears_env) receipt_present))

(assert receipt_present)
(assert cmd2_is_bare_skill_needing_shim)
(assert (not with_skill_read_path_applied))

(check-sat)
(get-model)
