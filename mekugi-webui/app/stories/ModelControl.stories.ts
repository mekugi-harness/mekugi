import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, within } from "storybook/test";
import { useArgs } from "storybook/preview-api";
import ModelControl from "../src/lib/ModelControl.svelte";
import { models } from "./models";

const meta = {
  title: "Conversation/Model settings",
  component: ModelControl,
  parameters: { layout: "centered" },
  beforeEach() {
    localStorage.removeItem("mekugi:model-favorites");
    return () => {
      localStorage.removeItem("mekugi:model-favorites");
    };
  },
  args: {
    models,
    model: "atlas",
    effort: "high",
    open: true,
  },
  render(args) {
    const [, update] = useArgs();
    return {
      Component: ModelControl,
      props: {
        ...args,
        onmodel: (model: string) => update({ model, effort: "" }),
        oneffort: (effort: string) => update({ effort }),
        onfast: args.fast !== undefined ? () => update({ fast: !args.fast }) : undefined,
      },
    };
  },
  argTypes: {
    model: { control: "select", options: models.map((model) => model.id) },
    effort: { control: "select", options: ["", "low", "medium", "high"] },
  },
} satisfies Meta<typeof ModelControl>;
export default meta;
type Story = StoryObj<typeof ModelControl>;

export const Closed: Story = { args: { open: false } };
export const Compact: Story = { args: { open: false, compact: true, fast: true } };
export const Disabled: Story = { args: { open: false, disabled: true } };
export const ModelOnly: Story = { args: { model: "scribe", effort: "" } };
export const NewThread: Story = { args: { automatic: true, model: "atlas-mini", effort: "" } };
export const Standard: Story = { args: { fast: false } };
export const Fast: Story = {
  args: { fast: true },
  async play({ canvasElement }) {
    const page = within(canvasElement.ownerDocument.body);
    await expect(await page.findByRole("radio", { name: "Fast" })).toBeChecked();
    await expect(page.getByRole("radiogroup", { name: "Reasoning effort" })).toBeVisible();
  },
};
export const PhoneSheet: Story = {
  ...Fast,
  globals: { viewport: { value: "phone" } },
};

export const Favorites: Story = {
  beforeEach() {
    localStorage.setItem("mekugi:model-favorites", JSON.stringify(["mekugi:atlas"]));
    return () => {
      localStorage.removeItem("mekugi:model-favorites");
    };
  },
  async play({ canvasElement, userEvent }) {
    const page = within(canvasElement.ownerDocument.body);
    const favTab = await page.findByRole("tab", { name: "Favorite models" });
    const mekugiTab = page.getByRole("tab", { name: "Mekugi" });
    await expect(favTab).toHaveAttribute("aria-selected", "true");
    await expect(mekugiTab).toHaveAttribute("aria-selected", "false");
    const list = within(page.getByRole("radiogroup", { name: "Model" }));
    await expect(list.getByRole("radio", { name: "Atlas" })).toBeVisible();
    await expect(list.queryByRole("radio", { name: "Scribe" })).toBeNull();

    await userEvent.click(mekugiTab);
    await expect(mekugiTab).toHaveAttribute("aria-selected", "true");
    await expect(list.getByRole("radio", { name: "Scribe" })).toBeVisible();

    await userEvent.click(favTab);
    await expect(favTab).toHaveAttribute("aria-selected", "true");
  },
};

export const UnmatchedFavoritesFallback: Story = {
  args: { open: false },
  beforeEach() {
    localStorage.setItem("mekugi:model-favorites", JSON.stringify(["agy:gemini-4-neon-high"]));
    return () => {
      localStorage.removeItem("mekugi:model-favorites");
    };
  },
  async play({ canvasElement, userEvent }) {
    const page = within(canvasElement.ownerDocument.body);
    const trigger = await page.findByRole("button", { name: /Model settings:/ });
    await userEvent.click(trigger);

    const favTab = await page.findByRole("tab", { name: "Favorite models" });
    const mekugiTab = page.getByRole("tab", { name: "Mekugi" });
    // Only an unavailable provider model is starred, so default to the active provider.
    await expect(mekugiTab).toHaveAttribute("aria-selected", "true");
    await expect(favTab).toHaveAttribute("aria-selected", "false");

    // Starring a model keeps the current provider tab active instead of jumping mid-selection.
    await userEvent.click(page.getByRole("button", { name: "Star Scribe" }));
    await expect(mekugiTab).toHaveAttribute("aria-selected", "true");

    // Closing and reopening now defaults to Favorites since a matching favorite exists.
    await userEvent.keyboard("{Escape}");
    await userEvent.click(trigger);
    await expect(await page.findByRole("tab", { name: "Favorite models" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    const list = within(page.getByRole("radiogroup", { name: "Model" }));
    await expect(list.getByRole("radio", { name: "Scribe" })).toBeVisible();
    await expect(list.queryByRole("radio", { name: "Atlas" })).toBeNull();

    // Unstarring the last matching favorite falls back to the provider tab.
    await userEvent.click(page.getByRole("button", { name: "Remove Scribe from favorites" }));
    await expect(page.getByRole("tab", { name: "Mekugi" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
  },
};

const geminiModels = [
  {
    ...models[0]!,
    id: "1",
    model: "1",
    displayName: "Gemini 3 Flash",
    description: "Fast everyday reasoning",
    isDefault: true,
    supportedReasoningEfforts: [],
  },
  {
    ...models[0]!,
    id: "2",
    model: "2",
    displayName: "Gemini 3 Pro",
    description: "Deep coding and analysis",
    isDefault: false,
    supportedReasoningEfforts: [],
  },
];

const multiProviders = [
  { id: "mekugi", label: "Mekugi", kind: "mekugi" as const, models },
  { id: "agy", label: "Antigravity", kind: "agy" as const, models: [models[0]!] },
  { id: "gemini", label: "Gemini", kind: "gemini" as const, models: geminiModels },
];

export const MultiProviderGemini: Story = {
  tags: ["webui-only"],
  args: {
    providers: multiProviders,
    activeProvider: "gemini",
    providerKind: "gemini",
    models: geminiModels,
    model: "2",
    effort: "",
    open: true,
  },
  async play({ canvasElement }) {
    const body = canvasElement.ownerDocument.body;
    const page = within(body);
    const trigger = await page.findByRole("button", { name: /Model settings: Gemini 3 Pro/ });
    await expect(trigger.querySelector('svg[data-brand="gemini"]')).not.toBeNull();
    await expect(trigger.querySelector("img")).toBeNull();
    const dialog = within(await page.findByRole("dialog", { name: "Model settings" }));
    await expect(dialog.getByText("Gemini 3 Pro")).toBeVisible();
    const geminiTab = dialog.getByRole("tab", { name: "Gemini" });
    await expect(geminiTab.querySelector('svg[data-brand="gemini"]')).not.toBeNull();
    await expect(geminiTab.querySelector("img")).toBeNull();
  },
};

export const GeminiSingleProvider: Story = {
  tags: ["webui-only"],
  args: {
    providerKind: "gemini",
    models: geminiModels,
    model: "1",
    effort: "",
    open: true,
  },
  async play({ canvasElement }) {
    const body = canvasElement.ownerDocument.body;
    const page = within(body);
    const trigger = await page.findByRole("button", { name: /Model settings: Gemini 3 Flash/ });
    await expect(trigger.querySelector('svg[data-brand="gemini"]')).not.toBeNull();
    await expect(trigger.querySelector("img")).toBeNull();
    const dialog = within(await page.findByRole("dialog", { name: "Model settings" }));
    await expect(dialog.getByText("Gemini 3 Flash")).toBeVisible();
    await expect(dialog.queryByText("Mekugi")).toBeNull();
  },
};

export const GeminiCookieExpired: Story = {
  tags: ["webui-only"],
  args: {
    providers: [
      { id: "mekugi", label: "Mekugi", kind: "mekugi" as const, models },
      {
        id: "gemini",
        label: "Gemini",
        kind: "gemini" as const,
        models: [],
        ready: false,
        error:
          "authenticate: Gemini Web session is not signed in (SNlM0e missing). Import fresh Google session cookies.",
      },
    ],
    activeProvider: "gemini",
    providerKind: "gemini",
    models: [],
    model: "",
    effort: "",
    open: true,
  },
  async play({ canvasElement }) {
    const body = canvasElement.ownerDocument.body;
    const page = within(body);
    const dialog = within(await page.findByRole("dialog", { name: "Model settings" }));
    await expect(dialog.getByRole("alert")).toHaveTextContent(
      /Gemini Web session is not signed in.*Import fresh Google session cookies/i,
    );
    await expect(dialog.queryByText("No matching models.")).toBeNull();
  },
};
