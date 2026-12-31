import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, waitFor } from "storybook/test";
import type { Entry } from "../src/lib/protocol";
import { preferences } from "../src/lib/preferences.svelte";
import { itemToEntry, Stream } from "../src/lib/stream.svelte";
import Transcript from "../src/lib/Transcript.svelte";

const prompt: Entry = {
  position: 1,
  seq: 1,
  turn: 1,
  text: "Keep the thread list visible while reconnecting.",
};
const reply: Entry = {
  position: 12,
  seq: 12,
  kind: "final",
  text: "The list now stays visible until the connection is restored.",
};
const projected = (entry: NonNullable<ReturnType<typeof itemToEntry>>): Entry => entry;
const thought = projected(
  itemToEntry(
    {
      type: "reasoning",
      id: "thought",
      summary: ["Check how the thread list is retained when the connector disconnects."],
      content: [],
    },
    2,
    1,
    "turn",
  )!,
);
const command = projected(
  itemToEntry(
    {
      type: "commandExecution",
      id: "run",
      command: "bun test",
      cwd: "/work/mekugi",
      processId: null,
      pluginId: null,
      scriptPath: null,
      source: "agent",
      status: "failed",
      commandActions: [],
      aggregatedOutput: "Expected visible thread list.",
      exitCode: 1,
      durationMs: 150,
    },
    3,
    1,
    "turn",
  )!,
);

const meta = {
  title: "Coverage/Conversation history",
  component: Transcript,
  args: { entries: [prompt, reply], onselect: fn() },
  beforeEach() {
    const previous = preferences.hooks;
    preferences.hooks = "all";
    return () => {
      preferences.hooks = previous;
    };
  },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;

export const ScheduledWakeup: Story = {
  args: {
    entries: [
      { ...prompt, text: "Check the deployment in five minutes." },
      ...["schedule_wakeup", "scheduled_wakeup"].map((name, i) =>
        projected(
          itemToEntry(
            {
              type: "functionCallOutput",
              id: `wakeup:${name}:alarm`,
              name,
              namespace: "functions",
              output: JSON.stringify({
                at: new Date(Date.now() - 1000 + i * 1000),
                reason:
                  i === 0
                    ? "Collect completed targeted test-native (session 88329), commit, land on main, and clean up worktree"
                    : "Check deployment",
              }),
            },
            2 + i,
            1 + i,
            "turn-" + i,
          )!,
        ),
      ),
      { ...reply, text: "The deployment succeeded." },
    ],
  },
  async play({ canvas }) {
    const scheduled = canvas.getByText(/Wake-up scheduled for/);
    const reason = canvas.getByText(/Collect completed targeted test-native/);
    await expect(scheduled).toBeVisible();
    await expect(reason).toBeVisible();
    await expect(canvas.getByText(/Woke up at/)).toBeVisible();
    const first = scheduled.getBoundingClientRect();
    const second = reason.getBoundingClientRect();
    await expect(second.top).toBeGreaterThanOrEqual(first.bottom - 1);
    await expect(Math.abs(second.left - first.left)).toBeLessThanOrEqual(1);
  },
};
export const LoadingHistory: Story = {
  render(args) {
    // Create per mount because Storybook can rerender the same story with changed Controls.
    const transcript = new Stream();
    transcript.hydrating = true;
    return { Component: Transcript, props: { ...args, transcript } };
  },
  args: { entries: [] },
  async play({ canvas }) {
    await expect(canvas.getByLabelText("Loading thread")).toBeVisible();
  },
};
export const SelectedSkill: Story = {
  args: {
    entries: [
      itemToEntry(
        {
          type: "userMessage",
          id: "question",
          clientId: null,
          spilledPath: null,
          content: [
            { type: "text", text: "Use $inspect to check @readings.txt.", text_elements: [] },
            { type: "skill", name: "inspect", path: "/skills/inspect/SKILL.md" },
          ],
        },
        1,
        1,
        "turn",
      )!,
      { ...reply, text: "The gauge recorded 12 mm of rain." },
    ],
  },
  async play({ canvas }) {
    const message = canvas.getByText("@readings.txt").closest("article");
    await expect(message).toHaveTextContent(/Use \$inspect to check @readings\.txt\.$/);
  },
};
export const PublicReasoning: Story = {
  args: { entries: [prompt, thought, reply] },
  async play({ canvas }) {
    await expect(canvas.getByText(/Check how the thread list/)).toBeVisible();
  },
};
export const AnsweredQuestion: Story = {
  args: {
    entries: [
      prompt,
      thought,
      {
        position: 3,
        seq: 3,
        kind: "question",
        values: [
          {
            kind: "question",
            verb: "Question",
            questions: [
              {
                question: "Which threads should stay visible while reconnecting?",
                answer: "Keep all previously loaded threads.",
              },
            ],
          },
        ],
      },
      reply,
    ],
  },
};
export const LongToolRows: Story = {
  args: {
    entries: [
      prompt,
      {
        ...command,
        outcome: undefined,
        values: [
          {
            kind: "op",
            verb: "Read",
            reads: [
              {
                path: "src/session.ts",
                ranges: Array.from({ length: 28 }, (_, i) => `${10 * i + 1}-${10 * i + 4}`),
              },
            ],
          },
          {
            kind: "op",
            verb: "Search",
            path: "src",
            label: "session." + "previousSnapshot.".repeat(12) + "connection",
          },
        ],
      },
      reply,
    ],
  },
  async play({ canvas, canvasElement }) {
    await expect(canvas.getByText(/271-274/)).toBeVisible();
    await expect(canvas.getByText(/previousSnapshot/)).toBeVisible();
    const viewport = canvasElement.querySelector<HTMLElement>(".overflow-y-auto")!;
    await expect(viewport.scrollWidth).toBe(viewport.clientWidth);
  },
};

export const CompoundWorkdir: Story = {
  args: {
    entries: [
      prompt,
      {
        ...command,
        outcome: undefined,
        values: [
          {
            kind: "reads",
            verb: "Read",
            reads: [{ path: "../runtime/build.py", ranges: ["791:820"] }],
            workdir: "codex-rs",
          },
          {
            kind: "op",
            verb: "Ran",
            code: "git status -sb | head -8",
            lang: "bash",
            workdir: "codex-rs",
          },
          {
            kind: "op",
            verb: "Ran",
            batchExit: true,
            exitCode: 0,
            duration: 132,
            workdir: "codex-rs",
          },
        ],
      },
      reply,
    ],
  },
  async play({ canvas, canvasElement }) {
    const dirs = canvas.getAllByText("codex-rs");
    await expect(dirs).toHaveLength(2);
    const timing = canvas.getByText("132ms");
    if (canvasElement.clientWidth >= 640) {
      const file = canvas.getByText(/791:820/);
      for (const [label, dir] of [
        [file, dirs[0]],
        [timing, dirs[1]],
      ]) {
        const bounds = label.getBoundingClientRect();
        const mid = dir.getBoundingClientRect().top + dir.offsetHeight / 2;
        await expect(mid).toBeGreaterThan(bounds.top);
        await expect(mid).toBeLessThan(bounds.bottom);
      }
    }
  },
};

export const PendingCompoundCommand: Story = {
  beforeEach() {
    const previous = preferences.eventLabels;
    preferences.eventLabels = true;
    return () => {
      preferences.eventLabels = previous;
    };
  },
  args: {
    entries: [
      prompt,
      {
        ...command,
        running: true,
        outcome: undefined,
        values: [
          {
            kind: "op",
            verb: "Ran",
            code: "rustfmt --edition 2024 src/lib.rs",
            lang: "bash",
            duration: 180,
          },
          {
            kind: "op",
            verb: "Running",
            code: "cargo check -p codex-app-server --lib",
            lang: "bash",
            running: true,
            tail: ["Checking codex-core v0.180.0", "Checking codex-app-server v0.180.0"],
            tailOmitted: 826,
          },
          { kind: "op", verb: "Stage", code: "src/lib.rs", lang: "text", pending: true },
          {
            kind: "op",
            verb: "Commit",
            code: "refactor(protocol): move parsing to Rust",
            lang: "text",
            pending: true,
          },
          { kind: "op", verb: "Run", code: "git status -s", lang: "bash", pending: true },
        ],
      },
    ],
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Ran")).toBeVisible();
    await expect(canvas.getByText("Running")).toBeVisible();
    await expect(canvas.getByText("Stage")).toBeVisible();
    await expect(canvas.getByText("Commit")).toBeVisible();
    await expect(canvas.getByText("running")).toBeVisible();
  },
};
export const FoldedInspection: Story = {
  args: {
    entries: [
      prompt,
      thought,
      {
        ...command,
        outcome: undefined,
        values: [
          { kind: "op", verb: "Read", label: "notes.md" },
          { kind: "op", verb: "Search", label: "thread" },
          { kind: "op", verb: "Ran", batchExit: true, exitCode: 0, duration: 37 },
        ],
      },
      reply,
    ],
  },
  async play({ canvas, userEvent }) {
    const summary = canvas.getByText(/1 read step · 1 search step/);
    await userEvent.click(summary);
    await expect(summary.closest("details")).toHaveAttribute("open");
  },
};
const tools: Entry[] = [
  {
    ...command,
    outcome: undefined,
    values: [{ kind: "op", verb: "Skill", code: "commit", exitCode: 0 }],
  },
  {
    ...command,
    seq: 4,
    itemId: "list",
    outcome: undefined,
    values: [{ kind: "op", verb: "List", code: "src", exitCode: 0 }],
  },
  {
    ...command,
    seq: 5,
    itemId: "run-tests",
    outcome: undefined,
    values: [{ kind: "op", verb: "Ran", code: "bun test", exitCode: 0 }],
  },
];
function toolStory(mode: typeof preferences.tools): Story {
  return {
    args: { entries: [prompt, ...tools, reply] },
    beforeEach() {
      const previous = preferences.tools;
      preferences.tools = mode;
      return () => {
        preferences.tools = previous;
      };
    },
    async play({ canvas }) {
      if (mode === "expanded") await expect(canvas.getByText("commit")).toBeVisible();
      else
        await expect(
          canvas.getByText(mode === "auto" ? "1 skill step · 1 list step" : "3 tool calls"),
        ).toBeVisible();
    },
  };
}
export const AutoTools = toolStory("auto");
export const CompactTools = toolStory("compact");
export const ExpandedTools = toolStory("expanded");

export const ShellChanges: Story = {
  args: {
    entries: [
      prompt,
      {
        ...command,
        values: [
          ...(command.values ?? []),
          {
            kind: "op",
            verb: "Edit",
            effect: true,
            path: "src/reconnect.ts",
            label: "+1 −1",
            capture: { itemId: "run", path: "/work/mekugi/src/reconnect.ts" },
            observers: ["bun run check"],
          },
          {
            kind: "op",
            verb: "Create",
            effect: true,
            path: "src/report.json",
            label: "+2 −0",
            capture: { itemId: "run", path: "/work/mekugi/src/report.json" },
          },
        ],
      },
      reply,
    ],
  },
  async play({ canvas, canvasElement }) {
    const [commandGap, editGap] = Array.from(
      canvasElement.querySelectorAll('[data-ai-element="tool"]'),
      (row) => {
        const icon = row.querySelector("svg")!.getBoundingClientRect();
        return row.querySelector("code, .path")!.getBoundingClientRect().left - icon.right;
      },
    );
    await expect(commandGap).toBe(editGap);
    await expect(canvas.getByText("Observed by 2 commands")).toBeVisible();
    await expect(canvas.getByText("src/report.json")).toBeVisible();
  },
};

export const FailedActivity: Story = {
  args: { entries: [prompt, command, reply] },
  async play({ canvas }) {
    const failed = canvas.getByText("Expected visible thread list.").closest("[data-entry]");
    await expect(failed).toBeVisible();
    await expect(failed).toHaveTextContent("bun test");
  },
};
export const HookFailure: Story = {
  args: {
    entries: [
      prompt,
      {
        position: 3,
        seq: 3,
        kind: "hook",
        text: "Post-turn hook",
        values: [
          {
            kind: "hook",
            hook: { event: "Stop", status: "failed", name: "check-receipts" },
            body: "No receipt for staged changes.",
            failed: true,
            tail: ["No receipt for staged changes."],
          },
        ],
      },
      reply,
    ],
  },
  async play({ canvas }) {
    await expect(canvas.getByText("failed", { exact: true })).toBeVisible();
  },
};
export const AgentHandoff: Story = {
  args: {
    entries: [
      prompt,
      {
        position: 3,
        seq: 3,
        kind: "traffic",
        traffic: {
          kind: "start",
          from: "/root",
          to: "/root/check",
          detail: "Verify reconnect behavior.",
        },
        text: "Verify reconnect behavior.",
        assignment: true,
        assignmentTo: "/root/check",
        assignmentText: "Verify reconnect behavior.",
      },
      reply,
    ],
  },
  async play({ canvas }) {
    await expect(canvas.getAllByText(/Verify reconnect behavior/)[0]).toBeVisible();
  },
};

export const ScrubberJumpToStart: Story = {
  args: {
    entries: [
      {
        position: 1,
        seq: 1,
        turn: 1,
        turnId: "t1",
        text: [
          "FIRST_LINE_MARKER: Start of a tall opening prompt.",
          ...Array.from(
            { length: 65 },
            (_, i) => `Line ${i + 2}: detailed context for the opening message.`,
          ),
          "LAST_LINE_MARKER: End of the tall opening prompt.",
        ].join("\n\n"),
      },
      {
        position: 2,
        seq: 2,
        turnId: "t1",
        kind: "final",
        text: [
          "SECOND_MARKER: Start of a tall answer.",
          ...Array.from({ length: 45 }, (_, i) => `Answer line ${i + 2} for verification.`),
        ].join("\n\n"),
      },
      ...Array.from({ length: 14 }, (_, idx): Entry[] => {
        const turn = idx + 2;
        const base = turn * 2 - 1;
        return [
          {
            position: base,
            seq: base,
            turn,
            turnId: `t${turn}`,
            text: `Follow-up prompt ${turn}.`,
          },
          {
            position: base + 1,
            seq: base + 1,
            turnId: `t${turn}`,
            kind: "final",
            text: `Reply ${turn} with enough text to scroll.`,
          },
        ];
      }).flat(),
    ],
  },
  async play({ canvasElement }) {
    const host = canvasElement.querySelector<HTMLElement>(".thread-content")!;
    host.style.height = "600px";
    const scroller = canvasElement.querySelector<HTMLElement>(".transcript-scroller")!;
    scroller.scrollTop = scroller.scrollHeight;
    const track = canvasElement.querySelector<HTMLElement>(".tick-track")!;
    await expect(track).toBeVisible();
    // Start pinned at the bottom of a virtualized (>24 segment) transcript.
    await waitFor(() => expect(scroller.scrollTop).toBeGreaterThan(200));

    // Jump to the first landmark via Home key (windowed scrubber hides tick 0 when at bottom).
    track.focus();
    track.dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true }));

    // Wait past any smooth scroll / jump settle guard timer.
    await new Promise((r) => setTimeout(r, 850));

    // The first message's top must be at the top of the viewport, not scrolled to its middle.
    const firstRow = scroller.querySelector<HTMLElement>('[data-entry="1"]')!;
    await expect(firstRow).toBeVisible();
    const viewTop = scroller.getBoundingClientRect().top;
    const rowTop = firstRow.getBoundingClientRect().top;
    await expect(scroller.scrollTop).toBeLessThanOrEqual(32);
    await expect(rowTop - viewTop).toBeGreaterThanOrEqual(-4);
    await expect(rowTop - viewTop).toBeLessThanOrEqual(48);

    // Click the second tick (a tall answer) and verify it also lands at its start.
    const secondTick = canvasElement.querySelector<HTMLElement>('[data-tick-index="1"]')!;
    await expect(secondTick).toBeVisible();
    const sRect = secondTick.getBoundingClientRect();
    const sx = sRect.left + sRect.width / 2;
    const sy = sRect.top + sRect.height / 2;
    secondTick.dispatchEvent(
      new PointerEvent("pointerdown", {
        bubbles: true,
        button: 0,
        pointerId: 1,
        pointerType: "mouse",
        clientX: sx,
        clientY: sy,
      }),
    );
    await new Promise((r) => setTimeout(r, 40));
    secondTick.dispatchEvent(
      new PointerEvent("pointerup", {
        bubbles: true,
        button: 0,
        pointerId: 1,
        pointerType: "mouse",
        clientX: sx,
        clientY: sy,
      }),
    );
    await new Promise((r) => setTimeout(r, 850));

    const secondRow = scroller.querySelector<HTMLElement>('[data-entry="2"]')!;
    await expect(secondRow).toBeVisible();
    const secondTop = secondRow.getBoundingClientRect().top - viewTop;
    await expect(secondTop).toBeGreaterThanOrEqual(0);
    await expect(secondTop).toBeLessThanOrEqual(48);

    // Click the first tick directly (pointerdown + pointerup) and verify it lands at start.
    const firstTick = canvasElement.querySelector<HTMLElement>('[data-tick-index="0"]')!;
    const fRect = firstTick.getBoundingClientRect();
    const fx = fRect.left + fRect.width / 2;
    const fy = fRect.top + fRect.height / 2;
    firstTick.dispatchEvent(
      new PointerEvent("pointerdown", {
        bubbles: true,
        button: 0,
        pointerId: 2,
        pointerType: "mouse",
        clientX: fx,
        clientY: fy,
      }),
    );
    await new Promise((r) => setTimeout(r, 40));
    firstTick.dispatchEvent(
      new PointerEvent("pointerup", {
        bubbles: true,
        button: 0,
        pointerId: 2,
        pointerType: "mouse",
        clientX: fx,
        clientY: fy,
      }),
    );
    await new Promise((r) => setTimeout(r, 850));
    await expect(scroller.scrollTop).toBeLessThanOrEqual(32);

    // Manual scrolling afterward must not be snapped back.
    scroller.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: 200 }));
    scroller.scrollTop = 300;
    await new Promise((r) => setTimeout(r, 200));
    await expect(scroller.scrollTop).toBe(300);
  },
};
