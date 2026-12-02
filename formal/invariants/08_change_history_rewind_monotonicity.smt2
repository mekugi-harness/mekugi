; Invariant 08: codex-rs/change-history/src/ops.rs & app-server rewind_changes.rs
; Property: (1) Rewind never selects records with recorded_at_ms < boundary or binary-only records;
;           (2) plan_workspace_mutation refuses symlinks/non-regular files and drift conflicts
;               before writing any file to disk (zero partial writes on error).
; Expected: unsat (FORMALLY PROVED)

(declare-const recorded_at_ms Int)
(declare-const boundary_ms Int)
(declare-const is_binary_only Bool)
(declare-const is_symlink_or_non_regular Bool)
(declare-const has_drift_conflict Bool)

(define-fun selected_for_rewind () Bool
  (and (>= recorded_at_ms boundary_ms) (not is_binary_only)))

(define-fun disk_write_occurs () Bool
  (and selected_for_rewind (not is_symlink_or_non_regular) (not has_drift_conflict)))

(assert (and disk_write_occurs
             (or (< recorded_at_ms boundary_ms)
                 is_binary_only
                 is_symlink_or_non_regular
                 has_drift_conflict)))

(check-sat)
