# Mekugi Implicit Invariants: Formal Verification Report

**Date**: 2026-12-02  
**Solver**: Z3 5.4.1 (64-bit SMT-LIB2)  
**Suite Runner**: `formal/invariants/run_all.sh`  
**Baseline Commit**: `bbdaeca10b` (`origin/main`)

## Summary

We audited Mekugi's five core subsystems for implicit invariants — safety, confinement, attribution, budget, and cross-client parity assumptions relied upon by callers but not enforced by the type system alone — and encoded **18 invariants** as executable Z3 SMT-LIB2 proofs under `formal/invariants/`.

- **13 invariants proved at the SMT model level (`unsat`)** under their stated model assumptions. *(Scope note: these SMT-LIB2 scripts are manually authored abstractions of the production logic, not automatically extracted from Rust/Go/TypeScript source; `unsat` establishes soundness of the abstract model, whereas the 5 `sat` counterexamples were independently reproduced against the live implementations.)*
- **5 counterexamples discovered (`sat`)** and **100% empirically reproduced** against live Rust, Go, and TypeScript code.
- **3 confirmed production bugs fixed + regression-tested** in this branch:
  1. `codex-rs/shell-guard/src/classifier/wrapper.rs`: GNU `env` bundled short-flag bypass (`env -vu PATH git push`, `env -vC /tmp /usr/bin/git push`, `env -va custom /usr/bin/git push`).
  2. `codex-rs/change-history/src/model.rs`: `classify_change_scope` workspace confinement escape via lexical `..` traversal (`/ws/../outside/file`) or escaping symlinks (`/ws/link -> /outside/file`).
  3. `mekugi-tui/backends/codex/binding/conversation_questions.go`: `QuestionReplies` parity divergence with WebUI `readQuestionReplies` on empty `[]` arrays and whitespace-only `other` answers.
- **2 boundary counterexamples documented with live witness tests**:
  1. `codex-rs/shell-guard/src/rewriter.rs`: AST-wide `|=` propagation of `bare_skill_exec_clears_env` suppresses `with_skill_read_path` for sibling bare `skills-mgr` commands.
  2. `codex-rs/utils/output-truncation/src/lib.rs`: `annotate_marker_with_spill` appends 23 bytes (` (id: <16-hex>)`) without reserving from `Bytes(B)`, exceeding `with_serialization_allowance(Bytes(B)) = floor(1.2 * B)` for small budgets (`B <= 239`).

## Current proof inventory

The current suite has 17 checks. Proofs 06 and 13 covered the retired
shell capture classifier and preview.

| # | Proof File | Subsystem & Location | Z3 Result | Status |
|---|---|---|---|---|
| 01 | `01_shell_guard_heredoc_mask_offsets.smt2` | `codex-rs/shell-guard/src/rewriter.rs` | `unsat` | **PROVED** — quoted heredoc offsets never modified; mask preserves byte length |
| 02 | `02_shell_guard_env_bundled_flags_bypass.smt2` | `codex-rs/shell-guard/src/classifier/wrapper.rs` | `sat` | **COUNTEREXAMPLE → FIXED + TESTED** (`env -vu PATH git push`, `-vC`, `-va`) |
| 03 | `03_shell_guard_skill_exec_clears_env_scope.smt2` | `codex-rs/shell-guard/src/rewriter.rs` | `sat` | **COUNTEREXAMPLE → WITNESS TESTED** (`bare_skill_exec_clears_env` global `|=`) |
| 04 | `04_shell_guard_secret_redaction.smt2` | `codex-rs/shell-guard/src/secret.rs` | `unsat` | **PROVED** — `Debug` constant non-interference & `Drop` zeroize |
| 05 | `05_change_history_scope_confinement.smt2` | `codex-rs/change-history/src/model.rs` | `sat` | **COUNTEREXAMPLE → FIXED + TESTED** (`..` & symlink escape classified as `Workspace`) |
| 07 | `07_change_history_attribution_separation.smt2` | `codex-rs/change-history/src/{model,identity}.rs` | `unsat` | **PROVED** — `shellN` (`Unattributed`) never matches agent `--mine` |
| 08 | `08_change_history_rewind_monotonicity.smt2` | `codex-rs/change-history/src/ops.rs`, `rewind_changes.rs` | `unsat` | **PROVED** — rewind excludes pre-boundary/binary-only records and rejects symlinks/drift before writing |
| 09 | `09_core_truncation_spill_budget_overrun.smt2` | `codex-rs/utils/output-truncation/src/lib.rs` | `sat` | **COUNTEREXAMPLE → WITNESS TESTED** (small `B <= 239` exceeds `1.2 * B` allowance) |
| 10 | `10_core_code_mode_clamp_budget.smt2` | `codex-rs/core/src/tools/code_mode/mod.rs` | `unsat` | **PROVED** — `clamp_code_mode_max_output_tokens` keeps `clamped + overhead <= history_budget` |
| 11 | `11_core_compact_token_budget_lifecycle.smt2` | `codex-rs/core/src/compact_token_budget.rs` | `unsat` | **PROVED** — summary-free reload never installs window on hook-stop or cancellation |
| 12 | `12_core_executed_tool_calls_eviction.smt2` | `codex-rs/core/src/tools/executed_tool_calls.rs` | `unsat` | **PROVED** — `register_cell` never evicts active/referenced cells or exceeds `MAX_PENDING_EXECUTED_TOOL_CALLS` |
| 14 | `14_core_blocking_choice_one_based.smt2` | `codex-rs/protocol/src/request_user_input.rs` | `unsat` | **PROVED** — `is_valid_for` enforces strict 3-way partition and `1 <= choice <= options.len()` |
| 15 | `15_app_server_attachment_confinement.smt2` | `codex-rs/app-server/src/http_resources.rs` | `unsat` | **PROVED** — `open_confined_unix` rejects `..`/`/` and enforces `O_NOFOLLOW` + `O_NONBLOCK` |
| 16 | `16_app_server_changes_read_page_budget.smt2` | `codex-rs/app-server/src/request_processors/thread_processor/changes_read.rs` | `unsat` | **PROVED** — `read_capture_page` enforces `limit ∈ [1, 100]`, `<= 4 MiB`, and `origin.paths` coverage |
| 17 | `17_tui_webui_question_reply_parity.smt2` | `conversation_questions.go` vs `questions.ts` | `sat` | **COUNTEREXAMPLE → FIXED + TESTED** (TUI accepted `[]` and whitespace-only `other`) |
| 18 | `18_webui_draft_attachment_caret_confinement.smt2` | `mekugi-webui/app/src/lib/draft-editor.ts` | `unsat` | **PROVED** — `renderDraft` emits disjoint spans and `readDraft::point` keeps caret outside atomic tokens |
| 19 | [Exec lifecycle](../../formal/invariants/19_exec_approval_lifecycle.smt2) | `unified_exec` | `unsat` | **PROVED** under the bounds below |

### Exec approval and completion (19)

The model tracks one ordinary command by turn and call ID. It counts
native command completions and checks for a competing app-server reply.
Each writer has one chance to publish. At most one result can appear in
any prefix. Exactly one core result is due after the writers drain for
an uninterrupted denial, an admitted launch failure or a managed command
that reaches terminal delivery. Interrupting a pending prompt can yield
zero core results. The model assumes that handoffs and repeated waits
publish no command completion.

The model checks whether a queued stdin operation remains eligible after
approval. The terminal ID can be reused during that wait. Cancellation of
either the call or the turn can also invalidate the operation. After a
successful graceful stop reply, cleanup awaits both exit and output
closure for up to five seconds.

Other checks cover one approval alongside other timeout holders and one
output collection iteration. Local exit makes the code readable.
[The driver test](../../codex-rs/utils/pty/src/tests.rs) permits exit 17,
then tail bytes, then closure. The collector remembers
closure across subscriptions and drains again before returning, including
on a deadline. No guarantee covers bytes arriving after a bounded drain.

The query checks safety in these hand-written transitions. It assumes
cleanup workers finish when checking for stale ownership. It cannot prove
that a remote process dies during a transport failure or that the Rust
implementation follows the model.

## Detailed Counterexamples & Empirical Reproduction

### 1. Invariant 02 — `shell-guard` GNU `env` Bundled Short-Flag Bypass (FIXED)

- **Z3 Witness**: `has_v_flag = true, has_u_flag = true, operand_is_PATH = true, has_i_flag = false`.
- **Concrete Input**: `env -vu PATH git push` (also `env -vuPATH git push`, `env -vC /tmp /usr/bin/git push`, `env -va custom /usr/bin/git push`).
- **Empirical Reproduction**: Running `env -vu PATH sh -c 'echo "PATH=$PATH"'` on Linux unsets `PATH` and executes `sh` via default system `PATH`. Pre-fix `wrapper.rs` only matched exact `"-u"`, `"-uPATH"`, and `operands.contains(&arg)`, so `-vu` left `env_cleared_path = false` and `takes_operand = false`, misidentifying `PATH` as the command word and leaving `git push` unrewritten.
- **Fix & Regression Test**: Updated `codex-rs/shell-guard/src/classifier/wrapper.rs` to scan bundled short options on `env` (`-i`, `-S`, `-a`, `-C`, `-u`) and added `rewrites_env_bundled_short_flags_unsetting_path_or_taking_operands` in `codex-rs/shell-guard/src/rewriter_tests.rs`.

### 2. Invariant 03 — `shell-guard` Global `bare_skill_exec_clears_env` Scope Leakage (WITNESS TESTED)

- **Z3 Witness**: `cmd1_is_exec_c_bare_skill = true, cmd2_is_bare_skill_needing_shim = true, receipt_present = true`.
- **Concrete Input**: `if false; then exec -c skills-mgr get one; fi; skills-mgr get two`.
- **Observed vs. Expected**: `collect_edits` ORs `bare_skill_exec_clears_env` across the entire AST, causing `rewrite_script` to skip `with_skill_read_path` for the entire script even when `skills-mgr get two` relies on the `PATH` shim.
- **Empirical Witness Test**: `witness_bare_skill_exec_clears_env_suppresses_sibling_skill_read_path` in `codex-rs/shell-guard/src/rewriter_tests.rs`.

### 3. Invariant 05 — `change-history` `classify_change_scope` Confinement Escape (FIXED)

- **Z3 Witness**: `in_session_tmp = false, canonical_resolved = true, norm_starts_with_norm_ws = false, raw_abs_starts_with_ws = true`.
- **Concrete Input**: `/workspace/../outside/secret.txt` or symlink `/workspace/escape_link -> /outside/secret.txt`.
- **Observed vs. Expected**: Pre-fix line 85 checked `norm_path.starts_with(&norm_ws) || abs_path.starts_with(workspace_root)`, classifying escaping symlinks and `..` traversals as `ChangeScope::Workspace` instead of `External`/`Ephemeral`.
- **Fix & Regression Test**: Updated `codex-rs/change-history/src/model.rs` (`canonical_or_lexical` + `lexical_normalize`) so lexical fallback never overrides a canonicalized path and normalizes `..` before prefix checks; added `classify_change_scope_rejects_parent_dir_traversal_and_escaping_symlink` in `codex-rs/change-history/src/store_tests.rs`.

### 4. Invariant 09 — `output-truncation` Spill-ID Budget Overrun for Small Byte Budgets (WITNESS TESTED)

- **Z3 Witness**: `B = 4` (any `B <= 239` where `B + 25 + 23 > floor(1.2 * B)`).
- **Concrete Input**: `truncate_text_with_spill(&"A".repeat(2000), TruncationPolicy::Bytes(100), Some(&spill_dir))`.
- **Observed vs. Expected**: `annotate_marker_with_spill` appends 23 bytes (` (id: <16-hex>)`) after `plan_byte_truncation` already retained 100 bytes + marker, exceeding `with_serialization_allowance(Bytes(100)) = 120` bytes so downstream history truncation would double-truncate.
- **Empirical Witness Test**: `witness_small_byte_budget_spill_exceeds_serialization_allowance` in `codex-rs/utils/output-truncation/src/truncate_tests.rs`.

### 5. Invariant 17 — TUI vs. WebUI `QuestionReplies` Validation Parity (FIXED)

- **Z3 Witness**: `arr_len = 0` (`<question_answers>[]</question_answers>`) or `other_non_empty = true, other_trimmed_non_empty = false` (`<question_answers>[{"id":"q1","other":"   "}]</question_answers>`).
- **Observed vs. Expected**: WebUI `readQuestionReplies` returned `undefined` for both inputs, whereas Go TUI `binding.QuestionReplies` returned non-nil `[]QuestionAnswer{}` and accepted whitespace-only `other`.
- **Fix & Regression Test**: Updated `mekugi-tui/backends/codex/binding/conversation_questions.go` to reject empty arrays and whitespace-only `other` values, and added `TestQuestionRepliesRejectsEmptyAndWhitespaceOther` in `mekugi-tui/backends/codex/binding/conversation_questions_test.go`.

## Verification Commands

```bash
./formal/invariants/run_all.sh
just docs-check
(cd mekugi-tui && go test ./backends/codex/binding)
CARGO_TARGET_DIR=/home/yusing/projects/mekugi/codex-rs/target \
  cargo test --manifest-path codex-rs/Cargo.toml \
  -p codex-shell-guard -p codex-change-history -p codex-utils-output-truncation
```
