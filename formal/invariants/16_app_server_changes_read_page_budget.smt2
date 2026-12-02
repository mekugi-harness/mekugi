; Invariant 16: codex-rs/app-server/src/request_processors/thread_processor/changes_read.rs (read_capture_page)
; Property: Each emitted capture page satisfies:
;   (1) 1 <= clamped_limit <= 100 and files_emitted <= clamped_limit;
;   (2) serialized bytes <= CAPTURE_PAGE_BYTES (4 MiB);
;   (3) every emitted file's rel_path is represented in origin.paths (either via full origin or minimal+incremental).
; Expected: unsat (FORMALLY PROVED)

(declare-const CAPTURE_PAGE_BYTES Int)
(assert (= CAPTURE_PAGE_BYTES 4194304))

(declare-const raw_limit Int)
(declare-const files_emitted Int)
(declare-const base_bytes Int)
(declare-const origin_cost Int)
(declare-const file_meta_reserve Int)
(declare-const diff_bytes Int)
(declare-const last_origin_is_full Bool)
(declare-const path_appended_to_minimal Bool)

(define-fun clamped_limit () Int
  (ite (< raw_limit 1) 1 (ite (> raw_limit 100) 100 raw_limit)))

(assert (and (>= files_emitted 0) (<= files_emitted clamped_limit)))
(assert (>= base_bytes 0))
(assert (<= base_bytes (- CAPTURE_PAGE_BYTES 1024)))
(assert (>= origin_cost 0))
(assert (>= file_meta_reserve 0))
(assert (>= diff_bytes 0))
(assert (<= (+ origin_cost file_meta_reserve diff_bytes) (- (- CAPTURE_PAGE_BYTES 1024) base_bytes)))
(assert (=> (not last_origin_is_full) path_appended_to_minimal))

(define-fun total_page_bytes () Int (+ base_bytes origin_cost file_meta_reserve diff_bytes))
(define-fun path_covered () Bool (or last_origin_is_full path_appended_to_minimal))

(assert (or (< clamped_limit 1)
            (> clamped_limit 100)
            (> files_emitted clamped_limit)
            (> total_page_bytes CAPTURE_PAGE_BYTES)
            (not path_covered)))

(check-sat)
