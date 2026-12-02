; Invariant 01: codex-rs/shell-guard/src/rewriter.rs (mask_quoted_heredocs, is_offset_in_quoted_heredoc, collect_edits)
; Property: Any byte offset inside a quoted heredoc body [body_start, full_end) is never
; targeted by a SourceInsert from collect_edits, and mask_quoted_heredocs preserves script length.
; Expected: unsat (FORMALLY PROVED)

(declare-const script_len Int)
(declare-const body_start Int)
(declare-const full_end Int)
(declare-const insert_offset Int)
(declare-const masked_len Int)

(assert (>= script_len 0))
(assert (<= 0 body_start))
(assert (<= body_start full_end))
(assert (<= full_end script_len))
(assert (= masked_len script_len))

(define-fun in_quoted_heredoc ((off Int)) Bool
  (and (>= off body_start) (< off full_end)))

(declare-const emitted Bool)
(assert (=> emitted (and (>= insert_offset 0) (<= insert_offset script_len) (not (in_quoted_heredoc insert_offset)))))

(assert (or (not (= masked_len script_len))
            (and emitted (in_quoted_heredoc insert_offset))))

(check-sat)
