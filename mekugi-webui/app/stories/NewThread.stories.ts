import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, within } from "storybook/test";
import NewThreadFixture from "./NewThreadFixture.svelte";

const meta = {
  title: "Workspace/New thread",
  component: NewThreadFixture,
  args: { state: "ready", draft: "", workspace: "/projects/atlas" },
} satisfies Meta<typeof NewThreadFixture>;
export default meta;
type Story = StoryObj<typeof meta>;
export const Ready: Story = {
  async play({ canvas }) {
    await expect(
      await canvas.findByRole("button", { name: /Workspace on Studio laptop: atlas/ }),
    ).toBeVisible();
    await expect(await canvas.findByRole("combobox", { name: "Model profile" })).toHaveTextContent(
      "openai",
    );
    await expect(
      await canvas.findByRole("button", { name: /Model settings: Atlas/ }),
    ).toBeVisible();
  },
};
export const RejectedAttachment: Story = {
  args: { draft: "Keep this draft." },
  async play({ canvas, userEvent }) {
    await canvas.findByRole("button", { name: /Model settings: Atlas/ });
    const file = new File([new ArrayBuffer(32 * 1024 * 1024 + 1)], "IMG_5928 copy.mov");
    await userEvent.upload(canvas.getByLabelText("Upload files"), file);
    await userEvent.click(canvas.getByRole("button", { name: "Start thread" }));
    await expect(await canvas.findByText(/Uploads exceed the 32 MiB limit/)).toBeVisible();
    await userEvent.click(canvas.getByRole("button", { name: "Remove IMG_5928 copy.mov" }));
    await expect(canvas.queryByRole("alert")).not.toBeInTheDocument();
    await expect(canvas.getByRole("textbox", { name: "First message" })).toHaveTextContent(
      "Keep this draft.",
    );
  },
};
export const ProfileDraft: Story = {
  args: { profile: "juniper-quick", draft: "Continue reviewing the staged changes." },
  async play({ canvas }) {
    const profile = await canvas.findByRole("combobox", { name: "Model profile" });
    await expect(profile).toHaveTextContent("juniper (juniper-quick)");
    const model = await canvas.findByRole("button", {
      name: /Model settings: Sprout Quick Edition/,
    });
    const send = canvas.getByRole("button", { name: "Start thread" });
    const [p, m, b] = [profile, model, send].map((item) => item.getBoundingClientRect());
    await expect(p.right <= m.left && m.right <= b.left).toBe(true);
    await expect(Math.max(p.top, m.top, b.top)).toBeLessThan(
      Math.min(p.bottom, m.bottom, b.bottom),
    );
    await expect(getComputedStyle(profile).fontSize).toBe(getComputedStyle(model).fontSize);
  },
};
export const ProfileSwitch: Story = {
  async play({ canvas, userEvent }) {
    const picker = await canvas.findByRole("combobox", { name: "Model profile" });
    await userEvent.click(picker);
    const duplicate = await within(picker.ownerDocument.body).findByRole("option", {
      name: /juniper \(juniper-quick\)/,
    });
    await expect(duplicate).toHaveTextContent("https://juniper.example/v1");
    await userEvent.click(duplicate);
    await expect(
      await canvas.findByRole("button", { name: /Model settings: Sprout Quick Edition/ }),
    ).toBeVisible();
  },
};
export const Draft: Story = { args: { draft: "Review the last commit for keyboard navigation." } };
export const Shell: Story = {
  args: { draft: "!git status" },
  async play({ canvas }) {
    await expect(canvas.getByRole("textbox", { name: "Shell command" })).toHaveValue("git status");
  },
};
export const EmptyShell: Story = { args: { draft: "!" } };
export const NoWorkspace: Story = { args: { workspace: "" } };
export const Loading: Story = { args: { state: "loading" } };
export const CatalogFailed: Story = { args: { state: "failed" } };
export const Offline: Story = {
  args: { state: "offline", draft: "Resume when the machine reconnects." },
};

export const Skills: Story = {
  args: { draft: "Run $rev" },
  async play({ canvas, userEvent }) {
    const skill = await canvas.findByRole("option", { name: /^\$review/ });
    await userEvent.click(skill);
    const field = canvas.getByRole("textbox", { name: "First message" });
    await expect(field).toHaveTextContent("Run $review");
    const token = field.querySelector<HTMLElement>("[data-draft-skill]");
    await expect(token).not.toBeNull();
    await expect(token).toHaveTextContent("$review");
    const paragraph = field.querySelector("p")!;
    await expect(
      Math.abs(token!.getBoundingClientRect().top - paragraph.getBoundingClientRect().top),
    ).toBeLessThan(8);
  },
};
export const Presets: Story = {
  args: { draft: "$" },
  async play({ canvas }) {
    await expect(await canvas.findByRole("option", { name: /^\$review/ })).toBeVisible();
    await expect(
      await canvas.findByRole("option", { name: /Review changes.*Preset 2/ }),
    ).toBeVisible();
  },
};
export const PresetWithoutWorkspace: Story = {
  args: { draft: "$changes", workspace: "" },
  async play({ canvas, userEvent }) {
    const preset = await canvas.findByRole("option", {
      name: /Review changes.*Preset 2/,
    });
    await userEvent.click(preset);
    await expect(canvas.getByRole("textbox", { name: "First message" })).toHaveTextContent(
      "Review the changes.",
    );
  },
};
export const LongDescription: Story = {
  args: { draft: "$auth" },
  async play({ canvas }) {
    const option = await canvas.findByRole("option", { name: /authoring-skill/ });
    const [name, description] = [...option.children].map((node) => node.getBoundingClientRect());
    await expect(name.right <= description.left || name.bottom <= description.top).toBe(true);
    await expect(option.scrollWidth).toBeLessThanOrEqual(option.clientWidth);
  },
};
export const Files: Story = {
  args: { draft: "Check @src" },
  async play({ canvas, userEvent }) {
    const path = await canvas.findByRole("option", { name: /index.ts/ });
    await userEvent.click(path);
    const token = await canvas.findByText(/@'src\/index.ts'/);
    await expect(token).toBeVisible();
    const field = canvas.getByRole("textbox", { name: "First message" });
    const paragraph = field.querySelector("p")!;
    await expect(
      Math.abs(token.getBoundingClientRect().top - paragraph.getBoundingClientRect().top),
    ).toBeLessThan(8);
  },
};
export const Commands: Story = {
  args: { draft: "/aw" },
  async play({ canvas, userEvent }) {
    const field = canvas.getByRole("textbox", { name: "First message" });
    await userEvent.click(field);
    await userEvent.keyboard("{Tab}");
    await expect(field).toHaveTextContent("/away");
  },
};
export const BulletIndentation: Story = {
  args: { draft: "- Remove border\n - Add icon" },
  async play({ canvas, userEvent }) {
    const field = canvas.getByRole("textbox", { name: "First message" });
    const items = [...field.querySelectorAll("ul > li")];
    await expect(items).toHaveLength(2);
    const positions = items.map((item) => Math.round(item.getBoundingClientRect().left));
    await expect(new Set(positions).size).toBe(1);
    const last = items.at(-1)!;
    await userEvent.click(last);
    const sel = field.ownerDocument.getSelection();
    sel?.collapse(last.firstChild ?? last, (last.firstChild ?? last).childNodes.length);
    await userEvent.keyboard("{Shift>}{Enter}{/Shift}");
    await expect(field.querySelectorAll("ul > li")).toHaveLength(3);
  },
};
export const FormattedDraft: Story = {
  args: { draft: "## Plan\n\n- **Review**\n- `Test`\n\n> Check this\n\n1. Open" },
  async play({ canvas, userEvent }) {
    const field = canvas.getByRole("textbox", { name: "First message" });
    await expect(field.querySelector("h2")).toHaveTextContent("Plan");
    await expect(field.querySelector("strong")).toHaveTextContent("Review");
    await expect(field.querySelector("code")).toHaveTextContent("Test");
    await expect(field.querySelector("blockquote")).toHaveTextContent("Check this");
    const lastOrdered = field.querySelector("ol > li:last-child")!;
    await userEvent.click(lastOrdered);
    const sel = field.ownerDocument.getSelection();
    sel?.collapse(
      lastOrdered.firstChild ?? lastOrdered,
      (lastOrdered.firstChild ?? lastOrdered).childNodes.length,
    );
    await userEvent.keyboard("{Shift>}{Enter}{/Shift}");
    await expect(field.querySelectorAll("ol > li")).toHaveLength(2);
    await userEvent.keyboard("{Shift>}{Enter}{/Shift}");
    await expect(field.querySelectorAll("ol > li")).toHaveLength(1);
  },
};
export const LiveMarkdownEditing: Story = {
  args: { draft: "" },
  async play({ canvas, userEvent }) {
    const field = canvas.getByRole("textbox", { name: "First message" });
    await userEvent.click(field);
    await userEvent.keyboard("## Notes{Shift>}{Enter}{/Shift}");
    await expect(field.querySelector("h2")).toHaveTextContent("Notes");
    await userEvent.keyboard("Check **bold** and `code`{Shift>}{Enter}{/Shift}");
    await expect(field.querySelector("strong")).toHaveTextContent("bold");
    await expect(field.querySelector("code")).toHaveTextContent("code");
    await userEvent.keyboard("- First{Shift>}{Enter}{/Shift}Second");
    await expect(field.querySelectorAll("ul > li")).toHaveLength(2);
    await userEvent.keyboard("{Backspace}");
    await expect(field.querySelectorAll("ul > li")[1]).toHaveTextContent("Secon");
    await userEvent.keyboard("d");
    await expect(field.querySelectorAll("ul > li")[1]).toHaveTextContent("Second");
  },
};

export const GeminiContext: Story = {
  tags: ["webui-only"],
  args: { startGemini: true },
  async play({ canvas, userEvent }) {
    const context = await canvas.findByRole("button", { name: "Mekugi context" });
    await expect(context).toHaveAttribute("aria-pressed", "true");
    await userEvent.click(context);
    await expect(context).toHaveAttribute("aria-pressed", "false");
  },
};

export const GeminiProvider: Story = {
  tags: ["webui-only"],
  args: { geminiProvider: true },
  async play({ canvas, userEvent }) {
    await expect(canvas.getByTitle("Execution machine")).toBeVisible();
    const trigger = await canvas.findByRole("button", { name: /Model settings: Atlas/ });
    await userEvent.click(trigger);
    const body = trigger.ownerDocument.body;
    const dialog = within(await within(body).findByRole("dialog", { name: "Model settings" }));
    const geminiTab = dialog.getByRole("tab", { name: "Gemini" });
    await expect(geminiTab.querySelector('svg[data-brand="gemini"]')).not.toBeNull();
    await expect(geminiTab.querySelector("img")).toBeNull();
    await userEvent.click(geminiTab);
    await expect(await dialog.findByText("Gemini 3 Pro")).toBeVisible();
    const geminiTrigger = await canvas.findByRole("button", {
      name: /Model settings: Gemini 3 Pro/,
    });
    await expect(geminiTrigger.querySelector('svg[data-brand="gemini"]')).not.toBeNull();
    await expect(geminiTrigger.querySelector("img")).toBeNull();
    await expect(canvas.getByRole("button", { name: "Dictate" })).toBeVisible();
    await expect(canvas.queryByTitle("Execution machine")).toBeNull();
  },
};
