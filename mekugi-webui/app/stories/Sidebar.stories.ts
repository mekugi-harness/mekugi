import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, within } from "storybook/test";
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
export const MobileHome: Story = {
  args: { mobileHome: true, workspaceList: true, extraMachines: ["Build server"] },
};
export const ThreadActions: Story = {
  tags: ["webui-only"],
  args: { actions: true },
  async play() {
    const menu = within(await within(document.body).findByRole("menu", { name: "Thread actions" }));
    for (const name of ["Pin", "Rename", "Fork", "Archive", "Delete"])
      await expect(menu.getByRole("menuitem", { name })).toBeVisible();
  },
};
export const Sleeping: Story = {
  args: {
    wakeups: {
      selected: Math.floor(now / 1000) + 302,
      working: Math.floor(now / 1000) + 600,
      attention: Math.floor(now / 1000) + 900,
      unknown: Math.floor(now / 1000) - 1,
    },
  },
  play: async ({ canvas }) => {
    await expect(canvas.getAllByRole("link", { name: /Sleeping/ })).toHaveLength(2);
    await expect(canvas.getByRole("link", { name: /Wake-up in/ })).toHaveTextContent(/\dm \d\ds/);
    await expect(canvas.getByRole("link", { name: /Wake-up due/ })).toHaveTextContent("Due");
  },
};
export const PinnedAndUnread: Story = {
  args: {
    pinnedIds: ["attention", "unknown"],
    unreadIds: ["working", "alert"],
    wakeups: { unknown: Math.floor(now / 1000) + 600 },
  },
  async play({ canvas }) {
    const links = await canvas.findAllByRole("link");
    const titles = links.map((link) => link.textContent);
    await expect(titles).toEqual([
      expect.stringContaining("Review permissions"),
      expect.stringContaining("Build the release"),
      expect.stringContaining("Scratch notes"),
      expect.stringContaining("Recover the workspace"),
      expect.stringContaining("Restore the session list"),
    ]);
  },
};
export const AcrossMachines: Story = { args: { extraMachines: ["mac-mini"] } };
export const Workspaces: Story = { args: { workspaceList: true } };
export const WorkspacesWithWorktrees: Story = {
  args: {
    workspaceList: true,
    extraMachines: ["mac-mini"],
    threads: [
      { ...thread, id: "m1", workspace: "/home/yusing/projects/mekugi" },
      { ...thread, id: "m2", workspace: "/home/yusing/projects/mekugi/.worktrees/plane-1023" },
      {
        ...thread,
        id: "m3",
        workspace: "/home/yusing/projects/mekugi/.worktrees/local/tickets",
      },
      {
        ...thread,
        id: "m4",
        workspace: "/home/yusing/projects/mekugi/.worktrees/feat-mekugi-1021-figure-integration",
      },
      { ...thread, id: "s1", workspace: "/home/yusing/projects/scrapit" },
      {
        ...thread,
        id: "s2",
        workspace: "/home/yusing/projects/scrapit/.worktrees/dot-fast-20261220",
      },
      {
        ...thread,
        id: "u1",
        workspace: "/home/yusing/projects/netcup/seeuu/.worktrees/dot-fast-20261220",
      },
      { ...thread, id: "g1", workspace: "/home/yusing/projects/netcup/godoxy" },
      { ...thread, id: "r1", workspace: "/work/release/.worktrees/review" },
    ],
  },
};
export const LastKnown: Story = { args: { status: "offline" } };
export const Empty: Story = { args: { threads: [] } };
export const Loading: Story = { args: { threads: [], status: "loading" } };
export const ListFailed: Story = { args: { status: "failed" } };
export const NoMachines: Story = { args: { status: "unconfigured" } };
export const WorktreeBranches: Story = {
  tags: ["webui-only"],
  args: {
    machine: "arch-dev",
    selected: "wt-1",
    pinnedIds: ["wt-1", "wt-2", "wt-3"],
    threads: [
      {
        id: "wt-1",
        title: "Clean up references to removed tools",
        workspace: "/home/yusing/projects/mekugi/.worktrees/cleanup-removed-tools",
        branch: "chore/cleanup-removed-tools",
        status: { running: true },
        updated: now,
      },
      {
        id: "wt-2",
        title: "MEKUGI-1067: one Gemini connection",
        workspace: "/home/yusing/projects/mekugi/.worktrees/feat-mekugi-1067",
        branch: "feat/mekugi-1067",
        status: { running: true },
        updated: now - 120000,
      },
      {
        id: "wt-3",
        title: "Verify CD shell capture behavior",
        workspace: "/home/yusing/projects/mekugi",
        branch: "main",
        status: {},
        updated: now - 2700000,
      },
    ],
  },
};
export const WithGeminiThreads: Story = {
  tags: ["webui-only"],
  args: {
    geminiThreads: [
      {
        id: "gem-1",
        title: "Audit Gemini icons",
        workspace: "/projects/atlas",
        status: { running: true },
        updated: now,
      },
    ],
  },
  async play({ canvas }) {
    await expect(await canvas.findByText("Audit Gemini icons")).toBeVisible();
    const geminiMarks = canvas
      .getByText("Audit Gemini icons")
      .closest("li, a, button, div")
      ?.parentElement?.querySelectorAll('svg[data-brand="gemini"]');
    await expect((geminiMarks?.length ?? 0) >= 1).toBe(true);
  },
};
