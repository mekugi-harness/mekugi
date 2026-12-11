# Controlled comparisons

The former in-repository benchmark harness has been superseded by
[codex-setup-ab](https://github.com/yusing/codex-setup-ab). Use that repository
for setup, execution, grading, and reporting of controlled Codex comparisons.

Mekugi retains its runtime capture metrics contract in the native runtime; the
comparison runner and its methodology are owned by codex-setup-ab.

## General-purpose agent evaluation

Use the [Harbor integration](../benchmarks/harbor/README.md) for Terminal-Bench 4.1.
It runs pinned Mekugi and stock Codex against the same official tasks and
verifiers, and retains native trajectories and API-equivalent usage estimates.
