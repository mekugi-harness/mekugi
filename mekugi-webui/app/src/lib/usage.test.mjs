import assert from "node:assert/strict";
import { test } from "node:test";
import { TransportError } from "./transport.ts";
import {
  buildSidebarUsageState,
  extractRateLimitSnapshot,
  formatRateLimitWindowLabel,
  isRateLimitsUnsupportedError,
  mergeRateLimitSnapshot,
  snapshotToUsageWindows,
} from "./usage.ts";

function makeSnapshot(overrides = {}) {
  return {
    limitId: "codex",
    limitName: "Codex",
    normalModelSlug: null,
    primary: { usedPercent: 25, windowDurationMins: 300, resetsAt: 1_770_000_000 },
    secondary: { usedPercent: 40, windowDurationMins: 10_080, resetsAt: 1_770_500_000 },
    credits: null,
    individualLimit: null,
    spendControlReached: null,
    planType: null,
    rateLimitReachedType: null,
    ...overrides,
  };
}

test("extractRateLimitSnapshot prefers codex bucket from rateLimitsByLimitId", () => {
  const codex = makeSnapshot({
    primary: { usedPercent: 18, windowDurationMins: 300, resetsAt: 123 },
  });
  const fallback = makeSnapshot({
    primary: { usedPercent: 90, windowDurationMins: 300, resetsAt: 456 },
  });
  const extracted = extractRateLimitSnapshot({
    ordinaryUsageAllowed: true,
    rateLimits: fallback,
    rateLimitsByLimitId: {
      fast: makeSnapshot({
        limitId: "fast",
        primary: { usedPercent: 50, windowDurationMins: 60, resetsAt: null },
      }),
      codex,
    },
    rateLimitResetCredits: null,
    accountId: null,
    rateLimitUpsell: null,
  });
  assert.deepEqual(extracted, codex);
});

test("mergeRateLimitSnapshot merges sparse primary/secondary updates and ignores non-codex buckets", () => {
  const initial = makeSnapshot();
  const sparsePrimary = mergeRateLimitSnapshot(
    initial,
    makeSnapshot({
      limitId: null,
      primary: { usedPercent: 55, windowDurationMins: 300, resetsAt: 1_770_010_000 },
      secondary: null,
    }),
  );
  assert.equal(sparsePrimary?.primary?.usedPercent, 55);
  assert.equal(sparsePrimary?.secondary?.usedPercent, 40);
  assert.equal(sparsePrimary?.limitId, "codex");

  const ignored = mergeRateLimitSnapshot(
    sparsePrimary,
    makeSnapshot({
      limitId: "fast",
      primary: { usedPercent: 99, windowDurationMins: 60, resetsAt: null },
      secondary: null,
    }),
  );
  assert.deepEqual(ignored, sparsePrimary);
});

test("formatRateLimitWindowLabel and snapshotToUsageWindows map durations cleanly", () => {
  assert.equal(
    formatRateLimitWindowLabel({ usedPercent: 10, windowDurationMins: 300, resetsAt: null }, 0),
    "5h",
  );
  assert.equal(
    formatRateLimitWindowLabel({ usedPercent: 10, windowDurationMins: 10_080, resetsAt: null }, 1),
    "weekly",
  );
  assert.equal(
    formatRateLimitWindowLabel({ usedPercent: 10, windowDurationMins: 45, resetsAt: null }, 0),
    "45m",
  );
  assert.equal(
    formatRateLimitWindowLabel({ usedPercent: 10, windowDurationMins: null, resetsAt: null }, 1),
    "secondary",
  );

  const windows = snapshotToUsageWindows(makeSnapshot());
  assert.deepEqual(windows, [
    { label: "5h", usedPercent: 25, resetsAt: 1_770_000_000 },
    { label: "weekly", usedPercent: 40, resetsAt: 1_770_500_000 },
  ]);
});

test("isRateLimitsUnsupportedError detects method-not-found, remote-human refusal, and non-chatgpt auth", () => {
  assert.equal(
    isRateLimitsUnsupportedError(
      new TransportError("Method not found", "refused", undefined, {
        code: -32601,
        message: "Method not found",
      }),
    ),
    true,
  );
  assert.equal(
    isRateLimitsUnsupportedError(
      new TransportError(
        "chatgpt authentication required to read rate limits",
        "refused",
        undefined,
        {
          code: -32600,
          message: "chatgpt authentication required to read rate limits",
        },
      ),
    ),
    true,
  );
  assert.equal(isRateLimitsUnsupportedError(new TransportError("network down", "network")), false);
});

test("buildSidebarUsageState handles loading, offline stale, and all-machines deduplication", () => {
  assert.equal(buildSidebarUsageState([], false, undefined), undefined);

  const loadingOnly = buildSidebarUsageState(
    [{ id: "m1", label: "mac", connection: "open", rateLimitsLoading: true }],
    false,
    { id: "m1", label: "mac", connection: "open", rateLimitsLoading: true },
  );
  assert.deepEqual(loadingOnly, { providers: [], loading: true });

  const offlineMachine = {
    id: "m1",
    label: "mac",
    connection: "lost",
    rateLimits: makeSnapshot({
      primary: { usedPercent: 30, windowDurationMins: 300, resetsAt: 1_770_000_000 },
      secondary: null,
    }),
    rateLimitsLoading: false,
    rateLimitsUpdatedAt: 200,
  };
  const openMachine = {
    id: "m2",
    label: "linux",
    connection: "open",
    rateLimits: makeSnapshot({
      primary: { usedPercent: 60, windowDurationMins: 300, resetsAt: 1_770_000_000 },
      secondary: null,
    }),
    rateLimitsLoading: false,
    rateLimitsUpdatedAt: 100,
  };

  // Single offline machine preserves last known with stale: true
  const staleState = buildSidebarUsageState([offlineMachine], false, offlineMachine);
  assert.equal(staleState?.providers?.length, 1);
  assert.equal(staleState?.providers?.[0]?.stale, true);
  assert.equal(staleState?.providers?.[0]?.windows[0]?.usedPercent, 30);

  // All machines prefers live open machine over stale offline machine
  const allState = buildSidebarUsageState([offlineMachine, openMachine], true, offlineMachine);
  assert.equal(allState?.providers?.length, 1);
  assert.equal(allState?.providers?.[0]?.stale, false);
  assert.equal(allState?.providers?.[0]?.windows[0]?.usedPercent, 60);
});

test("buildSidebarUsageState combines Codex and multi-group AGY cards and deduplicates across machines", () => {
  const m1 = {
    id: "m1",
    label: "mac",
    connection: "open",
    rateLimits: makeSnapshot(),
    rateLimitsLoading: false,
    rateLimitsUpdatedAt: 100,
  };
  const m2 = {
    id: "m2",
    label: "linux",
    connection: "open",
    rateLimits: undefined,
    rateLimitsLoading: false,
  };
  const acpSources = [
    {
      machineId: "m1",
      open: false,
      loading: false,
      agents: [
        {
          agentId: "agy",
          label: "Antigravity",
          kind: "agy",
          updatedAt: 500,
          groups: [
            {
              id: "gemini-models",
              name: "Gemini Models",
              windows: [{ label: "5h", usedPercent: 10, resetsAt: 1_770_000_000 }],
            },
          ],
        },
      ],
    },
    {
      machineId: "m2",
      open: true,
      loading: false,
      agents: [
        {
          agentId: "agy",
          label: "Antigravity",
          kind: "agy",
          updatedAt: 200,
          groups: [
            {
              id: "gemini-models",
              name: "Gemini Models",
              windows: [
                { label: "5h", usedPercent: 20, resetsAt: 1_770_000_000 },
                { label: "Weekly", usedPercent: 99, resetsAt: 1_770_500_000 },
              ],
            },
            {
              id: "claude-and-gpt-models",
              name: "Claude and GPT models",
              windows: [{ label: "Weekly", usedPercent: 100, resetsAt: 1_770_600_000 }],
            },
          ],
        },
      ],
    },
  ];

  const combined = buildSidebarUsageState([m1, m2], true, m1, acpSources);
  assert.deepEqual(
    combined?.providers?.map((p) => ({
      id: p.id,
      label: p.label,
      kind: p.kind,
      stale: p.stale,
      windows: p.windows.length,
    })),
    [
      { id: "codex", label: "Codex", kind: "codex", stale: false, windows: 2 },
      { id: "agy:gemini-models", label: "Gemini Models", kind: "agy", stale: false, windows: 2 },
      {
        id: "agy:claude-and-gpt-models",
        label: "Claude and GPT models",
        kind: "agy",
        stale: false,
        windows: 1,
      },
    ],
  );
  assert.equal(combined?.providers?.[1]?.windows[0]?.usedPercent, 20);
});
