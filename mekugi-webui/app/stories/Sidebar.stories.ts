import type { Meta, StoryObj } from "@storybook/svelte-vite";
import SidebarFixture from "./SidebarFixture.svelte";

const now = Date.now();
const thread = {
  id: "selected",
  title: "Restore the session list",
  workspace: "/projects/atlas",
  updated: now - 60000,
  status: {},
};
const meta = {
  title: "Workspace/Sidebar",
  component: SidebarFixture,
  args: {
    machine: "Studio laptop",
    selected: thread.id,
    status: "ready",
    workspaceList: false,
    threads: [
      thread,
      {
        ...thread,
        id: "working",
        title: "Build the release",
        status: { running: true },
        updated: now,
      },
      {
        ...thread,
        id: "attention",
        title: "Review permissions",
        workspace: "/tools/atlas",
        waiting: 1,
        updated: now - 7200000,
      },
      {
        ...thread,
        id: "alert",
        title: "Recover the workspace after a disconnected session",
        status: { alert: true },
        updated: now - 86400000,
      },
      { id: "unknown", title: "Scratch notes", status: {} },
    ],
  },
} satisfies Meta<typeof SidebarFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Threads: Story = {};
export const Workspaces: Story = { args: { workspaceList: true } };
export const LastKnown: Story = { args: { status: "offline" } };
export const Empty: Story = { args: { threads: [] } };
export const Loading: Story = { args: { threads: [], status: "loading" } };
export const ListFailed: Story = { args: { status: "failed" } };
export const NoMachines: Story = { args: { status: "unconfigured" } };
