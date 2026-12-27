import { describe, expect, test } from "bun:test";
import { date } from "./format";
import {
  computeScrubberWindow,
  dragDeltaIndex,
  extractLandmarks,
  extractLandmarkSnippet,
  findActiveLandmarkIndexByProbe,
  resolveLandmarkIndexById,
  summarizeSnippet,
} from "./transcript-scrubber";

describe("transcript-scrubber", () => {
  test("extractLandmarks keeps user messages and assistant answers while skipping tool noise", () => {
    const observed = Date.UTC(2026, 11, 28, 4, 21, 0);
    const expectedAt = date(observed).slice(11);
    const rows = [
      {
        id: "u1",
        entry: {
          position: 1,
          seq: 1,
          turn: 1,
          turnId: "t1",
          observed,
          text: "Fix the scroll bug.",
        },
      },
      {
        id: "r1",
        entry: { position: 2, seq: 2, turnId: "t1", kind: "reasoning", text: "Checking..." },
      },
      { id: "tool1", entry: { position: 3, seq: 3, turnId: "t1", kind: "tool", text: "bun test" } },
      {
        id: "a1",
        entry: {
          position: 4,
          seq: 4,
          turnId: "t1",
          kind: "final",
          text: "Fixed in **Transcript.svelte**.",
        },
      },
      { id: "u2", entry: { position: 5, seq: 5, turn: 2, turnId: "t2", text: "Add a scrubber." } },
      {
        id: "a2",
        entry: {
          position: 6,
          seq: 6,
          turnId: "t2",
          kind: "reply",
          values: [{ body: "Added on the left." }],
        },
      },
    ];

    const landmarks = extractLandmarks(rows);
    expect(landmarks).toEqual([
      {
        id: "u1",
        seq: 1,
        turnId: "t1",
        itemId: undefined,
        role: "user",
        turnIndex: 1,
        at: expectedAt,
        snippet: "Fix the scroll bug.",
      },
      {
        id: "a1",
        seq: 4,
        turnId: "t1",
        itemId: undefined,
        role: "answer",
        turnIndex: 1,
        at: undefined,
        snippet: "Fixed in Transcript.svelte.",
      },
      {
        id: "u2",
        seq: 5,
        turnId: "t2",
        itemId: undefined,
        role: "user",
        turnIndex: 2,
        at: undefined,
        snippet: "Add a scrubber.",
      },
      {
        id: "a2",
        seq: 6,
        turnId: "t2",
        itemId: undefined,
        role: "answer",
        turnIndex: 2,
        at: undefined,
        snippet: "Added on the left.",
      },
    ]);
  });

  test("lazySnippets skips eager snippet work and extractLandmarkSnippet resolves on demand", () => {
    const entry = {
      position: 4,
      seq: 4,
      turnId: "t1",
      kind: "final",
      running: true,
      text: "",
    };
    const landmarks = extractLandmarks([{ id: "a1", entry }], { lazySnippets: true });
    expect(landmarks).toHaveLength(1);
    expect(landmarks[0].snippet).toBe("");
    expect(extractLandmarkSnippet({ ...entry, text: "Streaming **complete** answer." })).toBe(
      "Streaming complete answer.",
    );
  });

  test("summarizeSnippet strips markdown and truncates cleanly", () => {
    expect(
      summarizeSnippet("## Heading\nCheck [this link](https://example.com) and `foo()`."),
    ).toBe("Heading Check this link and foo().");
    const longText = "word ".repeat(50);
    const out = summarizeSnippet(longText);
    expect(out.length).toBeLessThanOrEqual(140);
    expect(out.endsWith("…")).toBe(true);
  });

  test("computeScrubberWindow centers around active index for long threads", () => {
    expect(computeScrubberWindow(10, 4, 24)).toEqual({
      start: 0,
      end: 10,
      hasAbove: false,
      hasBelow: false,
    });
    expect(computeScrubberWindow(40, 20, 24)).toEqual({
      start: 8,
      end: 32,
      hasAbove: true,
      hasBelow: true,
    });
    expect(computeScrubberWindow(40, 2, 24)).toEqual({
      start: 0,
      end: 24,
      hasAbove: false,
      hasBelow: true,
    });
    expect(computeScrubberWindow(40, 39, 24)).toEqual({
      start: 16,
      end: 40,
      hasAbove: true,
      hasBelow: false,
    });
  });

  test("dragDeltaIndex steps relative to drag start and clamps to bounds", () => {
    expect(dragDeltaIndex(22, 100, 100, 40, 16)).toBe(22);
    expect(dragDeltaIndex(22, 100, 132, 40, 16)).toBe(24);
    expect(dragDeltaIndex(22, 100, 68, 40, 16)).toBe(20);
    expect(dragDeltaIndex(2, 100, 0, 40, 16)).toBe(0);
    expect(dragDeltaIndex(38, 100, 200, 40, 16)).toBe(39);
  });

  test("resolveLandmarkIndexById preserves target identity when earlier history prepends", () => {
    const updated = [{ id: "u0" }, { id: "a0" }, { id: "u1" }, { id: "a1" }];
    expect(resolveLandmarkIndexById(updated, "u1", 0)).toBe(2);
    expect(resolveLandmarkIndexById(updated, "missing", 1)).toBe(1);
  });

  test("findActiveLandmarkIndexByProbe binary-searches without scanning all entries", () => {
    const offsets = Array.from({ length: 128 }, (_, i) => i * 200);
    let probes = 0;
    const idx = findActiveLandmarkIndexByProbe(
      offsets.length,
      (i) => {
        probes += 1;
        return offsets[i];
      },
      15100,
    );
    expect(idx).toBe(75);
    expect(probes).toBeLessThanOrEqual(8);
  });
});
