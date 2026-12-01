; Invariant 05: codex-rs/change-history/src/model.rs (classify_change_scope lines 72-95)
; Property: A path whose canonicalized target lies OUTSIDE canonical(workspace_root)
; (e.g. symlink /ws/link -> /etc/passwd or lexical traversal /ws/../etc/passwd)
; must NEVER be classified as ChangeScope::Workspace.
; Model encodes the exact pre-fix condition on line 85:
;   if norm_path.starts_with(&norm_ws) || abs_path.starts_with(workspace_root)
; Expected: sat (COUNTEREXAMPLE FOUND)

(declare-const in_session_tmp Bool)
(declare-const norm_starts_with_norm_ws Bool)
(declare-const raw_abs_starts_with_ws Bool)
(declare-const canonical_resolved Bool)

(define-fun classified_as_workspace () Bool
  (and (not in_session_tmp)
       (or norm_starts_with_norm_ws raw_abs_starts_with_ws)))

(assert (not in_session_tmp))
(assert canonical_resolved)
(assert (not norm_starts_with_norm_ws))
(assert classified_as_workspace)

(check-sat)
(get-model)
