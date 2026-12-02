#!/usr/bin/env bash
set -euo pipefail

Z3_BIN="${Z3_BIN:-$(command -v z3 || echo /home/linuxbrew/.linuxbrew/bin/z3)}"
if [[ ! -x "$Z3_BIN" ]]; then
  echo "ERROR: z3 binary not found at $Z3_BIN" >&2
  exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

declare -A EXPECTED=(
  ["01_shell_guard_heredoc_mask_offsets.smt2"]="unsat"
  ["02_shell_guard_env_bundled_flags_bypass.smt2"]="sat"
  ["03_shell_guard_skill_exec_clears_env_scope.smt2"]="sat"
  ["04_shell_guard_secret_redaction.smt2"]="unsat"
  ["05_change_history_scope_confinement.smt2"]="sat"
  ["06_change_history_vcs_diagnostic_filtering.smt2"]="unsat"
  ["07_change_history_attribution_separation.smt2"]="unsat"
  ["08_change_history_rewind_monotonicity.smt2"]="unsat"
  ["09_core_truncation_spill_budget_overrun.smt2"]="sat"
  ["10_core_code_mode_clamp_budget.smt2"]="unsat"
  ["11_core_compact_token_budget_lifecycle.smt2"]="unsat"
  ["12_core_executed_tool_calls_eviction.smt2"]="unsat"
  ["13_core_live_diff_bounds.smt2"]="unsat"
  ["14_core_blocking_choice_one_based.smt2"]="unsat"
  ["15_app_server_attachment_confinement.smt2"]="unsat"
  ["16_app_server_changes_read_page_budget.smt2"]="unsat"
  ["17_tui_webui_question_reply_parity.smt2"]="sat"
  ["18_webui_draft_attachment_caret_confinement.smt2"]="unsat"
)

proved=0
counterexamples=0
failures=0

echo "Running Mekugi formal invariant suite with $("$Z3_BIN" --version)..."
echo

for file in $(ls "$SCRIPT_DIR"/*.smt2 | sort); do
  base="$(basename "$file")"
  want="${EXPECTED[$base]:-}"
  if [[ -z "$want" ]]; then
    echo "FAIL  $base: missing expected outcome in run_all.sh" >&2
    failures=$((failures + 1))
    continue
  fi
  out="$("$Z3_BIN" "$file")"
  got="$(echo "$out" | head -n 1 | tr -d '\r')"
  if [[ "$got" != "$want" ]]; then
    echo "FAIL  $base: expected $want, got $got" >&2
    echo "$out" >&2
    failures=$((failures + 1))
  else
    if [[ "$got" == "unsat" ]]; then
      printf "PASS  %-52s [unsat -> PROVED]\n" "$base"
      proved=$((proved + 1))
    else
      printf "PASS  %-52s [sat   -> COUNTEREXAMPLE]\n" "$base"
      counterexamples=$((counterexamples + 1))
    fi
  fi
done

echo
echo "Summary: $((proved + counterexamples)) total | $proved proved (unsat) | $counterexamples counterexamples (sat) | $failures failed"
if [[ $failures -ne 0 ]]; then
  exit 1
fi
