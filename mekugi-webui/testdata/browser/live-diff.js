async (page) => {
  const thread = {
    id: "preview-thread",
    cwd: "/workspace",
    name: "Live Diff fixture",
    status: { type: "idle" },
    turns: [],
  };
  const turn = { id: "preview-turn", status: "inProgress", items: [] };
  const child = { ...thread, id: "child-thread", parentThreadId: thread.id, agentNickname: "Helper" };
  const previousTurn = {
    id: "previous-turn",
    status: "completed",
    items: [{ id: "previous-message", type: "agentMessage", text: "Before generation" }],
  };
  const threadId = thread.id;
  const turnId = turn.id;
  const callId = "exec-call";
  let control;
  const changeReads = [];
  const settingUpdates = [];
  const fileReads = [];
  page.on("request", (request) => {
    if (new URL(request.url()).pathname === "/api/resources/file") fileReads.push(request.url());
  });

  const notify = (method, params) =>
    control.send(JSON.stringify({ jsonrpc: "2.0", method, params: { threadId, ...params } }));
  let offset = 0;
  const source = (delta) => {
    notify("item/codeMode/inputDelta", { turnId, callId, offset, delta });
    offset += delta.length;
  };
  const patch = (changes, params) =>
    notify("item/fileChange/patchUpdated", { turnId, itemId: callId, changes, ...params });
  const frame = (mode, count, params) => patch([{
    path: "settings.ini",
    kind: { type: "update", move_path: null },
    diff: `@@ -1,3 +1,3 @@\n-mode=off\n+mode=${mode}\n workers=2\n` +
      (count ? `-count=0\n+count=${count}\n` : " count=0\n"),
  }], params);

  await page.routeWebSocket("**/api/control", (socket) => {
    socket.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      if (id === undefined) return;
      const send = (result) => socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      switch (method) {
        case "initialize":
          send({ userAgent: "Live Diff fixture" });
          break;
        case "thread/list":
          send({ data: params.archived || params.parentThreadId ? [] : [thread] });
          break;
        case "thread/resume":
          control = socket;
          send({ thread, model: "test", initialTurnsPage: { data: [previousTurn] } });
          break;
        case "model/list":
          send({ data: [{
            id: "test",
            model: "test",
            displayName: "Long model name for narrow conversations",
            defaultReasoningEffort: "medium",
            supportedReasoningEfforts: [{ reasoningEffort: "medium" }, { reasoningEffort: "high" }],
            serviceTiers: [{ id: "priority" }],
          }] });
          break;
        case "thread/settings/update":
          settingUpdates.push(params);
          send({});
          break;
        case "permissionProfile/list":
          send({ data: [{ id: "read-only", allowed: true }] });
          break;
        case "thread/subtree/list":
          send({ data: [thread, child] });
          break;
        case "thread/turns/list":
          send({ data: [previousTurn] });
          break;
        case "thread/changes/read":
          changeReads.push(params);
          send({
            workspace: thread.cwd,
            changes: [],
            files: [{
              path: "previous.txt",
              absolutePath: "/workspace/previous.txt",
              status: "A",
              additions: 2,
              deletions: 0,
              unifiedDiff: "@@ -0,0 +1,2 @@\n+Already saved\n+" + "wide patch ".repeat(24) + "\n",
            }],
            filePaths: ["/workspace/previous.txt"],
            fileCount: 1,
            totalAdditions: 2,
            totalDeletions: 0,
          });
          break;
        case "turn/interrupt":
          send({});
          patch([]);
          break;
        default:
          send({ data: [] });
      }
    });
  });

  await page.setViewportSize({ width: 1280, height: 900 });
  await page.getByLabel("Machine name").fill("Live Diff workstation");
  await page.getByLabel("Connector URL").fill(page.url());
  await page.getByLabel("Access token").fill("a".repeat(64));
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByRole("navigation", { name: "Threads" }).getByRole("link").first().click();
  await page.getByText("Before generation", { exact: true }).waitFor();
  const interrupt = page.getByRole("button", { name: "Interrupt turn" });
  notify("turn/started", { turn });
  await interrupt.waitFor();
  const draft = page.locator("#composer-text");
  await draft.fill("date");
  const actions = page.locator('[data-slot="prompt-input"] [data-align="block-end"]');
  const settings = actions.getByTitle("Model settings", { exact: true });
  for (const width of [820, 320, 390]) {
    await page.setViewportSize({ width, height: 844 });
    if (width < 640) await settings.waitFor();
    await actions.getByRole("button", { name: "Steer turn" }).waitFor();
    await actions.evaluate((row) => {
      const bounds = row.getBoundingClientRect();
      const buttons = [...row.querySelectorAll("button")].map((button) => button.getBoundingClientRect());
      if (buttons.some((b, i) => b.left < bounds.left || b.right > bounds.right ||
        (i && b.left < buttons[i - 1].right) ||
        (window.innerWidth < 640 && (b.height < 44 || b.width < 44)))) {
        throw new Error("Composer actions wrap, overlap or miss touch targets: " + JSON.stringify(buttons));
      }
    });
  }
  await settings.click();
  const sheet = page.getByRole("dialog", { name: "Model settings" });
  await sheet.getByRole("button", { name: "Close model settings" }).waitFor();
  const fits = await sheet.evaluate((el) => {
    const bounds = el.getBoundingClientRect();
    return Math.abs(bounds.bottom - innerHeight) < 1 && el.scrollWidth <= el.clientWidth &&
      [...el.querySelectorAll("button")].filter((b) => b.offsetWidth).every((b) =>
        b.offsetHeight >= 44 && b.offsetWidth >= 44);
  });
  if (!fits) throw new Error("Phone model sheet or touch controls overflowed");
  const effort = page.getByRole("radiogroup", { name: "Reasoning effort" });
  await effort.getByRole("radio", { name: "high", exact: true }).click();
  const fast = page.getByRole("radio", { name: "Fast", exact: true });
  await fast.click();
  await page.keyboard.press("Escape");
  if (settingUpdates.length !== 2 || settingUpdates[0].effort !== "high" ||
      settingUpdates[1].serviceTier !== "priority" ||
      settingUpdates.some((update) => update.threadId !== threadId)) {
    throw new Error("Wrong model control updates: " + JSON.stringify(settingUpdates));
  }
  await page.waitForFunction(() => document.activeElement?.title === "Model settings");
  const tools = actions.getByRole("button", { name: "Attach", exact: true });
  await tools.click();
  await page.getByRole("menuitem", { name: /Shell on Live Diff workstation/ }).click();
  await actions.getByText("Live Diff workstation", { exact: true }).waitFor();
  if (await draft.inputValue() !== "date" || await actions.locator("pre").innerText() !== "date")
    throw new Error("Expected only the command in the shell field and highlight");
  await actions.getByRole("button", { name: "Exit shell", exact: true }).click();
  await page.waitForFunction(() => document.activeElement?.id === "composer-text" &&
    document.activeElement.textContent === "date");
  await draft.fill("");
  await page.setViewportSize({ width: 1280, height: 900 });
  await draft.pressSequentially("!");
  const target = actions.getByTitle("Live Diff workstation", { exact: true });
  // In compact mode the screen-reader prefix is out of flow, so innerText can add a line break.
  if (await target.textContent() !== "Shell on Live Diff workstation")
    throw new Error("The shell target needs a space before its name");
  if (await draft.inputValue() || await draft.getAttribute("placeholder") !== "Shell command on Live Diff workstation")
    throw new Error("The shell prompt should not include the mode prefix");
  await draft.press("Backspace");
  await settings.waitFor();
  await settings.click();
  await page.getByTitle("Permissions", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await tools.click();
  await page.getByRole("menuitem", { name: "Attach path on Live Diff workstation" }).click();
  await page.waitForFunction(() => document.activeElement?.id === "attach-path");
  await page.getByRole("button", { name: "Cancel path" }).click();

  const transcript = page.locator("[data-entry]");
  const transcriptBefore = await transcript.allTextContents();
  const closeInspector = page.locator("aside").getByRole("button", { name: "Close inspector" });
  await page.evaluate(() => document.activeElement?.blur());
  await page.keyboard.press("Control+.");
  await closeInspector.focus();
  await page.keyboard.press("Enter");
  await closeInspector.waitFor({ state: "detached" });
  await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label")?.startsWith("Agents ("));
  const changes = page.getByRole("button", { name: "Changes", exact: true });
  await changes.focus();
  await page.keyboard.press("Enter");
  await closeInspector.focus();
  await page.keyboard.press("Enter");
  await closeInspector.waitFor({ state: "detached" });
  await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label") === "Changes");
  await page.keyboard.press("Enter");
  const savedFiles = page.locator("aside [data-file]");
  const checkSavedWrappingAndScroll = async (container, files) => {
    await files.getByText("Already saved", { exact: true }).waitFor();
    await files.evaluate((file) => {
      const summary = file.querySelector("[data-file-header]").getBoundingClientRect();
      const list = file.parentElement;
      const codeCell = file.querySelector('[data-diff-row=add]').lastElementChild;
      if (summary.left < 0 || summary.right > innerWidth + 1 ||
          list.scrollWidth > list.clientWidth + 1 ||
          getComputedStyle(codeCell).whiteSpace !== "pre-wrap") {
        throw new Error("Long code must wrap by default without stretching the file list");
      }
    });
    await container.getByRole("button", { name: "Disable line wrapping" }).click();
    await files.evaluate((file) => {
      const summary = file.querySelector("[data-file-header]").getBoundingClientRect();
      const list = file.parentElement;
      const code = file.querySelector('[data-diff-row=add]').closest(".overflow-x-auto");
      if (summary.left < 0 || summary.right > innerWidth + 1 ||
          list.scrollWidth > list.clientWidth + 1 || !code || code.scrollWidth <= code.clientWidth) {
        throw new Error("Unwrapped long code must scroll within its patch, not stretch the file list");
      }
    });
    await container.getByRole("button", { name: "Enable line wrapping" }).click();
  };
  await checkSavedWrappingAndScroll(page.locator("aside"), savedFiles);
  const inspectorAside = page.locator("aside");
  const initialAsideWidth = (await inspectorAside.boundingBox()).width;
  if (initialAsideWidth < 480) {
    throw new Error(`Expected generous default inspector width, got ${initialAsideWidth}`);
  }
  const inspectorHandle = page.getByRole("separator", { name: "Resize inspector" });
  await inspectorHandle.focus();
  await page.keyboard.press("ArrowLeft");
  const widenedAsideWidth = (await inspectorAside.boundingBox()).width;
  if (widenedAsideWidth <= initialAsideWidth) {
    throw new Error(`Expected inspector resize to widen pane: ${initialAsideWidth} -> ${widenedAsideWidth}`);
  }
  await page.keyboard.press("0");
  const sidebarHandle = page.getByRole("separator", { name: "Resize sidebar" });
  const initialSidebarVal = Number(await sidebarHandle.getAttribute("aria-valuenow"));
  await sidebarHandle.focus();
  await page.keyboard.press("ArrowRight");
  const widenedSidebarVal = Number(await sidebarHandle.getAttribute("aria-valuenow"));
  if (widenedSidebarVal <= initialSidebarVal) {
    throw new Error(`Expected sidebar resize to widen pane: ${initialSidebarVal} -> ${widenedSidebarVal}`);
  }
  await page.keyboard.press("0");
  await page.setViewportSize({ width: 390, height: 844 });
  const changesDialog = page.getByRole("dialog", { name: "Changes" });
  await checkSavedWrappingAndScroll(changesDialog, changesDialog.locator("[data-file]"));
  await page.setViewportSize({ width: 1280, height: 900 });
  await savedFiles.getByText("Already saved", { exact: true }).waitFor();
  const savedBefore = await savedFiles.allTextContents();
  const expectUnchanged = async () => {
    if (JSON.stringify(await transcript.allTextContents()) !== JSON.stringify(transcriptBefore)) {
      throw new Error("The provisional call changed the transcript");
    }
    if (JSON.stringify(await savedFiles.allTextContents()) !== JSON.stringify(savedBefore)) {
      throw new Error("The provisional call changed Saved Diff");
    }
  };

  const live = page.getByRole("region", { name: "Live edits" });
  const expectFrame = async (added, removed) => {
    await page.waitForFunction(({ added, removed }) => {
      const region = document.querySelector('[aria-label="Live edits"]');
      const text = (selector) => [...(region?.querySelectorAll(selector) ?? [])]
        .map((row) => row.textContent);
      return region?.querySelectorAll("article").length === 1 &&
        JSON.stringify(text("[data-diff-row=add] > :last-child")) === JSON.stringify(added) &&
        JSON.stringify(text("[data-diff-row=remove] > :last-child")) === JSON.stringify(removed);
    }, { added, removed }, { timeout: 5000 });
    await live.getByRole("heading", { name: "M settings.ini" }).waitFor();
    await live.getByText("Writing", { exact: true }).first().waitFor();
    await live.getByText("workers=2", { exact: true }).waitFor();
    await expectUnchanged();
  };

  source('const path = "settings.ini"; const old = await fs.readFile(path, "utf8");\n' +
    'await fs.writeFile(path, old.replace(/mode=.+/, "mode=ma');
  frame("ma");
  await expectFrame(["mode=ma"], ["mode=off"]);
  source("n");
  frame("man");
  await expectFrame(["mode=man"], ["mode=off"]);

  // Keep the next statement, tool call, and turn open while the first completed
  // expression is already visible.
  source('ual"));\nawait fs.writeFile(');
  frame("manual");
  await expectFrame(["mode=manual"], ["mode=off"]);

  source('path, (await fs.readFile(path, "utf8")).replace("count=0", "count=1"));\n');
  frame("manual", 1);
  await expectFrame(["mode=manual", "count=1"], ["mode=off", "count=0"]);
  source('await fs.writeFile(path, (await fs.readFile(path, "utf8")).replace("count=1", "count=2"));');
  frame("manual", 2);
  await expectFrame(["mode=manual", "count=2"], ["mode=off", "count=0"]);
  if (await live.getByRole("button", { name: "Saved Diff" }).count()) {
    throw new Error("The preview must not offer a Saved Diff link");
  }

  const writing = await live.ariaSnapshot();
  // Freeze the clock so even a short hold on an explicit withdrawal fails.
  const now = Date.now();
  await page.clock.install({ time: now });
  await page.clock.pauseAt(now + 60_000);
  await interrupt.click();
  await live.waitFor({ state: "hidden", timeout: 5000 });
  notify("turn/completed", { turn: { ...turn, status: "interrupted" } });
  await interrupt.waitFor({ state: "hidden" });

  await expectUnchanged();
  const next = { ...turn, id: "next" };
  notify("turn/started", { turn: next });
  await interrupt.waitFor();

  const current = { turnId: next.id };
  const done = { ...current, complete: true };
  const helper = { ...current, threadId: child.id };
  notify("turn/started", { threadId: child.id, turn: next });
  frame("grow", 1, current);
  await live.getByText("mode=grow", { exact: true }).waitFor();
  // Neither another call nor an unseen child with identical turn and call IDs
  // can borrow the visible card. The previous turn also reused this call ID.
  frame("unseen", 1, { ...done, itemId: "other" });
  frame("wrong-thread", 1, { ...done, threadId: child.id });
  frame("wrong-turn", 1, { complete: true });
  frame("grown", 2, done);
  await live.getByText("done", { exact: true }).waitFor();
  const onlyCompleted = async () => {
    if (await live.getByRole("article").count() !== 1 ||
        !await live.getByText("mode=grown", { exact: true }).isVisible() ||
        !await live.getByText("done", { exact: true }).isVisible()) {
      throw new Error("Expected only the completed draft: " + await live.allInnerTexts());
    }
  };
  await onlyCompleted();
  const held = await live.ariaSnapshot();
  await page.clock.runFor(750);
  frame("repeat", 3, done);
  frame("child", 1, helper);
  await live.getByText("mode=child", { exact: true }).waitFor();
  await live.getByText("Helper", { exact: true }).waitFor();
  // Missing a final patch on interruption must remove the child immediately.
  notify("turn/completed", { threadId: child.id, turn: { ...next, status: "interrupted" } });
  notify("turn/completed", { turn: { ...next, status: "completed" } });
  await interrupt.waitFor({ state: "hidden" });
  await onlyCompleted();
  // Starting another turn also must leave the original deadline intact.
  const last = { ...turn, id: "hidden" };
  notify("turn/started", { turn: last });
  await interrupt.waitFor();
  await page.clock.runFor(749);
  await onlyCompleted();
  await page.clock.runFor(1);
  if (await live.count()) throw new Error("Repeated completion extended the 1.5 second hold");

  frame("hide", 1, { turnId: last.id });
  await live.getByRole("button", { name: "Hide Live Diff" }).click();
  frame("hidden", 2, { turnId: last.id, complete: true });
  const display = page.getByRole("button", { name: "Display settings" });
  await display.click();
  if (await live.count()) throw new Error("Completing a hidden preview reopened Live Diff");
  const toggle = page.getByRole("switch", { name: "Live Diff" });
  await toggle.click();
  frame("while-off", 1, { turnId: last.id, itemId: "off" });
  frame("finished-off", 2, { turnId: last.id, itemId: "off", complete: true });
  notify("turn/completed", { turn: { ...last, status: "completed" } });
  await interrupt.waitFor({ state: "hidden" });
  await toggle.click();
  await page.keyboard.press("Escape");
  if (await live.count()) throw new Error("Enabling Live Diff replayed a completed draft");
  await expectUnchanged();
  if (changeReads.some(({ itemId }) => itemId === callId) || fileReads.length) {
    throw new Error("The browser requested saved or workspace data for a provisional call");
  }

  // The native stream has input and receipts but no patch for these operations.
  const quiet = { ...turn, id: "no-partial" };
  notify("turn/started", { turn: quiet });
  await interrupt.waitFor();
  for (const [callId, delta] of [
    ["shell", 'await tools.exec_command({cmd:"check"})'],
    ["rename", 'await fs.rename("draft.new", "draft")'],
    ["one-shot", 'await fs.writeFile("settings.ini", "mode=on")'],
  ]) {
    notify("item/codeMode/inputDelta", { turnId: quiet.id, callId, offset: 0, delta });
    const id = callId + "-receipt";
    const item = callId === "shell"
      ? { id, type: "commandExecution", status: "completed", command: "check", exitCode: 0 }
      : { id, type: "fileChange", status: "completed", changes: [] };
    notify("item/completed", { turnId: quiet.id, item });
  }
  notify("turn/completed", { turn: { ...quiet, status: "completed" } });
  await interrupt.waitFor({ state: "hidden" });
  if (await live.count()) throw new Error("A receipt or source delta opened Live Diff");
  return "Writing\n" + writing + "\n\nCompleted\n" + held + "\n";
}
