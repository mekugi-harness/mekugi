import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import type { Approval, QuestionCall } from "../src/lib/protocol";
import PromptComparison from "./PromptComparison.svelte";

const shellCommand = "git tag preview";
const guardKind = "Kind: remoteWrite";
const fileReason = 'Recursively remove "/external/owned tree" and its contents?';
const questionText = "Which fixtures should I update?";
const choices: Approval["choices"] = [
  { id: 0, label: "Allow once", decision: "accept" },
  { id: 1, label: "Allow for this session", decision: "acceptForSession" },
  { id: 2, label: "Deny", decision: "decline", deny: true },
];
const command: Approval = {
  id: "compare-command",
  requestId: 108,
  method: "item/commandExecution/requestApproval",
  threadId: "preview",
  title: "Approve command",
  subject: shellCommand,
  details: ["Tag the reviewed build."],
  choices,
};
const question: QuestionCall = {
  id: "compare-question",
  threadId: "preview",
  blocking: false,
  questions: [
    {
      id: "q1",
      header: "Scope",
      question: questionText,
      options: [
        { label: "Everything", description: "Update all parser fixtures." },
        {
          label: "Changed parser",
          description: "Update only the affected fixtures.",
          preview: { kind: "text", text: "**Keep unchanged fixtures.**" },
          recommended: true,
        },
      ],
    },
  ],
};

const meta = {
  title: "Client comparison/Approvals and questions",
  component: PromptComparison,
  args: { title: command.title, item: command, fixture: "native-parity-approval-command" },
  tags: ["paired"],
  argTypes: { fixture: { table: { disable: true } } },
} satisfies Meta<typeof PromptComparison>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Command: Story = {
  async play({ canvas }) {
    await expect(canvas.getByText(shellCommand, { exact: true })).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      shellCommand,
    );
  },
};
export const GuardedShell: Story = {
  args: {
    title: "Guarded shell command",
    fixture: "native-parity-approval-guard",
    item: {
      ...command,
      id: "compare-guard",
      method: "shellGuard/requestApproval",
      title: "Approve guarded shell command",
      details: [guardKind, "Directory: /tmp/ws"],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText(guardKind, { exact: true })).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      guardKind,
    );
  },
};
export const FileChange: Story = {
  args: {
    title: "File change approval",
    fixture: "native-parity-approval-file-change",
    item: {
      ...command,
      id: "compare-file",
      method: "item/fileChange/requestApproval",
      title: "Approve file change",
      subject: "",
      details: [fileReason],
      choices: [choices[0], choices[2]],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText(fileReason, { exact: true })).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      fileReason,
    );
  },
};
export const AsyncQuestion: Story = {
  args: { title: "Async question", fixture: "native-parity-question-dock", item: question },
  async play({ canvas }) {
    await expect(canvas.getByRole("radio", { name: /Changed parser/ })).toBeChecked();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      questionText,
    );
  },
};
export const BlockingQuestion: Story = {
  args: {
    title: "Blocking question",
    fixture: "native-parity-blocking-question-preview",
    item: { ...question, id: "compare-blocking", requestId: 108, blocking: true },
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("radio", { name: /Changed parser/ })).toBeChecked();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "Changed parser [Recommended]",
    );
  },
};
