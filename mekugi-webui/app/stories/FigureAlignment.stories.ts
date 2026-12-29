import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import schedule from "../../../testdata/intelligent-ui-cards.json";
import Transcript from "../src/lib/Transcript.svelte";
import { itemToEntry } from "../src/lib/stream.svelte";

const meta = {
  title: "Visualizations/Figure Alignment",
  component: Transcript,
  args: { entries: [], onselect: fn() },
} satisfies Meta<typeof Transcript>;

export default meta;
type Story = StoryObj<typeof meta>;

const counts = (passed: number, failed: number) => ({
  total: passed + failed,
  passed,
  failed,
  running: 0,
  pending: 0,
  blocked: 0,
  skipped: 0,
  cancelled: 0,
  unknown: 0,
});

const fence = String.fromCharCode(96).repeat(3);
const block = (data: object) =>
  [fence + "mekugi-view", JSON.stringify({ version: 1, ...data }), fence].join("\n");

function centerY(el: Element): number {
  const r = el.getBoundingClientRect();
  return r.top + r.height / 2;
}

function assertAlignedRow(elements: Element[], maxDeltaPx = 3, minGapPx = 3) {
  const rects = elements.map((el) => el.getBoundingClientRect());
  for (let i = 1; i < rects.length; i++) {
    const prev = rects[i - 1];
    const curr = rects[i];
    if (curr.top < prev.bottom && prev.top < curr.bottom) {
      const prevCy = prev.top + prev.height / 2;
      const currCy = curr.top + curr.height / 2;
      expect(Math.abs(prevCy - currCy)).toBeLessThanOrEqual(maxDeltaPx);
      expect(curr.left - prev.right).toBeGreaterThanOrEqual(minGapPx);
    }
  }
}

const combinedAnswer = [
  "Combined figure alignment check across Cards, Timeline, inline/list/summary/table Status, and UI Rows.",
  block(schedule.view),
  block({
    type: "status",
    title: "Release target",
    layout: "inline",
    aggregate: "failed",
    counts: counts(0, 1),
    items: [{ label: "Ready within 8 min", state: "failed", detail: "Current: 11 min" }],
  }),
  block({
    type: "status",
    title: "Check list",
    layout: "list",
    aggregate: "failed",
    counts: counts(1, 1),
    items: [
      { label: "Unit tests", state: "passed" },
      { label: "Deploy gate", state: "failed", detail: "Exceeded 8 min budget" },
    ],
  }),
  block({
    type: "status",
    title: "Summary checks",
    layout: "summary",
    aggregate: "failed",
    counts: counts(1, 1),
    items: [
      { label: "Build", state: "passed" },
      { label: "Smoke", state: "failed" },
    ],
  }),
  block({
    type: "table",
    title: "Runner matrix",
    columns: ["Runner", "Status", "Duration"],
    rows: [
      [
        { kind: "badge", label: "4-core" },
        { kind: "status", state: "failed", label: "Over budget" },
        { kind: "value", value: 14, unit: "min", interpretation: "unfavorable" },
      ],
      [
        { kind: "badge", label: "8-core" },
        { kind: "status", state: "passed", label: "Within target" },
        { kind: "value", value: 7.8, unit: "min", interpretation: "favorable" },
      ],
    ],
  }),
].join("\n\n");

export const AllCombinationsAligned: Story = {
  args: {
    entries: [
      { position: 1, seq: 1, turn: 1, text: "Check alignment across combined figures." },
      itemToEntry(
        {
          type: "agentMessage",
          id: "align-all",
          text: combinedAnswer,
          moderation: null,
          phase: null,
          memoryCitation: null,
          delivery: null,
          questions: null,
        },
        2,
        1,
        "turn-1",
      )!,
    ],
  },
  async play({ canvasElement }) {
    // 1. Inline confirmation figures: figcaption, status icon+text, label, and detail align horizontally
    const inlineFigures = Array.from(canvasElement.querySelectorAll("figure")).filter((f) =>
      f.querySelector(":scope > .confirmation"),
    );
    expect(inlineFigures.length).toBe(2);
    for (const fig of inlineFigures) {
      const caption = fig.querySelector(":scope > figcaption");
      const conf = fig.querySelector(":scope > .confirmation");
      expect(caption).toBeTruthy();
      expect(conf).toBeTruthy();
      const confChildren = Array.from(conf!.children);
      expect(confChildren.length).toBeGreaterThanOrEqual(2);
      assertAlignedRow([caption!, ...confChildren], 3, 4);
      const svg = confChildren[0].querySelector("svg");
      expect(svg).toBeTruthy();
      expect(Math.abs(centerY(svg!) - centerY(confChildren[0]))).toBeLessThanOrEqual(2);
    }

    // 2. Status list & summary rows: badge and first line of label align within 3px
    const listItems = Array.from(canvasElement.querySelectorAll("ul > li.flex"));
    expect(listItems.length).toBe(4);
    for (const li of listItems) {
      const children = Array.from(li.children);
      const badge = children.find((c) => c.tagName === "SPAN");
      const label = children.find((c) => c.tagName === "DIV");
      expect(badge).toBeTruthy();
      expect(label).toBeTruthy();
      expect(
        Math.abs(badge!.getBoundingClientRect().top - label!.getBoundingClientRect().top),
      ).toBeLessThanOrEqual(3);
    }

    // 3. Status table cells with badge + label align horizontally with explicit gap
    const tableStatusCells = Array.from(canvasElement.querySelectorAll("td > span.inline-flex"));
    expect(tableStatusCells.length).toBe(2);
    for (const cell of tableStatusCells) {
      assertAlignedRow(Array.from(cell.children), 3, 4);
    }

    // 4. UI Row (Metric + Badge inside Cards): share vertical center and gap
    const rows = Array.from(canvasElement.querySelectorAll(".row"));
    expect(rows.length).toBeGreaterThanOrEqual(2);
    for (const row of rows) {
      assertAlignedRow(Array.from(row.children), 4, 4);
    }
  },
};
