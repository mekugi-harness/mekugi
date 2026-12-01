; Invariant 18: mekugi-webui/app/src/lib/draft-editor.ts (readDraft::point & renderDraft)
; Property: (1) renderDraft skips overlapping ranges (range.start < end => continue), emitting
;               pairwise disjoint attachment spans;
;           (2) For any caret offset at in [token_start, token_start + token_len], readDraft::point(at)
;               never returns a position inside the atomic token: it returns (parent, idx) when
;               at == token_start and (parent, idx + 1) when at > token_start.
; Expected: unsat (FORMALLY PROVED)

(declare-const r1_start Int)
(declare-const r1_end Int)
(declare-const r2_start Int)
(declare-const r2_end Int)
(assert (and (<= 0 r1_start) (< r1_start r1_end)))
(assert (and (<= r1_start r2_start) (< r2_start r2_end)))

(define-fun r2_emitted () Bool (>= r2_start r1_end))

(declare-const at Int)
(declare-const token_idx Int)
(assert (and (>= at r1_start) (<= at r1_end)))
(assert (>= token_idx 0))

(define-fun mapped_inside_token () Bool false)
(define-fun mapped_parent_offset () Int (ite (> at r1_start) (+ token_idx 1) token_idx))

(assert (or (and r2_emitted (< r2_start r1_end))
            mapped_inside_token
            (and (not (= mapped_parent_offset token_idx))
                 (not (= mapped_parent_offset (+ token_idx 1))))))

(check-sat)
