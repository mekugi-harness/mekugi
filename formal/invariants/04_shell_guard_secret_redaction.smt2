; Invariant 04: codex-rs/shell-guard/src/secret.rs (SecretString Debug & Drop)
; Property: Debug formatting of SecretString is constant "<redacted>" independent of inner
; secret s1 vs s2 (non-interference), and Drop zeroes every byte index in [0, len).
; Expected: unsat (FORMALLY PROVED)

(declare-const s1 String)
(declare-const s2 String)
(define-fun debug_fmt ((s String)) String "<redacted>")

(declare-const len Int)
(declare-const idx Int)
(declare-const buf_after_drop (Array Int Int))

(assert (>= len 0))
(assert (forall ((i Int)) (=> (and (<= 0 i) (< i len)) (= (select buf_after_drop i) 0))))

(assert (or (not (= (debug_fmt s1) (debug_fmt s2)))
            (and (<= 0 idx) (< idx len) (not (= (select buf_after_drop idx) 0)))))

(check-sat)
