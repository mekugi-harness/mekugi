import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import type { Listed } from "../src/lib/protocol";
import CoverageMachineFixture from "./CoverageMachineFixture.svelte";

const threads: Listed[] = [
  {
    id: "1",
    title: "Compare connector releases",
    workspace: "/work/mekugi",
    status: { running: true },
  },
  {
    id: "2",
    title: "Approval needed for deployment",
    workspace: "/work/ops",
    status: {},
    waiting: 1,
  },
  {
    id: "3",
    title: "Repair disconnect handling",
    workspace: "/work/mekugi",
    status: { alert: true, failure: "failed" },
  },
  { id: "4", title: "Review draft", workspace: "/work/notes", status: {} },
];

const meta = {
  title: "Coverage/Machine workbench",
  component: CoverageMachineFixture,
  args: { threads },
  tags: ["webui-only"],
  argTypes: {
    connection: {
      control: "select",
      options: [
        "open",
        "connecting",
        "reconnecting",
        "lost",
        "required",
        "incompatible",
        "disconnected",
      ],
    },
  },
} satisfies Meta<typeof CoverageMachineFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const AllMachines: Story = {
  args: { allMachines: true },
  async play({ canvas }) {
    await expect(await canvas.findByRole("link", { name: /Prepare release/ })).toHaveAttribute(
      "href",
      "#machine=build&thread=release&scope=all",
    );
    await expect(
      canvas.getByRole("link", { name: /Compare connector releases/ }),
    ).toHaveTextContent("Studio laptop");
  },
};
export const Activity: Story = {
  async play({ canvas }) {
    await expect(canvas.getByRole("heading", { name: "Studio laptop" })).toBeVisible();
    await expect(canvas.getByRole("link", { name: /Compare connector releases/ })).toBeVisible();
    await expect(
      canvas.getByRole("link", { name: /Approval needed for deployment/ }),
    ).toBeVisible();
    await expect(canvas.getByRole("link", { name: /Repair disconnect handling/ })).toBeVisible();
  },
};
export const NoThreads: Story = {
  args: { threads: [] },
  async play({ canvas }) {
    await expect(canvas.getByRole("heading", { name: "No open threads" })).toBeVisible();
  },
};
export const LoadingThreads: Story = {
  args: { threads: [], refreshing: true },
  async play({ canvas }) {
    await expect(canvas.getByLabelText("Loading threads")).toBeVisible();
  },
};
export const FailedThreadList: Story = {
  args: { listError: true },
  async play({ canvas }) {
    await expect(canvas.getByRole("alert")).toHaveTextContent("Couldn’t load all threads");
    await expect(canvas.getByRole("link", { name: /Review draft/ })).toBeVisible();
  },
};
export const Connecting: Story = {
  args: { connection: "connecting", threads: [] },
  async play({ canvas }) {
    await expect(
      canvas.getByRole("heading", { name: "Connecting to Studio laptop" }),
    ).toBeVisible();
  },
};
export const ReconnectingWithCachedThreads: Story = {
  args: { connection: "reconnecting" },
  async play({ canvas }) {
    await expect(canvas.getByRole("heading", { name: "Restoring the connection" })).toBeVisible();
    await expect(canvas.getByRole("heading", { name: "Last known threads" })).toBeVisible();
    await expect(canvas.queryByRole("link", { name: /Review draft/ })).not.toBeInTheDocument();
  },
};
export const UnreachableConnector: Story = {
  args: { connection: "lost", threads: [] },
  async play({ canvas }) {
    await expect(canvas.getByText(/Check the connector address/)).toBeVisible();
  },
};
export const RejectedToken: Story = {
  args: { connection: "required" },
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Replace token" })).toBeVisible();
  },
};
export const IncompatibleProtocol: Story = {
  args: { connection: "incompatible", threads: [] },
  async play({ canvas }) {
    await expect(canvas.getByText(/different protocol versions/)).toBeVisible();
  },
};
export const DisconnectedSessionServer: Story = {
  args: { connection: "disconnected" },
  async play({ canvas }) {
    await expect(canvas.getByText(/session server disconnected/)).toBeVisible();
  },
};
export const WorkspaceFilter: Story = {
  args: { workspace: "/work/mekugi" },
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Clear workspace filter" })).toBeVisible();
    await expect(canvas.queryByRole("link", { name: /Review draft/ })).not.toBeInTheDocument();
  },
};
export const QuickSwitcher: Story = {
  args: { switcher: true },
  async play({ canvas }) {
    await expect(canvas.getByRole("combobox")).toEqual(document.activeElement);
    await expect(canvas.getByRole("option", { name: /Prepare release/ })).toBeInTheDocument();
    await expect(canvas.getByRole("option", { name: /Manage machines/ })).toBeInTheDocument();
  },
};
