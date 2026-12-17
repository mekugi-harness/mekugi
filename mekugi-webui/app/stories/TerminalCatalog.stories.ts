import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import TerminalCatalogFixture from "./TerminalCatalogFixture.svelte";
import catalog from "./terminal/catalog.json";

const meta = {
  title: "Terminal/Renderer gallery",
  component: TerminalCatalogFixture,
  args: { area: "session" },
  argTypes: { area: { table: { disable: true } } },
  tags: ["tui-only"],
} satisfies Meta<typeof TerminalCatalogFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

function groupStory(area: string, initial: string): Story {
  return {
    args: { area, fixture: initial },
    argTypes: {
      fixture: {
        control: "select",
        options: catalog.find((entry) => entry.id === area)?.frames.map((frame) => frame.id),
      },
    },
    async play({ canvas }) {
      await expect(await canvas.findByLabelText("Terminal frame output")).toBeInTheDocument();
    },
  };
}

export const SessionAndShell = groupStory("session", "native-parity-shell-dark");
export const TranscriptAndActivity = groupStory("activity", "native-roster-display-selection-0");
export const SavedChanges = groupStory("changes", "files_expanded");
export const ConversationInput = groupStory("conversation", "question-preview-wide-ansi");
export const LivePreview = groupStory("live", "preview_diff_tail");
export const DiffStyling = groupStory("diff", "source_styles_0");
export const TerminalTextAndLayout = groupStory("terminal", "markdown_table_wrapped_header");
