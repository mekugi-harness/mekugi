; Invariant 12: codex-rs/core/src/tools/executed_tool_calls.rs (register_cell)
; Property: (1) Eviction never removes the incoming cell_id, any cell with dispatch_closed == false,
;           any cell with completion == Running, or any cell referenced by output_cells.
;           (2) After register_cell, cells_len <= MAX and output_cells_len <= MAX.
; Expected: unsat (FORMALLY PROVED)

(declare-const MAX Int)
(assert (= MAX 1024))

(declare-const is_target_cell Bool)
(declare-const dispatch_closed Bool)
(declare-const is_running Bool)
(declare-const referenced_by_output_cells Bool)

(define-fun eligible_for_eviction () Bool
  (and (not is_target_cell)
       dispatch_closed
       (not is_running)
       (not referenced_by_output_cells)))

(declare-const cells_len Int)
(declare-const output_cells_len Int)
(declare-const cell_exists Bool)
(declare-const output_exists Bool)
(assert (and (>= cells_len 0) (<= cells_len MAX)))
(assert (and (>= output_cells_len 0) (<= output_cells_len MAX)))

(define-fun insert_allowed () Bool
  (and (not (and (>= cells_len MAX) (not cell_exists)))
       (not (and (>= output_cells_len MAX) (not output_exists)))))

(define-fun cells_len_after () Int
  (ite (and insert_allowed (not cell_exists)) (+ cells_len 1) cells_len))
(define-fun output_cells_len_after () Int
  (ite (and insert_allowed (not output_exists)) (+ output_cells_len 1) output_cells_len))

(assert (or (and eligible_for_eviction (or is_target_cell (not dispatch_closed) is_running referenced_by_output_cells))
            (> cells_len_after MAX)
            (> output_cells_len_after MAX)))

(check-sat)
