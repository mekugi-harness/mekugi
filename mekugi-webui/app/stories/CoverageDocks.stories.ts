import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, waitFor } from "storybook/test";
import { Machine } from "../src/lib/hub.svelte";
import { semantic, type RecoveryDraft } from "../src/lib/semantic.svelte";
import { SideAnswer } from "../src/lib/side-answer.svelte";
import { streams } from "../src/lib/stream.svelte";
import ThreadDocks from "../src/lib/ThreadDocks.svelte";
import type { QueuedSubmission, UserInput } from "../src/lib/protocol";

const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

const text: UserInput = {
  type: "text",
  text: "Keep the reconnect list visible.",
  text_elements: [],
};
const queue: QueuedSubmission[] = [
  {
    id: "queued-message",
    kind: "message",
    input: [text],
    clientUserMessageId: "fixture-message",
    responsesapiClientMetadata: null,
  },
  {
    id: "queued-shell",
    kind: "shellCommand",
    input: [{ ...text, text: "git status --short" }],
    clientUserMessageId: "fixture-shell",
    responsesapiClientMetadata: null,
  },
  {
    id: "queued-compact",
    kind: "compact",
    input: [{ ...text, text: "Reset context" }],
    clientUserMessageId: "fixture-compact",
    responsesapiClientMetadata: null,
  },
];
const recovery: RecoveryDraft = {
  id: "draft",
  input: [text],
  queued: false,
  error: "Connection lost before sending.",
};
const meta = {
  title: "Coverage/Thread docks",
  component: ThreadDocks,
  args: { onedit: () => {} },
  beforeEach() {
    const machine = new Machine(
      "Studio laptop",
      "https://studio.example.invalid",
      "fixture",
      "docks",
    );
    machine.connection = "lost";
    semantic.connect("preview", machine);
    const stream = streams.current;
    const previous = {
      processes: stream.processes,
      activeTurnId: stream.activeTurnId,
      roster: stream.roster,
    };
    return () => {
      semantic.release("preview", machine);
      Object.assign(stream, previous);
    };
  },
} satisfies Meta<typeof ThreadDocks>;
export default meta;
type Story = StoryObj<typeof meta>;

export const MixedQueue: Story = {
  beforeEach() {
    semantic.queued = queue;
  },
  async play({ canvas }) {
    const queued = canvas.getByRole("region", { name: "Queued messages" });
    await expect(queued).toHaveTextContent("Keep the reconnect list visible");
    await expect(queued).toHaveTextContent("git status --short");
    await expect(queued).toHaveTextContent("Reset context");
    await expect(canvas.getByRole("button", { name: "Steer queued message 1" })).toBeDisabled();
  },
};
export const ShellOnlyQueue: Story = {
  beforeEach() {
    semantic.queued = queue.slice(1, 2);
  },
  async play({ canvas }) {
    await expect(canvas.getByText("git status --short", { exact: true })).toBeVisible();
    await expect(
      canvas.queryByRole("button", { name: "Steer queued message 1" }),
    ).not.toBeInTheDocument();
  },
};
export const UnsentDraft: Story = {
  beforeEach() {
    semantic.recoveries = [recovery];
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("alert")).toHaveTextContent("Connection lost before sending");
    await expect(canvas.getByRole("button", { name: "Retry intact" })).toBeDisabled();
    await expect(canvas.getByRole("button", { name: "Discard" })).toBeEnabled();
  },
};
export const UnsentShellCommand: Story = {
  beforeEach() {
    semantic.recoveries = [{ ...recovery, input: [], shell: "git status --short" }];
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("heading", { name: "Unsent shell command" })).toBeVisible();
  },
};
export const BackgroundProcesses: Story = {
  beforeEach() {
    streams.current.processes = [
      {
        threadId: "preview",
        turnId: "turn",
        itemId: "command",
        processId: "8",
        command: "bun run dev\necho finished",
      },
      {
        threadId: "review",
        turnId: "turn",
        itemId: "log",
        processId: "9",
        command: "tail -f build.log",
      },
    ];
    streams.current.roster = {
      total: 1,
      agents: [{ thread: "review", name: "/root/review", label: "review", state: "working" }],
    };
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("heading", { name: "Active processes" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Stop tail -f build.log" })).toBeDisabled();
    const button = canvas.getByRole("button", { name: /^bun run dev/ });
    button.focus();
    const tip = await canvas.findByRole("tooltip");
    const measure = button.getBoundingClientRect.bind(button);
    let reads = 0;
    button.getBoundingClientRect = () => {
      reads++;
      return measure();
    };
    try {
      // Font loading and the initial observer delivery can still move the anchor.
      await waitFor(async () => {
        const start = reads;
        for (let i = 0; i < 4; i++) await frame();
        await expect(reads).toBe(start);
      });
      const before = tip.style.cssText;
      button.style.transform = "translateY(6px)";
      await waitFor(() => expect(tip.style.cssText).not.toBe(before));
    } finally {
      button.getBoundingClientRect = measure;
      button.style.transform = "";
      button.blur();
    }
  },
};
function sideAnswer(body = "") {
  if (!semantic.machine) throw new Error("Dock fixture machine was not mounted.");
  const answer = new SideAnswer(semantic.machine, "preview");
  answer.exchanges = [
    {
      id: 0,
      question: "What happens if the browser closes?",
      messages: body ? new Map([["answer", body]]) : new Map(),
    },
  ];
  semantic.sideAnswer = answer;
  return answer;
}

const complete = "The thread keeps running on the execution machine.";

export const SideAnswerComplete: Story = {
  beforeEach() {
    sideAnswer(complete);
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("region", { name: "Side answer" })).toHaveTextContent(
      "keeps running",
    );
    await expect(canvas.getByRole("button", { name: "Copy response" })).toBeEnabled();
  },
};

export const SideAnswerFollowUp: Story = {
  beforeEach() {
    sideAnswer(complete).exchanges.push({
      id: 1,
      question: "How do I get back to it?",
      messages: new Map([["follow-up", "Open **Sessions** and select the running thread."]]),
    });
  },
  async play({ canvas }) {
    await expect(canvas.getAllByRole("article")).toHaveLength(2);
    await expect(canvas.getByText(/2 turns/)).toBeVisible();
  },
};

export const SideAnswerPending: Story = {
  beforeEach() {
    sideAnswer().busy = true;
  },
};

export const SideAnswerStreaming: Story = {
  beforeEach() {
    sideAnswer("The thread keeps running").busy = true;
  },
  async play({ canvas }) {
    const article = canvas.getByRole("article");
    const copy = canvas.getByRole("button", { name: "Copy response" });
    await expect(copy.getBoundingClientRect().bottom).toBeLessThanOrEqual(
      article.getBoundingClientRect().bottom,
    );
  },
};

export const SideAnswerFailed: Story = {
  beforeEach() {
    sideAnswer().error = "The execution machine disconnected.";
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("alert")).toHaveTextContent("disconnected");
  },
};

export const SideAnswerClosing: Story = {
  beforeEach() {
    sideAnswer(complete).closing = true;
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Close answer" })).toBeDisabled();
  },
};

export const SideAnswerRetrying: Story = {
  beforeEach() {
    const answer = sideAnswer();
    answer.busy = true;
    answer.retryNotice = "Reconnecting to the execution machine…";
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("status")).toHaveTextContent("Reconnecting");
  },
};

export const ReadyToSteerQueue: Story = {
  async beforeEach() {
    if (!semantic.machine) throw new Error("Dock fixture machine was not mounted.");
    semantic.machine.connection = "open";
    await semantic.reviewHooks(false);
    semantic.queued = [queue[0]];
    streams.current.activeTurnId = "running-turn";
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Steer queued message 1" })).toBeEnabled();
    await expect(canvas.getByRole("button", { name: "Edit queued message 1" })).toBeEnabled();
  },
};
