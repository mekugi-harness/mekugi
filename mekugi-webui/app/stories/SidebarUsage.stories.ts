import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, userEvent } from "storybook/test";
import SidebarFixture from "./SidebarFixture.svelte";

const now = Date.now();
const nowSec = Math.floor(now / 1000);

const thread = {
  id: "selected",
  title: "Restore the session list",
  workspace: "/projects/atlas",
  updated: now - 60000,
  status: {},
};

const meta = {
  title: "Workspace/Sidebar Usage",
  component: SidebarFixture,
  args: {
    machine: "arch-dev",
    extraMachines: ["mac-mini", "oracle-us"],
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
    ],
    usage: {
      providers: [
        {
          id: "codex",
          label: "Codex",
          kind: "codex",
          windows: [
            { label: "5h", usedPercent: 18, resetsAt: nowSec + 1 * 3600 + 32 * 60 },
            { label: "Weekly", usedPercent: 41, resetsAt: nowSec + 3 * 86400 + 6 * 3600 },
          ],
        },
        {
          id: "agy",
          label: "Antigravity",
          kind: "agy",
          windows: [
            { label: "5h", usedPercent: 28, resetsAt: nowSec + 2 * 3600 + 15 * 60 },
            { label: "Weekly", usedPercent: 32, resetsAt: nowSec + 4 * 86400 + 12 * 3600 },
          ],
        },
      ],
    },
  },
} satisfies Meta<typeof SidebarFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const CodexAndAntigravity: Story = {
  async play({ canvas }) {
    await expect(canvas.getByLabelText("Usage limits")).toBeVisible();
    await expect(canvas.getByText("Codex")).toBeVisible();
    const toggle = canvas.getByRole("button", { name: "Show all usage limits" });
    await expect(canvas.getByRole("img", { name: "Provider 1 of 2" })).toBeVisible();
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await userEvent.hover(toggle);
    await expect(canvas.getByText("Antigravity")).toBeVisible();
    await expect(canvas.getByText("82%")).toBeVisible();
    await expect(canvas.getByText("72%")).toBeVisible();
    await expect(canvas.getByText(/1h 3[12]m/)).toBeVisible();
    await expect(canvas.getByText(/3d [56]h/)).toBeVisible();
    await userEvent.unhover(toggle);
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
  },
};

export const FourProviders: Story = {
  args: {
    usage: {
      providers: [
        { ...meta.args.usage.providers[0], windows: meta.args.usage.providers[0].windows.slice(1) },
        { ...meta.args.usage.providers[1], label: "Gemini Models" },
        {
          id: "claude",
          kind: "agy",
          label: "Claude and GPT models",
          windows: [{ label: "Weekly", usedPercent: 100, resetsAt: nowSec + 2 * 86400 }],
        },
        { ...meta.args.usage.providers[1], id: "gemini", kind: "gemini", label: "Gemini" },
      ],
    },
  },
  async play({ canvas }) {
    const toggle = canvas.getByRole("button", { name: "Show all usage limits" });
    await expect(canvas.getByRole("img", { name: "Provider 1 of 4" })).toBeVisible();
    await userEvent.hover(toggle);
    await expect(canvas.getAllByRole("progressbar")).toHaveLength(6);
  },
};

export const SingleProvider: Story = {
  async play({ canvas }) {
    await expect(canvas.queryByRole("button", { name: "Show all usage limits" })).toBeNull();
  },
  args: {
    extraMachines: [],
    usage: {
      providers: [
        {
          id: "codex",
          label: "Codex",
          kind: "codex",
          windows: [
            { label: "5h", usedPercent: 18, resetsAt: nowSec + 1 * 3600 + 32 * 60 },
            { label: "Weekly", usedPercent: 42, resetsAt: nowSec + 3 * 86400 + 6 * 3600 },
          ],
        },
      ],
    },
  },
};

export const WarningAndCritical: Story = {
  args: {
    usage: {
      providers: [
        {
          id: "codex",
          label: "Codex",
          kind: "codex",
          windows: [
            { label: "5h", usedPercent: 96, resetsAt: nowSec + 42 * 60 },
            { label: "Weekly", usedPercent: 82, resetsAt: nowSec + 2 * 86400 },
          ],
        },
        {
          id: "agy",
          label: "Antigravity",
          kind: "agy",
          windows: [
            { label: "5h", usedPercent: 100, resetsAt: nowSec + 2 * 3600 + 15 * 60 },
            { label: "Weekly", usedPercent: 64, resetsAt: nowSec + 4 * 86400 },
          ],
        },
      ],
    },
  },
};

export const WithoutResetTimes: Story = {
  args: {
    usage: {
      providers: [
        {
          id: "codex",
          label: "Codex",
          kind: "codex",
          windows: [
            { label: "5h", usedPercent: 25 },
            { label: "Weekly", usedPercent: 50 },
          ],
        },
      ],
    },
  },
};

export const StaleAndMixedLoading: Story = {
  args: {
    status: "offline",
    usage: {
      providers: [
        {
          id: "codex",
          label: "Codex",
          kind: "codex",
          stale: true,
          windows: [
            { label: "5h", usedPercent: 35, resetsAt: nowSec + 3 * 3600 },
            { label: "Weekly", usedPercent: 51, resetsAt: nowSec + 5 * 86400 },
          ],
        },
        {
          id: "agy",
          label: "Antigravity",
          kind: "agy",
          loading: true,
          windows: [],
        },
      ],
    },
  },
};

export const Loading: Story = {
  args: {
    usage: {
      loading: true,
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByLabelText("Loading usage limits")).toBeVisible();
  },
};

export const UnsupportedProvider: Story = {
  args: {
    usage: {
      providers: [],
    },
  },
  async play({ canvas }) {
    await expect(canvas.queryByLabelText("Usage limits")).not.toBeInTheDocument();
  },
};

export const GeminiCooldown: Story = {
  args: {
    usage: {
      providers: [
        {
          id: "gemini",
          label: "Gemini",
          kind: "gemini",
          windows: [
            { label: "5h", usedPercent: 100, resetsAt: nowSec + 24 * 60 },
            { label: "Weekly", usedPercent: 45, resetsAt: nowSec + 2 * 86400 + 18 * 3600 },
          ],
        },
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("0%")).toBeVisible();
    await expect(canvas.getByText("55%")).toBeVisible();
  },
};

export const GeminiMultiAccount: Story = {
  args: {
    usage: {
      providers: [
        {
          id: "codex",
          label: "Codex",
          kind: "codex",
          windows: [
            { label: "5h", usedPercent: 18, resetsAt: nowSec + 1 * 3600 + 32 * 60 },
            { label: "Weekly", usedPercent: 41, resetsAt: nowSec + 3 * 86400 + 6 * 3600 },
          ],
        },
        {
          id: "gemini:dev-example-com",
          label: "dev@example.com",
          kind: "gemini",
          windows: [
            { label: "5h", usedPercent: 15, resetsAt: nowSec + 2 * 3600 + 5 * 60 },
            { label: "Weekly", usedPercent: 25, resetsAt: nowSec + 5 * 86400 },
          ],
        },
        {
          id: "gemini:backup-example-com",
          label: "backup@example.com",
          kind: "gemini",
          windows: [
            { label: "5h", usedPercent: 84, resetsAt: nowSec + 45 * 60 },
            { label: "Weekly", usedPercent: 50, resetsAt: nowSec + 5 * 86400 },
          ],
        },
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByLabelText("Usage limits")).toBeVisible();
    await userEvent.hover(canvas.getByLabelText("Usage limits"));
    await expect(canvas.getByText("dev@example.com")).toBeVisible();
    await expect(canvas.getByText("backup@example.com")).toBeVisible();
    await expect(canvas.getByText("85%")).toBeVisible();
    await expect(canvas.getByText("16%")).toBeVisible();
    await expect(
      document.body.querySelectorAll('svg[data-brand="gemini"]').length,
    ).toBeGreaterThanOrEqual(2);
  },
};
