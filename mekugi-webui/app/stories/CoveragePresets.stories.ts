import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, within } from "storybook/test";
import ComposerPresets from "../src/lib/ComposerPresets.svelte";
import { Machine } from "../src/lib/hub.svelte";

const machine = new Machine(
  "Studio laptop",
  "https://studio.example.invalid",
  "fixture",
  "presets",
);
const meta = {
  title: "Coverage/Composer presets",
  component: ComposerPresets,
  args: {
    machine,
    thread: "preview",
    seed: "Compare the two log outputs.",
    slots: { 1: { label: "Review", input: "Review the current patch." } },
    loading: false,
    disabled: false,
    onclose: fn(),
    onrecall: fn(),
    onsaved: fn(),
  },
} satisfies Meta<typeof ComposerPresets>;
export default meta;
type Story = StoryObj<typeof meta>;

export const SavedSlots: Story = {
  async play({ args, userEvent }) {
    const dialog = within(await within(document.body).findByRole("dialog", { name: "Presets" }));
    await userEvent.click(dialog.getByRole("button", { name: "Load preset 1: Review" }));
    await expect(args.onrecall).toHaveBeenCalledWith("Review the current patch.");
    await expect(dialog.getByRole("button", { name: "Add preset 2" })).toBeEnabled();
  },
};
export const LoadingSlots: Story = {
  args: { slots: undefined, loading: true },
  async play() {
    const dialog = within(await within(document.body).findByRole("dialog", { name: "Presets" }));
    await expect(dialog.getByLabelText("Presets")).toHaveAttribute("aria-busy", "true");
  },
};
export const CouldNotReadSlots: Story = {
  args: { slots: undefined, readError: "Could not read saved presets." },
  async play() {
    const dialog = within(await within(document.body).findByRole("dialog", { name: "Presets" }));
    await expect(dialog.getByRole("alert")).toHaveTextContent("Could not read saved presets.");
  },
};
export const AddSlotFromDraft: Story = {
  async play({ userEvent }) {
    const screen = within(document.body);
    await userEvent.click(
      within(await screen.findByRole("dialog", { name: "Presets" })).getByRole("button", {
        name: "Add preset 2",
      }),
    );
    const dialog = within(await screen.findByRole("dialog", { name: "Add preset 2" }));
    await expect(
      dialog.getAllByRole("textbox").find((field) => field instanceof HTMLTextAreaElement),
    ).toHaveValue("Compare the two log outputs.");
  },
};
