import assert from "node:assert/strict";
import { test } from "node:test";
import { TransportError } from "./transport.ts";
import {
  buildSidebarUsageState,
  clearCachedAcpUsage,
  clearCachedCodexUsage,
  clearCachedMachineUsage,
  extractRateLimitSnapshot,
  formatRateLimitWindowLabel,
  isRateLimitsUnsupportedError,
  loadCachedAcpUsage,
  loadCachedCodexUsage,
  mergeRateLimitSnapshot,
  saveCachedAcpUsage,
  saveCachedCodexUsage,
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

test("usage localStorage cache persists, validates, and clears Codex and ACP snapshots", () => {
  const prev = globalThis.localStorage;
  const store = new Map();
  globalThis.localStorage = {
    getItem: (k) => (store.has(k) ? store.get(k) : null),
    setItem: (k, v) => store.set(k, String(v)),
    removeItem: (k) => store.delete(k),
  };
  try {
    const snap = makeSnapshot({
      primary: { usedPercent: 35, windowDurationMins: 300, resetsAt: 1_770_000_000 },
    });
    saveCachedCodexUsage("m1", snap, 12345);
    const loadedCodex = loadCachedCodexUsage("m1");
    assert.equal(loadedCodex?.rateLimits.primary?.usedPercent, 35);
    assert.equal(loadedCodex?.updatedAt, 12345);

    const agySnap = {
      agentId: "agy",
      label: "Antigravity",
      kind: "agy",
      updatedAt: 54321,
      groups: [
        {
          id: "gemini-models",
          name: "Gemini Models",
          windows: [{ label: "5h", usedPercent: 18, resetsAt: 1_770_000_000 }],
        },
      ],
    };
    saveCachedAcpUsage("m1", [agySnap]);
    const loadedAcp = loadCachedAcpUsage("m1");
    assert.equal(loadedAcp.length, 1);
    assert.equal(loadedAcp[0].groups[0].windows[0].usedPercent, 18);

    // Corrupted entries are ignored safely.
    store.set("mekugi.usage.v1.codex.bad", "{not-json");
    store.set("mekugi.usage.v1.acp.bad", JSON.stringify([{ agentId: "", groups: [] }]));
    assert.equal(loadCachedCodexUsage("bad"), undefined);
    assert.deepEqual(loadCachedAcpUsage("bad"), []);

    clearCachedCodexUsage("m1");
    assert.equal(loadCachedCodexUsage("m1"), undefined);
    assert.equal(loadCachedAcpUsage("m1").length, 1);

    clearCachedAcpUsage("m1");
    assert.deepEqual(loadCachedAcpUsage("m1"), []);

    saveCachedCodexUsage("m2", snap, 1);
    saveCachedAcpUsage("m2", [agySnap]);
    clearCachedMachineUsage("m2");
    assert.equal(loadCachedCodexUsage("m2"), undefined);
    assert.deepEqual(loadCachedAcpUsage("m2"), []);
  } finally {
    if (prev === undefined) delete globalThis.localStorage;
    else globalThis.localStorage = prev;
  }
});

test("buildSidebarUsageState maps single and multi-account Gemini ACP usage", () => {
  const m1 = { id: "m1", label: "arch-dev", connection: "open", rateLimitsLoading: false };
  const single = buildSidebarUsageState([m1], false, m1, [
    {
      machineId: "m1",
      open: true,
      loading: false,
      agents: [
        {
          agentId: "gemini",
          label: "Gemini",
          kind: "gemini",
          updatedAt: 100,
          groups: [
            {
              id: "alice-example-com",
              name: "alice@example.com",
              windows: [
                { label: "5h", usedPercent: 15, resetsAt: 1_770_000_000 },
                { label: "Weekly", usedPercent: 25, resetsAt: 1_770_500_000 },
              ],
            },
          ],
        },
      ],
    },
  ]);
  assert.equal(single?.providers?.length, 1);
  assert.equal(single?.providers?.[0].kind, "gemini");
  assert.equal(single?.providers?.[0].label, "Gemini");
  assert.equal(single?.providers?.[0].windows[0].usedPercent, 15);

  const multi = buildSidebarUsageState([m1], false, m1, [
    {
      machineId: "m1",
      open: true,
      loading: false,
      agents: [
        {
          agentId: "gemini",
          label: "Gemini",
          kind: "gemini",
          updatedAt: 200,
          groups: [
            {
              id: "alice-example-com",
              name: "alice@example.com",
              windows: [{ label: "5h", usedPercent: 15 }],
            },
            {
              id: "bob-example-com",
              name: "bob@example.com",
              windows: [{ label: "5h", usedPercent: 70 }],
            },
          ],
        },
      ],
    },
  ]);
  assert.deepEqual(
    multi?.providers?.map((p) => [p.id, p.label, p.kind]),
    [
      ["gemini:alice-example-com", "alice@example.com", "gemini"],
      ["gemini:bob-example-com", "bob@example.com", "gemini"],
    ],
  );
});
