; Invariant 13: codex-rs/core/src/tools/handlers/unified_exec/shell_edit_stream.rs (ThrottledPatchEmitter::emit)
; Property: (1) Never emits an empty changes map when last_sent_at is None;
;           (2) When complete == true and a previous incomplete preview was sent,
;               needs_complete_signal bypasses both !dirty and throttle interval (if call_id is present).
; Expected: unsat (FORMALLY PROVED)

(declare-const dirty Bool)
(declare-const complete Bool)
(declare-const has_sent Bool)
(declare-const last_sent_complete Bool)
(declare-const force Bool)
(declare-const within_throttle Bool)
(declare-const has_call_id Bool)
(declare-const changes_empty Bool)

(define-fun needs_complete_signal () Bool
  (and complete has_sent (not last_sent_complete)))

(define-fun emitted () Bool
  (and (or dirty needs_complete_signal)
       (not (and (not force) (not needs_complete_signal) has_sent within_throttle))
       has_call_id
       (not (and changes_empty (not has_sent)))))

(assert (or (and emitted changes_empty (not has_sent))
            (and needs_complete_signal has_call_id (not emitted))))

(check-sat)
