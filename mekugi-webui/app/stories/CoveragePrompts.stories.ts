import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import Prompt from "../src/lib/Prompt.svelte";
import type { Approval, QuestionCall } from "../src/lib/protocol";

const command: Approval = {
  id: "approval-command",
  requestId: 1,
  method: "item/commandExecution/requestApproval",
  threadId: "preview",
  title: "Approve shell command",
  subject: "git status --short",
  details: ["Read the working-tree status before summarizing changes."],
  choices: [
    { id: 0, label: "Allow once", decision: "accept" },
    { id: 1, label: "Allow for this session", decision: "acceptForSession" },
    { id: 2, label: "Deny", decision: "decline", deny: true },
  ],
};
const question: QuestionCall = {
  id: "question-release",
  requestId: 2,
  threadId: "preview",
  blocking: true,
  questions: [
    {
      id: "scope",
      header: "Release scope",
      question: "Which scope should be included?",
      options: [
        {
          label: "Connector only",
          description: "Keep all other exports intact.",
          recommended: true,
          preview: {
            kind: "text",
            text: "## Connector only\n\nOnly the connector package changes.",
          },
        },
        { label: "Entire workspace", description: "Include both clients." },
      ],
    },
    {
      id: "note",
      header: "Release note",
      question: "What should the release note say?",
    },
  ],
};

const meta = {
  title: "Coverage/Approvals and questions",
  component: Prompt,
  args: { item: command, onquestion: fn(), onprevious: fn(), onnext: fn() },
} satisfies Meta<typeof Prompt>;
export default meta;
type Story = StoryObj<typeof meta>;

export const CommandApproval: Story = {
  async play({ canvas }) {
    await expect(canvas.getByRole("heading", { name: command.title })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Allow for this session" })).toBeEnabled();
  },
};
const mcpApproval: Approval = {
  ...command,
  id: "approval-mcp",
  method: "mcpServer/elicitation/request",
  title: "Approve MCP tool: work:update_status",
  subject: JSON.stringify({ status: "done" }, null, 2),
  details: ['Allow the work MCP server to run tool "update_status"?'],
  choices: [
    { id: 0, label: "Allow once", decision: "accept" },
    { id: 1, label: "Decline", decision: "decline" },
  ],
};

export const McpToolApproval: Story = {
  args: { item: mcpApproval },
  async play({ canvas }) {
    await expect(canvas.getByRole("heading", { name: /work:update_status/ })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Allow once" })).toBeEnabled();
    await expect(canvas.getByRole("button", { name: "Decline" })).toBeEnabled();
  },
};
export const LongMcpToolApproval: Story = {
  args: {
    item: {
      ...mcpApproval,
      subject: JSON.stringify(
        {
          evidence: "Checked the release build and verified the package contents. ".repeat(120),
          status: "done",
        },
        null,
        2,
      ),
    },
  },
  async play({ canvas }) {
    const payload = canvas.getByRole("code").parentElement!;
    const decline = canvas.getByRole("button", { name: "Decline" });
    expect(decline.getBoundingClientRect().bottom).toBeLessThan(window.innerHeight);
    expect(payload.scrollHeight).toBeGreaterThan(payload.clientHeight);
    payload.scrollTop = payload.scrollHeight;
    expect(payload.scrollTop).toBeGreaterThan(0);
    payload.scrollTop = 0;
  },
};

export const FileApproval: Story = {
  args: {
    item: {
      ...command,
      id: "approval-file",
      method: "item/fileChange/requestApproval",
      title: "Review file edits",
      subject: "docs/connection.md\nREADME.md",
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText(/docs\/connection.md/)).toBeVisible();
  },
};
export const ShellGuardApproval: Story = {
  args: {
    item: {
      ...command,
      id: "approval-shell-guard",
      method: "shellGuard/requestApproval",
      title: "Review guarded shell access",
      subject: "head -n 3 /work/private/notes.txt",
    },
  },
  async play({ canvas }) {
    await expect(
      canvas.getByRole("heading", { name: "Review guarded shell access" }),
    ).toBeVisible();
  },
};
export const HookTrust: Story = {
  args: {
    item: {
      id: "approval-hook",
      method: "hooks/trust",
      key: "fixture-hook",
      currentHash: "fixture-1",
      threadId: "preview",
      title: "Trust workspace hook?",
      subject: "printf 'build complete\\n'",
      details: ["The workspace changed this hook after your last review."],
      choices: command.choices,
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText(/workspace changed this hook/)).toBeVisible();
  },
};
export const UnavailableApproval: Story = {
  args: { unavailable: true },
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Allow once" })).toBeDisabled();
  },
};
export const DenialReason: Story = {
  args: { item: { ...command, id: "approval-denial" } },
  async play({ canvas, userEvent }) {
    await userEvent.click(canvas.getByRole("button", { name: "Deny" }));
    await expect(
      canvas.getByRole("textbox", { name: "Reason for denial (optional)" }),
    ).toBeVisible();
  },
};
export const MultipleQuestions: Story = {
  args: { item: question, total: 2 },
  async play({ canvas }) {
    await expect(canvas.getByText("1 of 2")).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Next question" })).toBeEnabled();
    await expect(canvas.getByRole("radio", { name: /Connector only/ })).toBeChecked();
  },
};
export const WrittenAnswer: Story = {
  args: {
    item: { ...question, id: "question-written" },
    total: 2,
    position: 1,
    questionIndex: 1,
  },
  async play({ canvas }) {
    await expect(canvas.getByText("2 of 2")).toBeVisible();
    await expect(canvas.getByRole("textbox")).toBeVisible();
  },
};
export const SecretLocalOnly: Story = {
  args: {
    item: {
      ...question,
      id: "question-secret",
      secretBlocked: true,
      questions: [
        {
          id: "token",
          header: "Access token",
          question: "Enter the access token.",
          isSecret: true,
        },
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText(/Secret prompts can only be answered locally/)).toBeVisible();
    await expect(canvas.queryByRole("textbox")).not.toBeInTheDocument();
  },
};
export const QuestionFigurePreview: Story = {
  args: {
    item: {
      id: "question-figure-preview",
      requestId: 3,
      threadId: "preview",
      blocking: false,
      questions: [
        {
          id: "delivery",
          header: "Delivery",
          question: "Which rollout strategy should we pick?",
          options: [
            {
              label: "Direct",
              description: "Lowest tail latency",
              recommended: true,
              preview: {
                kind: "figure",
                figure: JSON.stringify({
                  type: "bar",
                  version: 1,
                  title: "P95 latency",
                  unit: "ms",
                  items: [
                    { label: "Direct", value: 42 },
                    { label: "Queued", value: 120 },
                    { label: "Batch", value: 260 },
                  ],
                }),
              },
            },
            {
              label: "Text only",
              description: "Compare with plain text",
              preview: { kind: "text", text: "Plain text fallback." },
            },
          ],
        },
      ],
    },
    total: 1,
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("region", { name: "Preview figure" })).toBeVisible();
    await expect(canvas.getByText("P95 latency")).toBeVisible();
    await expect(canvas.getByText("42 ms")).toBeVisible();
  },
};

export const QuestionViewPreview: Story = {
  args: {
    item: {
      ...question,
      blocking: false,
      questions: [
        {
          id: "capacity",
          header: "Workers",
          question: "Which capacity should we reserve?",
          options: [
            {
              label: "Standard",
              recommended: true,
              preview: {
                kind: "figure",
                figure: JSON.stringify({
                  type: "ui",
                  version: 1,
                  state: { workers: 4 },
                  nodes: [
                    {
                      kind: "Slider",
                      props: {
                        label: "Workers",
                        min: 1,
                        max: 8,
                        value: { ref: "workers" },
                        onChange: "workers",
                      },
                    },
                    {
                      kind: "Metric",
                      props: {
                        label: "Estimated time",
                        value: { op: "/", args: [120, { ref: "workers" }] },
                        unit: "s",
                      },
                    },
                  ],
                }),
              },
            },
            { label: "Maximum", description: "Reserve all eight workers." },
          ],
        },
      ],
    },
    total: 1,
  },
  async play({ canvas }) {
    await expect(canvas.getByText("30 s")).toBeVisible();
    await expect(canvas.queryByRole("slider")).not.toBeInTheDocument();
  },
};
