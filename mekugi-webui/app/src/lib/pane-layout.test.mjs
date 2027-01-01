import assert from "node:assert/strict";
import { test } from "bun:test";

let saved = null;
globalThis.localStorage = {
  getItem: () => saved,
  setItem: (_key, value) => {
    saved = value;
  },
  removeItem: () => {
    saved = null;
  },
};

const {
  paneLayout,
  SIDEBAR_MIN,
  SIDEBAR_MAX,
  INSPECTOR_MIN,
  INSPECTOR_FALLBACK,
  clampSidebarWidth,
  clampInspectorWidth,
  defaultInspectorWidth,
  maxSidebarWidth,
  maxInspectorWidth,
} = await import("./pane-layout.svelte.ts");
const PaneLayout = paneLayout.constructor;

test("sidebar width clamping respects min, max, and viewport budget", () => {
  assert.equal(clampSidebarWidth(100, 1440), SIDEBAR_MIN);
  assert.equal(clampSidebarWidth(600, 1440), SIDEBAR_MAX);
  assert.equal(clampSidebarWidth(340, 1440), 340);
  // Narrow desktop viewport (900px) reserves 480px for main canvas -> max 420px.
  assert.equal(maxSidebarWidth(900), 420);
  assert.equal(clampSidebarWidth(460, 900), 420);
});

test("inspector default width is generous on desktop and leaves room for chat", () => {
  assert.equal(defaultInspectorWidth(0), INSPECTOR_FALLBACK);
  // 1440px screen minus 272px sidebar = 1168px thread pane.
  assert.equal(defaultInspectorWidth(1168), 528);
  // 1920px screen minus 272px sidebar = 1648px thread pane -> 45% = 742px.
  assert.equal(defaultInspectorWidth(1648), 742);
  // 2560px ultrawide caps default at 768px.
  assert.equal(defaultInspectorWidth(2200), 768);
  // Smallest non-narrow pane (928px) still fits default 528px with 400px left for chat.
  assert.equal(defaultInspectorWidth(928), 528);
});

test("inspector width clamping allows wide resizing while keeping chat readable", () => {
  assert.equal(clampInspectorWidth(200, 1200), INSPECTOR_MIN);
  assert.equal(maxInspectorWidth(1200), 840);
  assert.equal(clampInspectorWidth(1000, 1200), 840);
  assert.equal(clampInspectorWidth(680, 1200), 680);
});

test("pane layout persists resized widths and clears storage on reset", () => {
  saved = null;
  const owner = new PaneLayout();
  assert.equal(owner.sidebarWidth, undefined);
  assert.equal(owner.inspectorWidth, undefined);

  owner.setSidebarWidth(310.4);
  owner.setInspectorWidth(640.6);
  assert.equal(owner.sidebarWidth, 310);
  assert.equal(owner.inspectorWidth, 641);
  assert.deepEqual(JSON.parse(saved), { sidebarWidth: 310, inspectorWidth: 641 });

  const reloaded = new PaneLayout();
  assert.equal(reloaded.sidebarWidth, 310);
  assert.equal(reloaded.inspectorWidth, 641);

  reloaded.resetSidebarWidth();
  assert.deepEqual(JSON.parse(saved), { inspectorWidth: 641 });
  reloaded.resetInspectorWidth();
  assert.equal(saved, null);
});

test("malformed storage falls back to undefined defaults", () => {
  saved = "{bad json";
  let owner = new PaneLayout();
  assert.equal(owner.sidebarWidth, undefined);
  assert.equal(owner.inspectorWidth, undefined);

  saved = JSON.stringify({ sidebarWidth: -5, inspectorWidth: "wide" });
  owner = new PaneLayout();
  assert.equal(owner.sidebarWidth, undefined);
  assert.equal(owner.inspectorWidth, undefined);
});
