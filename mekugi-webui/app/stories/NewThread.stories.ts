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
  args: { draft: "$rev" },
  async play({ canvas, userEvent }) {
    const skill = await canvas.findByRole("option", { name: /^\$review/ });
    await userEvent.click(skill);
    await expect(canvas.getByRole("textbox", { name: "First message" })).toHaveValue("$review ");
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
    await expect(canvas.getByRole("textbox", { name: "First message" })).toHaveValue(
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
  args: { draft: "@src" },
  async play({ canvas, userEvent }) {
    const path = await canvas.findByRole("option", { name: /index.ts/ });
    await userEvent.click(path);
    await expect(await canvas.findByText(/@'src\/index.ts'/)).toBeVisible();
  },
};
export const Commands: Story = {
  args: { draft: "/aw" },
  async play({ canvas, userEvent }) {
    const field = canvas.getByRole("textbox", { name: "First message" });
    await userEvent.click(field);
    await userEvent.keyboard("{Tab}");
    await expect(field).toHaveValue("/away");
  },
};
export const BulletIndentation: Story = {
  args: { draft: "- Remove border\n - Add icon" },
  async play({ canvas, userEvent }) {
    const field = canvas.getByRole("textbox", { name: "First message" });
    await userEvent.click(field);
    await userEvent.keyboard("{Control>}{End}{/Control}{Shift>}{Enter}{/Shift}");
    const bullets = [...field.querySelectorAll('[data-marker="bullet"]')];
    await expect(bullets).toHaveLength(3);
    const positions = bullets.map((bullet) => bullet.getBoundingClientRect().right);
    await expect(new Set(positions).size).toBe(1);
    await expect(field.textContent).toBe("- Remove border\n - Add icon\n - ");
  },
};
export const FormattedDraft: Story = {
  args: { draft: "- Review\n- Test\n\n> Check this\n\n1. Open" },
  async play({ canvas, userEvent }) {
    const field = canvas.getByRole("textbox", { name: "First message" });
    await userEvent.click(field);
    await userEvent.keyboard("{Control>}{End}{/Control}{Shift>}{Enter}{/Shift}");
    await expect(field).toHaveTextContent("2.");
    await userEvent.keyboard("{Shift>}{Enter}{/Shift}");
    await expect(field).not.toHaveTextContent("2.");
  },
};
