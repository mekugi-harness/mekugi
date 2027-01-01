import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, waitFor, within } from "storybook/test";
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
const bytes =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const png = Uint8Array.from(atob(bytes), (c) => c.charCodeAt(0));
const shot = new File([png], "shot.png", { type: "image/png" });

export const StartingThread: Story = {
  args: { draft: "Check the release notes.", onstart: fn() },
  async play({ canvas, canvasElement, args, userEvent }) {
    await canvas.findByRole("button", { name: /Model settings: Atlas/ });
    const observed = new Set<string>();
    const observer = new MutationObserver(() => {
      const field = canvasElement.querySelector("#composer-text");
      if (!field) return;
      const prompts = [...canvasElement.querySelectorAll("[data-entry]")].filter((row) =>
        row.textContent?.includes(args.draft),
      );
      observed.add(JSON.stringify([prompts.length, field.textContent]));
    });
    observer.observe(canvasElement, { subtree: true, childList: true, characterData: true });
    try {
      await userEvent.click(canvas.getByRole("button", { name: "Start thread" }));
      await canvas.findByText(args.draft, { exact: false, selector: "[data-entry] *" });
      await expect(args.onstart).toHaveBeenCalledTimes(1);
      await expect([...observed]).toEqual([JSON.stringify([1, ""])]);
    } finally {
      observer.disconnect();
    }
  },
};

export const PasteImage: Story = {
  args: { draft: "Before [Image shot.png] after", image: shot, onstart: fn() },
  async play({ canvas, userEvent, args }) {
    const field = await canvas.findByRole("textbox", { name: "First message" });
    await userEvent.click(canvas.getByRole("button", { name: "Remove shot.png" }));
    field.focus();
    const data = new DataTransfer();
    data.items.add(shot);
    const paste = () =>
      field.dispatchEvent(
        new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }),
      );
    const history = (shiftKey: boolean) =>
      field.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "z",
          code: "KeyZ",
          ctrlKey: !/Mac/.test(navigator.platform),
          metaKey: /Mac/.test(navigator.platform),
          shiftKey,
          bubbles: true,
          cancelable: true,
        }),
      );
    const remove = { name: "Remove shot.png" };
    window.getSelection()!.collapse(field.querySelector("p")!.firstChild!, 7);
    document.dispatchEvent(new Event("selectionchange"));
    for (let i = 0; i < 3; i++) {
      paste();
      await expect(await canvas.findByRole("button", remove)).toBeVisible();
      await expect(field).toHaveTextContent("Before [Image shot.png] after");
      history(false);
      await expect(field).toHaveTextContent("Before after");
      await expect(canvas.queryByRole("button", remove)).toBeNull();
    }
    history(true);
    await expect(await canvas.findByRole("button", remove)).toBeVisible();
    await expect(field).toHaveTextContent("Before [Image shot.png] after");
    const clipboardData = new DataTransfer();
    const selectFirst = () => {
      const selection = document.getSelection()!;
      const range = document.createRange();
      range.selectNode(field.querySelector("[data-draft-attachment]")!);
      selection.removeAllRanges();
      selection.addRange(range);
      document.dispatchEvent(new Event("selectionchange"));
    };
    const transfer = (type: string) =>
      field.dispatchEvent(
        new ClipboardEvent(type, { clipboardData, bubbles: true, cancelable: true }),
      );
    selectFirst();
    transfer("copy");
    document.getSelection()!.collapseToEnd();
    document.dispatchEvent(new Event("selectionchange"));
    transfer("paste");
    await expect(field).toHaveTextContent("Before [Image shot.png][Image shot.png] after");
    selectFirst();
    await userEvent.keyboard("{Backspace}");
    await expect(field).toHaveTextContent("Before [Image shot.png] after");
    await expect(canvas.getByRole("button", remove)).toBeVisible();
    selectFirst();
    transfer("cut");
    await waitFor(() => expect(canvas.queryByRole("button", remove)).toBeNull());
    transfer("paste");
    await expect(await canvas.findByRole("button", remove)).toBeVisible();
    await userEvent.click(canvas.getByRole("button", { name: "Start thread" }));
    await waitFor(() =>
      expect(args.onstart).toHaveBeenCalledExactlyOnceWith(
        expect.objectContaining({
          input: [
            expect.objectContaining({ type: "text", text: "Before [Image shot.png] after" }),
            { type: "image", url: "data:image/png;base64," + bytes },
          ],
        }),
      ),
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
const shellStart = fn();
export const Shell: Story = {
  args: { draft: "!git status", onstart: shellStart, onconsume: fn() },
  async play({ canvas, userEvent, args }) {
    await expect(canvas.getByRole("textbox", { name: "Shell command" })).toHaveValue("git status");
    await userEvent.click(
      canvas.getByRole("button", {
        name: "Start thread and run shell command",
      }),
    );
    await waitFor(() => expect(args.onstart).toHaveBeenCalledTimes(1));
    await expect(args.onconsume).toHaveBeenCalledBefore(shellStart);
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

    const code = field.querySelector("code")!;
    document.getSelection()!.collapse(code.firstChild!, 1);
    document.dispatchEvent(new Event("selectionchange"));
    await userEvent.keyboard("{ArrowLeft}");
    await expect(code.contains(document.getSelection()!.anchorNode)).toBe(true);
    await userEvent.keyboard("x");
    await expect(field.querySelector("code")).toHaveTextContent("xcode");

    document.getSelection()!.selectAllChildren(field);
    document.dispatchEvent(new Event("selectionchange"));
    await userEvent.keyboard("`def`");
    const first = field.querySelector("code")!;
    document.getSelection()!.collapse(first.firstChild!, 1);
    document.dispatchEvent(new Event("selectionchange"));
    await userEvent.keyboard("{ArrowLeft}");
    await expect(first.contains(document.getSelection()!.anchorNode)).toBe(true);
    await userEvent.keyboard("{ArrowLeft}");
    await expect(first.contains(document.getSelection()!.anchorNode)).toBe(false);
    await userEvent.keyboard("y");
    await expect(field.textContent).toBe("ydef");
    await expect(field.querySelector("code")).toHaveTextContent("def");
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

export const GeminiThread: Story = {
  tags: ["webui-only"],
  args: { startGemini: true, draft: "Check the build", onrequest: fn(), onstart: fn() },
  async play({ canvas, userEvent, args }) {
    await userEvent.click(await canvas.findByRole("button", { name: "Mekugi context" }));
    await userEvent.click(canvas.getByRole("button", { name: "Start Gemini thread" }));
    await waitFor(() =>
      expect(args.onstart).toHaveBeenCalledExactlyOnceWith(
        expect.objectContaining({
          threadId: "main",
          input: [expect.objectContaining({ type: "text", text: "Check the build" })],
        }),
      ),
    );
    await expect(args.onrequest).toHaveBeenCalledWith("thread/start", {
      modelProvider: "gemini-web",
      cwd: args.workspace,
      model: "2",
      config: {
        gemini_web: { account_id: "ada@example.org", mode: "work", workspace_context: false },
      },
    });
    await expect(args.onrequest).toHaveBeenCalledWith("model/list", {
      threadId: "main",
      includeHidden: false,
    });
    for (const method of [
      "profile/list",
      "permissionProfile/list",
      "hooks/list",
      "thread/prediction/request",
    ])
      await expect(args.onrequest).not.toHaveBeenCalledWith(method, expect.anything());
    await expect(await canvas.findByRole("button", { name: "Dictate" })).toBeVisible();
    await userEvent.click(await canvas.findByRole("button", { name: "Thread actions" }));
    const page = within(document.body);
    await expect(await page.findByRole("menuitem", { name: "Rename" })).toBeVisible();
    await expect(page.queryByRole("menuitem", { name: "Fork" })).toBeNull();
  },
};

export const GeminiFiles: Story = {
  tags: ["webui-only"],
  args: { startGemini: true },
  async play({ canvas, userEvent }) {
    const input = await canvas.findByRole("textbox", { name: "First message" });
    await userEvent.click(input);
    await userEvent.keyboard("@");
    await expect(await canvas.findByText("src/index.ts")).toBeVisible();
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
    await expect(canvas.queryByRole("combobox", { name: "Model profile" })).toBeNull();
    await expect(dialog.queryByRole("radiogroup", { name: "Reasoning effort" })).toBeNull();
    await userEvent.click(dialog.getByRole("combobox", { name: "Gemini account" }));
    await userEvent.click(await within(body).findByText("backup@example.org"));
    await expect(await dialog.findByText("Backup model")).toBeVisible();
    await expect(dialog.queryByText("Gemini 3 Pro")).toBeNull();
  },
};
