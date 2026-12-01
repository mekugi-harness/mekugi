; Invariant 09: codex-rs/utils/output-truncation/src/lib.rs (annotate_marker_with_spill + with_serialization_allowance)
; Property: Truncating text with TruncationPolicy::Bytes(B) and spill_dir = Some(dir)
; produces output of length <= with_serialization_allowance(Bytes(B)) = floor(1.2 * B)
; so that downstream history truncation never double-truncates and strips the spill ID.
; Model: plan_byte_truncation retains B bytes + base marker (>= 25 bytes),
; and annotate_marker_with_spill appends ' (id: <16-hex>)' (+23 bytes) without reserving budget.
; Expected: sat (COUNTEREXAMPLE FOUND for small byte budgets B, e.g. B <= 239)

(declare-const B Int)
(declare-const base_marker_bytes Int)
(declare-const spill_suffix_bytes Int)

(assert (>= B 1))
(assert (= base_marker_bytes 25))
(assert (= spill_suffix_bytes 23))

(define-fun output_len () Int (+ B base_marker_bytes spill_suffix_bytes))
(define-fun history_budget () Int (div (* 6 B) 5))

(assert (> output_len history_budget))

(check-sat)
(get-model)
