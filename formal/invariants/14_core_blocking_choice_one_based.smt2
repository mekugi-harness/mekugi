; Invariant 14: codex-rs/protocol/src/request_user_input.rs (RequestUserInputAnswer::is_valid_for)
; Property: Valid answers form a strict mutually-exclusive 3-way partition:
;   Choice (1 <= choice <= num_options, other=None, skipped=false),
;   Other  (choice=None, other=Some, skipped=false, note=None),
;   Skipped(choice=None, other=None, skipped=true, note=None).
;   Choice 0 or > num_options is always invalid; images require !is_secret && other=Some.
; Expected: unsat (FORMALLY PROVED)

(declare-const id_matches Bool)
(declare-const has_choice Bool)
(declare-const choice_val Int)
(declare-const num_options Int)
(declare-const has_other Bool)
(declare-const skipped Bool)
(declare-const has_note Bool)
(declare-const has_images Bool)
(declare-const is_secret Bool)

(assert (>= num_options 0))

(define-fun selected_option_some () Bool
  (and has_choice (>= choice_val 1) (<= choice_val num_options)))

(define-fun is_valid_for () Bool
  (and id_matches
       (or (not has_images) (and (not is_secret) has_other))
       (or (and has_choice (not has_other) (not skipped) selected_option_some)
           (and (not has_choice) has_other (not skipped) (not has_note))
           (and (not has_choice) (not has_other) skipped (not has_note)))))

(assert (and is_valid_for
             (or (and has_choice (or (<= choice_val 0) (> choice_val num_options)))
                 (and has_choice has_other)
                 (and has_choice skipped)
                 (and has_other skipped)
                 (and (not has_choice) has_note)
                 (and has_images (or is_secret (not has_other))))))

(check-sat)
