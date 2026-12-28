import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { fn } from "storybook/test";
import Notifications from "../src/lib/Notifications.svelte";
import type { AttentionItem } from "../src/lib/attention";
import type { UndoItem } from "../src/lib/undo.svelte";

const items: AttentionItem[] = [
  {
    key: "release",
    machine: "Studio",
    href: "#machine=studio&thread=release",
    title: "Publish the connector release",
    kind: "approval",
    label: "Remote write approval",
  },
  {
    key: "packages",
    machine: "Builder",
    href: "#machine=builder&thread=packages",
    title: "Build Linux packages",
    kind: "question",
    label: "Question",
    detail: "Which architectures should we publish?",
  },
];

const undos: UndoItem[] = [
  {
    id: "undo-archive",
    targetKey: "thread:studio:release",
    label: "Thread archived",
    title: "Publish the connector release",
    machine: "Studio",
    icon: "archive",
    durationMs: 5000,
  },
  {
    id: "undo-delete",
    targetKey: "thread:builder:packages",
    label: "Thread deleted",
    title: "Build Linux packages",
    machine: "Builder",
    icon: "delete",
    durationMs: 5000,
  },
];

const meta = {
  title: "Workspace/Notifications",
  component: Notifications,
  args: { items, onclear: fn(), onundo: fn() },
} satisfies Meta<typeof Notifications>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Pending: Story = {};
export const Single: Story = { args: { items: items.slice(0, 1) } };
export const UndoActions: Story = {
  args: { items: [], undos, undoPaused: true },
};
export const UndoWithAttention: Story = {
  args: { items: items.slice(0, 1), undos: undos.slice(0, 1), undoPaused: true },
};
export const Blocked: Story = {
  args: { items: [], error: "Allow notifications in your browser’s site settings." },
};
export const Many: Story = {
  args: {
    items: Array.from({ length: 16 }, (_, i) => ({
      ...items[i % 2],
      title: "Verify the published connector and application packages for release " + (i + 1),
      key: "check" + i,
      href: "#machine=studio&thread=check" + i,
    })),
  },
};
