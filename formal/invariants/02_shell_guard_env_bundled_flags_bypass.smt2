; Invariant 02: codex-rs/shell-guard/src/classifier/wrapper.rs (command_word for env)
; Property: Any GNU env invocation with short flags where -u takes operand PATH (including
; bundled short flags like -vu PATH git push, or -vC /tmp /usr/bin/git push) must set
; env_cleared_path = true (for -u PATH) and resolve command_word to the actual executable index.
; Model encodes the exact pre-fix logic of wrapper.rs lines 119-155.
; Expected: sat (COUNTEREXAMPLE FOUND: bundled flag -vu with operand PATH)

(declare-const has_v_flag Bool)
(declare-const has_u_flag Bool)
(declare-const has_i_flag Bool)
(declare-const operand_is_PATH Bool)
(declare-const target_is_guarded Bool)

(define-fun arg_is_exact_u () Bool (and has_u_flag (not has_v_flag) (not has_i_flag)))

(define-fun gnu_env_unsets_path () Bool
  (or has_i_flag (and has_u_flag operand_is_PATH)))

(define-fun wrapper_sets_env_cleared_path () Bool
  (or has_i_flag (and arg_is_exact_u operand_is_PATH)))
(define-fun wrapper_takes_operand () Bool arg_is_exact_u)

(assert target_is_guarded)
(assert gnu_env_unsets_path)

(assert (or (not wrapper_sets_env_cleared_path)
            (and has_u_flag (not wrapper_takes_operand))))

(check-sat)
(get-model)
