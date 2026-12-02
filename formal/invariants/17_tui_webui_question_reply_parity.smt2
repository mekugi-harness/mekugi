; Invariant 17: mekugi-tui/backends/codex/binding/conversation_questions.go (QuestionReplies)
;               vs mekugi-webui/app/src/lib/questions.ts (readQuestionReplies)
; Property: TUI and WebUI must agree on whether a <question_answers> JSON array is valid.
; Model encodes exact pre-fix predicates of both implementations.
; Expected: sat (COUNTEREXAMPLE FOUND: empty array [], whitespace-only other, or non-qN ID)

(declare-const arr_len Int)
(declare-const id_non_empty Bool)
(declare-const id_matches_qN Bool)
(declare-const has_choice Bool)
(declare-const choice_pos Bool)
(declare-const other_non_empty Bool)
(declare-const other_trimmed_non_empty Bool)
(declare-const skipped Bool)
(declare-const has_note Bool)

(assert (>= arr_len 0))
(assert (=> id_matches_qN id_non_empty))
(assert (=> other_trimmed_non_empty other_non_empty))

(define-fun tui_elem_valid () Bool
  (and id_non_empty
       (ite has_choice
            (and choice_pos (not other_non_empty) (not skipped))
            (and (not has_note) (not (= other_non_empty skipped))))))
(define-fun tui_accepts () Bool
  (or (= arr_len 0) (and (> arr_len 0) tui_elem_valid)))

(define-fun webui_elem_valid () Bool
  (and id_matches_qN
       (ite has_choice
            (and choice_pos (not other_non_empty) (not skipped))
            (and (not has_note) (not (= other_trimmed_non_empty skipped))))))
(define-fun webui_accepts () Bool
  (and (> arr_len 0) webui_elem_valid))

(assert (not (= tui_accepts webui_accepts)))

(check-sat)
(get-model)
