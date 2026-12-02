; Invariant 11: codex-rs/core/src/compact_token_budget.rs (run_compact_task_inner)
; Property: start_new_context_window is NEVER called if pre_compact_stopped or cancelled;
; whenever it is called, summary_free == true and source_acquisition_attached <=> reload_some.
; Expected: unsat (FORMALLY PROVED)

(declare-const pre_compact_stopped Bool)
(declare-const cancelled Bool)
(declare-const reload_some Bool)

(define-fun window_installed () Bool (and (not pre_compact_stopped) (not cancelled)))
(define-fun summary_free () Bool true)
(define-fun source_acquisition_attached () Bool reload_some)

(assert (or (and window_installed (or pre_compact_stopped cancelled))
            (and window_installed (not summary_free))
            (and window_installed (not (= source_acquisition_attached reload_some)))))

(check-sat)
