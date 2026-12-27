import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { fn } from "storybook/test";
import Notifications from "../src/lib/Notifications.svelte";
import type { AttentionItem } from "../src/lib/attention";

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

const meta = {
  title: "Workspace/Notifications",
  component: Notifications,
  args: { items, onclear: fn() },
} satisfies Meta<typeof Notifications>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Pending: Story = {};
export const Single: Story = { args: { items: items.slice(0, 1) } };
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
