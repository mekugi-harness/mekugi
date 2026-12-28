import assert from "node:assert/strict";
import { test } from "bun:test";
import {
  VIRTUALIZE_THRESHOLD,
  buildWindowLayout,
  computeWindowRange,
  estimateAnchoredOffset,
  spacerHeights,
} from "./transcript-window.ts";
import { findActiveLandmarkIndexByProbe } from "./transcript-scrubber.ts";

test("short threads below threshold render all segments without spacers", () => {
  const keys = Array.from({ length: VIRTUALIZE_THRESHOLD }, (_, i) => `s-${i}`);
  const layout = buildWindowLayout(keys, new Map(), () => 100);
  const range = computeWindowRange(layout, 0, 600, { pinned: true });
  assert.deepEqual(range, { start: 0, end: VIRTUALIZE_THRESHOLD - 1 });
  assert.deepEqual(spacerHeights(layout, range), { top: 0, bottom: 0 });
});

test("pinned long thread mounts only the bottom window with top spacer", () => {
  const keys = Array.from({ length: 200 }, (_, i) => `s-${i}`);
  const layout = buildWindowLayout(keys, new Map(), () => 100);
  const range = computeWindowRange(layout, 0, 800, { pinned: true, overscanPx: 400 });
  assert.equal(range.end, 199);
  assert.ok(range.start > 150, `expected start > 150, got ${range.start}`);
  const spacers = spacerHeights(layout, range);
  assert.equal(spacers.bottom, 0);
  assert.equal(spacers.top, range.start * 100);
});

test("exact measured heights replace estimates with zero spacer drift", () => {
  const keys = Array.from({ length: 100 }, (_, i) => `s-${i}`);
  const measured = new Map([
    ["s-0", 350],
    ["s-1", 420],
  ]);
  const layout = buildWindowLayout(keys, measured, () => 100);
  assert.equal(layout.offsets[0], 0);
  assert.equal(layout.offsets[1], 350);
  assert.equal(layout.offsets[2], 770);
  const range = computeWindowRange(layout, 5000, 800, { overscanPx: 400 });
  const spacers = spacerHeights(layout, range);
  assert.equal(
    spacers.top +
      layout.heights.slice(range.start, range.end + 1).reduce((a, b) => a + b, 0) +
      spacers.bottom,
    layout.totalHeight,
  );
});

test("focusIndex centers the mounted window around an unmounted jump target", () => {
  const keys = Array.from({ length: 200 }, (_, i) => `s-${i}`);
  const layout = buildWindowLayout(keys, new Map(), () => 100);
  const range = computeWindowRange(layout, 19000, 800, { overscanPx: 400, focusIndex: 30 });
  assert.ok(range.start <= 30 && range.end >= 30);
  assert.ok(range.end < 100);
});

test("estimateAnchoredOffset stays monotonic when mounted heights exceed estimates", () => {
  const keys = Array.from({ length: 60 }, (_, i) => `s-${i}`);
  const layout = buildWindowLayout(keys, new Map(), () => 100);
  const range = { start: 10, end: 20 };
  // Mounted window [10..20] actually occupies 1050..6550 in DOM (500px per segment vs 100px estimate).
  const mountedStartTop = 1050;
  const mountedEndBottom = 6550;
  const offsets = keys.map((_, i) =>
    i >= range.start && i <= range.end
      ? mountedStartTop + (i - range.start) * 500
      : estimateAnchoredOffset(layout, range, i, mountedStartTop, mountedEndBottom),
  );
  for (let i = 1; i < offsets.length; i++) {
    assert.ok(
      offsets[i] >= offsets[i - 1],
      `non-monotonic at ${i}: ${offsets[i - 1]} -> ${offsets[i]}`,
    );
  }
  // Binary search for anchor inside mounted window must pick the exact mounted segment,
  // not an unmounted segment below whose raw estimated offset would be < 3600.
  const active = findActiveLandmarkIndexByProbe(offsets.length, (i) => offsets[i], 3600);
  assert.equal(active, 15);
});
