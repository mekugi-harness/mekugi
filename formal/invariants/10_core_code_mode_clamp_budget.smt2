; Invariant 10: codex-rs/core/src/tools/code_mode/mod.rs (clamp_code_mode_max_output_tokens)
; Property: Whenever history_token_budget >= overhead_tokens, the clamped body token limit
; satisfies effective_body_tokens + overhead_tokens <= history_token_budget for all
; requested_max_output_tokens >= 0.
; Expected: unsat (FORMALLY PROVED)

(declare-const history_token_budget Int)
(declare-const overhead_tokens Int)
(declare-const requested Int)

(assert (>= overhead_tokens 0))
(assert (>= history_token_budget overhead_tokens))
(assert (>= requested 0))

(define-fun max_body_tokens () Int (- history_token_budget overhead_tokens))
(define-fun clamped () Int (ite (> requested max_body_tokens) max_body_tokens requested))

(assert (> (+ clamped overhead_tokens) history_token_budget))

(check-sat)
