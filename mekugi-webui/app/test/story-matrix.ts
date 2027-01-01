import { semantic } from "../src/lib/semantic.svelte";
import { TransportError } from "../src/lib/transport";
import SelectionFixture from "../stories/SelectionFixture.svelte";
import { RunCitation } from "../stories/Selection.stories";
import { composeStories } from "@storybook/svelte-vite";
import { within } from "storybook/test";
import { mount, tick, unmount } from "svelte";
import { fromStore, writable } from "svelte/store";
import DraftField from "../src/lib/DraftField.svelte";
import Notifications from "../src/lib/Notifications.svelte";
import ProcessCommand from "../src/lib/ProcessCommand.svelte";
import Transcript from "../src/lib/Transcript.svelte";
import ErrorBoundaryFixture from "./ErrorBoundaryFixture.svelte";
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

test.each(["accepted", "rejected", "canceled"])(
  "type while a reply awaits delivery: %s",
  async (outcome) => {
    await page.viewport(390, 844);
    const target = document.createElement("div");
    document.body.appendChild(target);
    const requests: unknown[] = [];
    let settle!: () => void;
    const pending = new Promise<void>((resolve) => (settle = resolve));
    const thread = mount(SelectionFixture, {
      target,
      props: {
        run: RunCitation.args!.run,
        async onstart(params) {
          requests.push(params);
          await pending;
          if (outcome === "canceled") throw new TransportError("Canceled", "canceled");
          if (outcome === "rejected") throw new TransportError("Message refused", "refused");
        },
      },
    });
    try {
      const canvas = within(target);
      const send = await canvas.findByRole("button", { name: "Send message" });
      await expect.poll(() => (send as HTMLButtonElement).disabled).toBe(false);
      await userEvent.click(send);
      await expect.poll(() => requests.length).toBe(1);
      const field = target.querySelector<HTMLElement>("#composer-text")!;
      expect(field.textContent).toBe("");
      expect(target.querySelector("[data-delivery-state=sending]")).toBeVisible();
      if (outcome === "canceled") {
        semantic.machine!.connection = "connecting";
        await tick();
      }
      expect(field.isContentEditable).toBe(true);
      await userEvent.click(field);
      expect(field).toHaveFocus();
      await userEvent.keyboard("Next draft");
      expect(field.textContent).toBe("Next draft");
      expect(send).toBeDisabled();
      settle();
      if (outcome === "canceled") semantic.machine!.connection = "open";
      await expect.poll(() => (send as HTMLButtonElement).disabled).toBe(false);
      expect(field.textContent).toBe("Next draft");
      if (outcome !== "accepted") {
        const recovery = await canvas.findByRole("region", { name: "Draft recovery" });
        expect(recovery.textContent).toContain("Keep this draft");
      }
      expect(requests).toHaveLength(1);
    } finally {
      settle();
      await unmount(thread);
      target.remove();
    }
  },
);

test("DraftField updates reactive props in place without recreating ProseMirror", async () => {
  await page.viewport(1280, 800);
  const state = writable({
    value: "",
    items: [] as never[],
    disabled: false,
    placeholder: "Message main…",
    describedby: undefined as string | undefined,
    keyshortcuts: undefined as string | undefined,
    className: ["min-h-11", "py-3"] as string[],
  });
  const current = fromStore(state);
  const target = document.createElement("div");
  document.body.appendChild(target);
  const field = mount(DraftField, {
    target,
    props: {
      id: "draft-stable",
      label: "Message main",
      get value() {
        return current.current.value;
      },
      set value(next: string) {
        state.update((prev) => ({ ...prev, value: next }));
      },
      get items() {
        return current.current.items;
      },
      set items(next: never[]) {
        state.update((prev) => ({ ...prev, items: next }));
      },
      get class() {
        return current.current.className;
      },
      get disabled() {
        return current.current.disabled;
      },
      get placeholder() {
        return current.current.placeholder;
      },
      get describedby() {
        return current.current.describedby;
      },
      get keyshortcuts() {
        return current.current.keyshortcuts;
      },
      onkeydown: () => {},
    },
  });
  try {
    await tick();
    const editor = target.querySelector<HTMLElement>(".ProseMirror");
    expect(editor).not.toBeNull();
    expect(editor).toHaveAttribute("aria-placeholder", "Message main…");
    editor!.focus();
    expect(editor).toHaveFocus();

    // Update placeholder, disabled, describedby, keyshortcuts, and pass a fresh class array.
    state.update((prev) => ({
      ...prev,
      placeholder: "Steer the active turn…",
      describedby: "composer-prediction",
      keyshortcuts: "Tab ArrowRight",
      className: ["min-h-11", "py-3", "text-base"],
    }));
    await tick();
    expect(target.querySelector(".ProseMirror")).toBe(editor);
    expect(editor).toHaveFocus();
    expect(editor).toHaveAttribute("aria-placeholder", "Steer the active turn…");
    expect(editor).toHaveAttribute("data-placeholder", "Steer the active turn…");
    expect(editor).toHaveAttribute("aria-describedby", "composer-prediction");
    expect(editor).toHaveAttribute("aria-keyshortcuts", "Tab ArrowRight");

    state.update((prev) => ({ ...prev, disabled: true }));
    await tick();
    expect(target.querySelector(".ProseMirror")).toBe(editor);
    expect(editor).toHaveAttribute("aria-disabled", "true");
    expect(editor).toHaveAttribute("contenteditable", "false");

    state.update((prev) => ({ ...prev, disabled: false }));
    await tick();
    expect(target.querySelector(".ProseMirror")).toBe(editor);
    expect(editor).toHaveAttribute("aria-disabled", "false");
    expect(editor).toHaveAttribute("contenteditable", "true");
  } finally {
    await unmount(field);
    target.remove();
  }
});

test("ProcessCommand keeps Code mounted and highlighted across overflow disclosure toggles", async () => {
  await page.viewport(1280, 800);
  const target = document.createElement("div");
  target.style.width = "160px";
  document.body.appendChild(target);
  const command =
    "sbx-wt exec just test-native --lib-test codex-code-mode-runtime --lib-test codex-app-server";
  const view = mount(ProcessCommand, {
    target,
    props: { command },
  });
  try {
    await tick();
    const codeEl = target.querySelector("code");
    const hostSpan = codeEl?.querySelector("span");
    expect(codeEl).not.toBeNull();
    expect(hostSpan).not.toBeNull();

    // Wait for observeOverflow to flip clipped -> true and mount the disclosure button.
    const canvas = within(target);
    const button = await canvas.findByRole("button", { name: command });
    expect(target.querySelector("code")).toBe(codeEl);
    expect(target.querySelector("code > span")).toBe(hostSpan);

    // Shiki highlighting should render colored spans inside the original Code host.
    await expect.poll(() => hostSpan!.querySelectorAll("span[style]").length).toBeGreaterThan(0);

    // Focusing the disclosure button opens the tooltip popover.
    button.focus();
    const tooltip = await canvas.findByRole("tooltip");
    expect(tooltip).toHaveTextContent(command);
    button.blur();

    // Widening removes overflow disclosure while keeping the exact same Code DOM mounted.
    target.style.width = "1400px";
    await expect.poll(() => canvas.queryByRole("button", { name: command })).toBeNull();
    expect(target.querySelector("code")).toBe(codeEl);
    expect(target.querySelector("code > span")).toBe(hostSpan);
    expect(hostSpan!.querySelectorAll("span[style]").length).toBeGreaterThan(0);
  } finally {
    await unmount(view);
    target.remove();
  }
});

test("Notifications guards popover state transitions and InvalidStateError", async () => {
  await page.viewport(1280, 800);
  const state = writable({ paused: true });
  const current = fromStore(state);
  const target = document.createElement("div");
  document.body.appendChild(target);
  const view = mount(Notifications, {
    target,
    props: {
      items: [],
      get paused() {
        return current.current.paused;
      },
      onclear: () => {},
    },
  });
  try {
    await tick();
    const section = target.querySelector<HTMLElement>("section[popover]");
    expect(section).not.toBeNull();
    expect(section!.matches(":popover-open")).toBe(false);

    state.set({ paused: false });
    await tick();
    expect(section!.matches(":popover-open")).toBe(true);

    // Simulate a browser InvalidStateError from hidePopover; $effect must not crash the flush.
    const originalHide = section!.hidePopover.bind(section);
    section!.hidePopover = () => {
      throw new DOMException("Invalid popover state", "InvalidStateError");
    };
    state.set({ paused: true });
    await tick();
    section!.hidePopover = originalHide;
  } finally {
    await unmount(view);
    target.remove();
  }
});

test("ErrorBoundary isolates an earlier $effect crash from ThreadDocks and Composer", async () => {
  await page.viewport(1280, 800);
  const state = writable({
    boom: false,
    resetKey: "thread-1",
    placeholder: "Message main…",
    command: "echo initial",
  });
  const current = fromStore(state);
  const target = document.createElement("div");
  document.body.appendChild(target);
  const view = mount(ErrorBoundaryFixture, {
    target,
    props: {
      get boom() {
        return current.current.boom;
      },
      get resetKey() {
        return current.current.resetKey;
      },
      get placeholder() {
        return current.current.placeholder;
      },
      get command() {
        return current.current.command;
      },
    },
  });
  const originalError = console.error;
  console.error = () => {};
  try {
    const canvas = within(target);
    await tick();
    expect(canvas.getByTestId("transcript-ok")).toBeVisible();
    const editor = target.querySelector<HTMLElement>(".ProseMirror");
    expect(editor).not.toBeNull();

    // Crash the first boundary's $effect in the same flush as updating sibling props.
    state.set({
      boom: true,
      resetKey: "thread-1",
      placeholder: "Steer the active turn…",
      command: "cargo test --lib codex_core",
    });
    await tick();

    // First region failed safely with an Alert + Retry button.
    expect(canvas.getByRole("alert")).toHaveTextContent(
      "Transcript hit an error: Simulated transcript effect crash",
    );
    expect(canvas.getByRole("button", { name: "Retry" })).toBeVisible();

    // Sibling Composer $effect and ProcessCommand $effect still flushed and work.
    expect(target.querySelector(".ProseMirror")).toBe(editor);
    expect(editor).toHaveAttribute("aria-placeholder", "Steer the active turn…");
    expect(editor).toHaveAttribute("contenteditable", "true");
    await expect.poll(() => target.querySelectorAll("code span[style]").length).toBeGreaterThan(0);

    // Switching threads (resetKey change) automatically recovers the failed boundary.
    state.set({
      boom: false,
      resetKey: "thread-2",
      placeholder: "Message main…",
      command: "cargo test --lib codex_core",
    });
    await tick();
    expect(canvas.getByTestId("transcript-ok")).toBeVisible();
    expect(canvas.queryByRole("alert")).toBeNull();
  } finally {
    console.error = originalError;
    await unmount(view);
    target.remove();
  }
});

test("opening a pinned virtualized transcript stays at the bottom across layout growth and detaches on upward scroll", async () => {
  await page.viewport(1280, 800);
  const target = document.createElement("div");
  target.style.height = "500px";
  target.style.display = "flex";
  target.style.flexDirection = "column";
  document.body.append(target);

  const entries = Array.from({ length: 16 }, (_, idx) => {
    const turn = idx + 1;
    const base = turn * 2 - 1;
    return [
      {
        position: base,
        seq: base,
        turn,
        turnId: `t${turn}`,
        kind: "user" as const,
        text: `Prompt ${turn}`,
      },
      {
        position: base + 1,
        seq: base + 1,
        turn,
        turnId: `t${turn}`,
        kind: "assistant" as const,
        text: `Reply ${turn} with enough content to fill the transcript viewport.`,
      },
    ];
  }).flat();

  const mockStream: Record<string, unknown> = {
    scroll: undefined,
    hydrating: false,
    loadingEarlier: false,
    hasEarlier: false,
    connection: "open",
    session: { thread: "t-scroll" },
    threadId: "t-scroll",
    machine: { id: "m1" },
    jumps: 0,
    entry: () => undefined,
    earlier: async () => false,
    unreadEntry: () => undefined,
  };

  const view = mount(Transcript, {
    target,
    props: {
      entries,
      transcript: mockStream as never,
    },
  });

  try {
    await tick();
    const scroller = target.querySelector<HTMLElement>(".transcript-scroller")!;
    const content = scroller.firstElementChild as HTMLElement;
    await expect
      .poll(() => scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight)
      .toBeLessThanOrEqual(2);
    expect(within(target).queryByRole("button", { name: "Latest" })).toBeNull();

    // Simulate layout growth (deferred rows / hydration / window measurement)
    // followed by a scroll event without the user moving scrollTop upward.
    const filler = document.createElement("div");
    filler.style.height = "600px";
    content.append(filler);
    scroller.dispatchEvent(new Event("scroll"));
    await tick();

    await expect
      .poll(() => scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight)
      .toBeLessThanOrEqual(2);
    expect(within(target).queryByRole("button", { name: "Latest" })).toBeNull();
    expect((mockStream.scroll as { pinned: boolean } | undefined)?.pinned).toBe(true);

    // A small upward user scroll detaches immediately.
    scroller.scrollTop = Math.max(0, scroller.scrollTop - 4);
    scroller.dispatchEvent(new Event("scroll"));
    await tick();

    await expect
      .poll(() => within(target).queryByRole("button", { name: "Latest" }))
      .not.toBeNull();
    expect((mockStream.scroll as { pinned: boolean } | undefined)?.pinned).toBe(false);
  } finally {
    await unmount(view);
    target.remove();
  }
});
