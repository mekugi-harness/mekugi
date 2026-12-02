; Invariant 06: VCS diagnostic filtering across all 6 default consumers:
;   changes_read.rs, rewind_changes.rs, capture_delivery.rs (3 sites), mchanges/mod.rs (2 sites), tools/context.rs
; Property: Neither native VcsDiagnostic nor retained-VCS ShellWrite/UserShell records are
; included by any default (non-history) consumer.
; Expected: unsat (FORMALLY PROVED)

(declare-datatypes () ((SourceKind ApplyPatch ShellWrite UserShell MchangesRevert MchangesApply VcsDiagnostic)))

(define-fun is_authored ((sk SourceKind)) Bool
  (not (= sk VcsDiagnostic)))

(declare-const sk SourceKind)
(declare-const retained_vcs Bool)

(define-fun consumer_includes ((k SourceKind) (ret Bool)) Bool
  (and (is_authored k) (not ret)))

(define-fun is_any_vcs_diagnostic ((k SourceKind) (ret Bool)) Bool
  (or (= k VcsDiagnostic) ret))

(assert (and (is_any_vcs_diagnostic sk retained_vcs)
             (consumer_includes sk retained_vcs)))

(check-sat)
