import assert from "node:assert/strict";
import test from "node:test";
import { parseFigure } from "../../figure.ts";

const read = (data) =>
  parseFigure(
    JSON.stringify({
      version: 2,
      type: "pr",
      title: "Retry",
      repo: "orbit/client",
      number: 42,
      url: "https://example.org/42",
      state: "open",
      ...data,
    }),
  );
const zero = {
  total: 0,
  passed: 0,
  failed: 0,
  running: 0,
  pending: 0,
  cancelled: 0,
  blocked: 0,
  unknown: 0,
  skipped: 0,
};
test("replay preserves missing fields and epoch zero", () => {
  const { model } = read({});
  assert.equal(model.checks, "Checks unknown");
  assert.equal(model.review, undefined);
  assert.equal(model.observed, undefined);
  const empty = read({ checks: [], checkCounts: zero, observedAt: 0, unresolved: 0 }).model;
  assert.equal(empty.checks, "No checks reported");
  assert.equal(empty.observed, "1970-01-01 00:00:00 UTC");
  assert.equal(empty.unresolved, 0);
});
test("mixed checks preserve all states and use status precedence", () => {
  const checks = [];
  const checkCounts = { ...zero };
  for (const state of [
    "passed",
    "skipped",
    "unknown",
    "cancelled",
    "pending",
    "running",
    "blocked",
    "failed",
  ]) {
    checks.push({ label: "Job", state });
    checkCounts.total++;
    checkCounts[state]++;
    const result = read({ checks, checkCounts }).model.checks;
    assert.deepEqual(result.items, checks);
    assert.equal(result.aggregate, state);
  }
});
test("malformed snapshots cannot report success or offer unsafe navigation", () => {
  for (const data of [
    { repo: "x" },
    { number: 0 },
    { url: "http://example.org/" },
    { links: [{ label: "Run", url: "javascript:void(0)" }] },
    { changes: { files: 0 } },
    { checks: [] },
    { checkCounts: zero },
    { checks: [], checkCounts: { ...zero, passed: 1 } },
    { checks: [{ label: "Job", state: "failed" }], checkCounts: { ...zero, total: 1, passed: 1 } },
  ]) {
    assert.equal(read(data).kind, "fallback");
  }
});
