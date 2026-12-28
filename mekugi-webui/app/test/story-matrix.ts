import { composeStories } from "@storybook/svelte-vite";
import { within } from "storybook/test";
import { mount, tick, unmount } from "svelte";
import { fromStore, writable } from "svelte/store";
import Transcript from "../src/lib/Transcript.svelte";
import { StreamingAnswer } from "../stories/IntelligentUI.stories";
import { expect, test } from "vitest";
import { page, userEvent } from "vitest/browser";
import * as approvals from "../stories/Approval.stories";
import * as display from "../stories/CoverageDisplay.stories";
import * as diagrams from "../stories/figures/diagram/Diagram.stories";
import * as tables from "../stories/figures/status/Status.stories";
import * as figures from "../stories/FigureView.stories";
import * as machines from "../stories/CoverageMachines.stories";
import * as models from "../stories/ModelControl.stories";
import * as threads from "../stories/NewThread.stories";

const { HiddenHooks } = composeStories(display);
const { Ready, ProfileDraft } = composeStories(threads);
const { Decisions } = composeStories(approvals);
const { QuickSwitcher } = composeStories(machines);
const { Fast } = composeStories(models);

for (const [viewport, width, height] of [
  ["phone", 390, 844],
  ["desktop", 1280, 800],
] as const) {
  for (const theme of ["light", "dark"]) {
    test.each([Ready, ProfileDraft, Decisions, QuickSwitcher, Fast, HiddenHooks])(
      `${theme} ${viewport} $id`,
      async (story) => {
        // Vitest sizes the iframe. Storybook applies the preview decorator and runs the play steps.
        await page.viewport(width, height);
        await story.run({ globals: { ...story.globals, theme, viewport: { value: viewport } } });
        expect([window.innerWidth, window.innerHeight]).toEqual([width, height]);
        expect(document.documentElement.dataset.theme).toBe(theme);
        expect(getComputedStyle(document.documentElement).colorScheme).toBe(theme);

        const body = within(document.body);
        if (story === HiddenHooks) {
          const menu = within(body.getByRole("dialog"));
          const picker = menu.getByRole("combobox", { name: /Tool activity/ });
          const live = menu.getByRole("switch", { name: "Live Diff" });
          const presets = menu.getByLabelText("View preset").getBoundingClientRect();
          const left = (label: string) => {
            const range = document.createRange();
            range.selectNodeContents(menu.getByText(label, { exact: true }));
            return range.getClientRects()[0].left;
          };
          const box = picker.getBoundingClientRect();
          expect(left("Tool activity")).toBeCloseTo(left("Live Diff"), 0);
          expect(box.right).toBeCloseTo(live.getBoundingClientRect().right, 0);
          expect(box.top - presets.bottom).toBeGreaterThanOrEqual(8);
          return;
        }
        if (story !== Fast) return;
        const close = body.queryByRole("button", { name: "Close model settings" });
        const model = body.getByRole("radiogroup", { name: "Model" }).getBoundingClientRect();
        const effort = body
          .getByRole("radiogroup", { name: "Reasoning effort" })
          .getBoundingClientRect();
        if (viewport === "phone") {
          expect(close).toBeVisible();
          expect(effort.top).toBeGreaterThanOrEqual(model.bottom);
        } else {
          expect(close).toBeNull();
          expect(effort.left).toBeGreaterThanOrEqual(model.right);
        }
      },
    );
  }
}

const { EventArchitecture, DenseDAG } = composeStories(diagrams);

test.each(["inline", "expanded", "dialog"])(
  "pan a wide %s diagram without activating nodes",
  async (view) => {
    await page.viewport(390, 844);
    await EventArchitecture.run();
    const body = within(document.body);
    const name = "Order events directed diagram";
    const inline = await body.findByRole("group", { name });
    if (view === "expanded")
      await userEvent.click(body.getByRole("button", { name: "Expand diagram" }));
    if (view === "dialog")
      await userEvent.click(body.getByRole("button", { name: "Expand figure" }));
    const frame =
      view === "dialog"
        ? await within(await body.findByRole("dialog")).findByRole("group", { name })
        : inline;
    const node = within(frame).getByRole("button", { name: "Checkout" });
    await userEvent.dragAndDrop(node, node, {
      sourcePosition: { x: 100, y: 24 },
      targetPosition: { x: 30, y: 24 },
    });
    expect(frame.scrollLeft).toBeGreaterThan(0);
    expect(node).toHaveAttribute("aria-pressed", "false");
    await userEvent.wheel(frame, { delta: { y: -120 } });
    await expect.poll(() => frame.scrollLeft).toBe(0);
    // A wheel notch past the left edge must be free to scroll the transcript.
    const wheel = new WheelEvent("wheel", { deltaY: -100, cancelable: true, bubbles: true });
    expect(frame.dispatchEvent(wheel)).toBe(true);
    await userEvent.click(node);
    expect(node).toHaveAttribute("aria-pressed", "true");
    await userEvent.wheel(frame, { delta: { y: 90 } });
    await expect.poll(() => frame.scrollLeft).toBeGreaterThan(0);
    if (view === "dialog") {
      await userEvent.click(body.getByRole("button", { name: "Close dialog" }));
      expect(inline.scrollLeft).toBe(0);
    }
  },
);

test("drag a tall diagram vertically and retain native wheel scrolling", async () => {
  await page.viewport(720, 844);
  await DenseDAG.run();
  const body = within(document.body);
  await userEvent.click(body.getByRole("button", { name: "Collapse" }));
  const frame = body.getByRole("group", { name: /directed diagram/ });
  await userEvent.dragAndDrop(frame, frame, {
    sourcePosition: { x: 150, y: 300 },
    targetPosition: { x: 150, y: 200 },
  });
  expect(frame.scrollTop).toBeGreaterThan(0);
  await userEvent.wheel(frame, { delta: { y: -200 } });
  await expect.poll(() => frame.scrollTop).toBe(0);
});

const { Table, TrendEightSeries } = composeStories(figures);
const { StatusTable } = composeStories(tables);

test.each([Table, StatusTable, TrendEightSeries])("pan wide data in $id", async (story) => {
  await page.viewport(240, 720);
  await story.run();
  const body = within(document.body);
  if (story === TrendEightSeries) await userEvent.click(body.getByText("Show underlying data"));
  const table = body.getByRole("table");
  const frame = table.parentElement!;
  await userEvent.wheel(frame, { delta: { y: 100 } });
  await expect.poll(() => frame.scrollLeft).toBeGreaterThan(0);
  const before = frame.scrollLeft;
  await userEvent.dragAndDrop(frame, frame, {
    sourcePosition: { x: 30, y: 50 },
    targetPosition: { x: 90, y: 50 },
  });
  expect(frame.scrollLeft).toBeLessThan(before);
});

test("a local view stays live and focused while the rest of the answer streams", async () => {
  await page.viewport(390, 844);
  const [prompt, answer] = StreamingAnswer.args!.entries!;
  const entries = writable([prompt, answer]);
  const stream = fromStore(entries);
  const target = document.createElement("div");
  document.body.appendChild(target);
  const transcript = mount(Transcript, {
    target,
    props: {
      get entries() {
        return stream.current;
      },
    },
  });
  try {
    const canvas = within(target);
    const slider = await canvas.findByRole("slider", { name: "Regression threshold" });
    await userEvent.click(canvas.getByRole("button", { name: "After" }));
    slider.focus();
    await userEvent.keyboard("{ArrowRight}");
    expect(canvas.getByRole("heading", { name: "2 checks slowed down" })).toBeVisible();
    expect(canvas.queryByText("Unit tests")).not.toBeInTheDocument();
    expect(canvas.getByRole("cell", { name: "Production build" })).toBeVisible();
    expect(canvas.getByRole("columnheader", { name: "After" })).toHaveAttribute(
      "aria-sort",
      "ascending",
    );
    for (const running of [true, false]) {
      const note = running ? "See the" : "See the per-check times.";
      entries.set([prompt, { ...answer, running, text: answer.text + "\n\n" + note }]);
      await tick();
      expect(canvas.getByText(note)).toBeVisible();
      expect(canvas.getByRole("slider")).toBe(slider);
      expect(slider).toHaveFocus();
      expect(slider).toHaveAttribute("aria-valuetext", "15%");
    }
    await userEvent.keyboard("{ArrowLeft}");
    expect(canvas.getByRole("cell", { name: "Unit tests" })).toBeVisible();
  } finally {
    await unmount(transcript);
    target.remove();
  }
});
