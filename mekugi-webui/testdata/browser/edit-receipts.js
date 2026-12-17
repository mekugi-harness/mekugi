async (page) => {
  // Completed code-mode edits carry no inline changes; their files come from
  // change receipts. A receipt-less edit stays hidden, as in the terminal.
  const thread = { id: "edits", name: "Edit receipts", cwd: "/repo",
    status: { type: "idle" }, turns: [] };
  const edit = (id) => ({ type: "fileChange", id, changes: [], status: "completed" });
  const receipt = (itemId, turnId, path, sequence) => ({
    change: { changeId: "c" + sequence, sequence, threadId: thread.id, authorThreadId: thread.id,
      turnId, itemId, workspace: "/repo", sourceKind: "AgentFs", sourceLabel: "fs",
      createdAt: 1, paths: [path], incomplete: false },
    file: { path, absolutePath: "/repo/" + path, status: "M", additions: 2, deletions: 1,
      changeIds: ["c" + sequence], isBinary: false },
  });
  const receipts = [receipt("kept", "t1", "src/kept.go", 1), receipt("live", "t2", "src/live.go", 2)];
  const card = (title) => ({
    version: 1, root: "task", elements: {
      task: { type: "Card", props: { title, badge: "1 of 2" }, children: ["list", "more"] },
      list: { type: "Checklist", props: {}, children: ["done", "active"] },
      done: { type: "CheckItem", props: { label: "Compile", status: "done" }, children: ["proof"] },
      proof: { type: "Text", props: { body: "Artifacts verified" } },
      active: { type: "CheckItem", props: { label: "Test", status: "active" } },
      more: { type: "Collapsible", props: { label: "Build note" }, children: ["note"] },
      note: { type: "Text", props: { body: "Branch: " + "long-name-".repeat(12), mono: true } },
    },
  });
  receipts[0].file.uiSpec = card("Restored tasks");
  receipts[1].file.uiSpec = card("Current tasks");
  const hydrated = { id: "t1", status: "completed", items: [
    { type: "userMessage", id: "u1", content: [{ type: "text", text: "Edit files", text_elements: [] }] },
    edit("kept"), edit("lost"),
  ] };
  const failures = [];
  let notify;
  const check = (condition, reason) => { if (!condition) throw new Error(reason); };
  page.on("pageerror", (e) => failures.push(e.message));
  await page.routeWebSocket("**/api/control", (ws) => {
    notify = (method, params) => ws.send(JSON.stringify({ jsonrpc: "2.0", method, params }));
    ws.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      if (id === undefined) return;
      const send = (result) => ws.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      switch (method) {
        case "initialize":
          return send({ userAgent: "Receipt fixture" });
        case "thread/list":
          return send({ data: params.archived || params.parentThreadId ? [] : [thread] });
        case "thread/resume":
          return send({ thread, model: "fixture", initialTurnsPage: { data: [hydrated] } });
        case "thread/changes/read": {
          const found = receipts.filter(({ change }) =>
            params.receiptItemIds?.includes(change.itemId) || params.itemId === change.itemId);
          return send({ threadId: thread.id, workspace: "/repo", changes: found.map((r) => r.change),
            files: found.map((r) => params.itemId
              ? { ...r.file, unifiedDiff: "@@ -1 +1 @@\n-old\n+captured-source\n" }
              : r.file), filePaths: [], fileCount: found.length,
            nextCursor: null, incomplete: false, callers: [], totalAdditions: 0, totalDeletions: 0 });
        }
        default:
          return send({ data: [] });
      }
    });
  });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.getByLabel("Machine name").fill("Receipts");
  await page.getByLabel("Connector URL").fill(page.url());
  await page.getByLabel("Access token").fill("a".repeat(64));
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByRole("navigation", { name: "Threads" })
    .getByRole("link", { name: /Edit receipts/ }).click();
  const tools = page.locator('[data-kind="tool"]');
  const rows = async () => (await tools.allInnerTexts()).map((t) => t.replace(/\s+/g, " ").trim());
  await page.getByText("src/kept.go").waitFor();

  notify("turn/started", { threadId: thread.id, turn: { id: "t2", status: "inProgress", items: [] } });
  notify("item/completed", { threadId: thread.id, turnId: "t2", item: edit("live") });
  notify("item/completed", { threadId: thread.id, turnId: "t2", item: edit("gone") });
  await page.getByText("src/live.go").waitFor();
  // Let any late placeholder render before asserting its absence.
  await page.waitForTimeout(300);
  const shown = await rows();
  check(shown.length === 2 && /Edit src\/kept\.go \+2 −1/.test(shown[0]) &&
    /Edit src\/live\.go \+2 −1/.test(shown[1]), "Unexpected edit rows: " + JSON.stringify(shown));
  const restored = tools.filter({ hasText: "Restored tasks" });
  await restored.getByText("Compile", { exact: true }).waitFor();
  await restored.getByRole("listitem").filter({ hasText: "Compile" }).getByText("Artifacts verified").waitFor();
  await tools.filter({ hasText: "Current tasks" }).getByText("Test", { exact: true }).waitFor();
  await restored.getByRole("button", { name: "Build note" }).click();
  await restored.getByText(/Branch: long-name/).waitFor();
  for (const width of [390, 768, 1280]) {
    await page.setViewportSize({ width, height: 900 });
    for (const colorScheme of ["dark", "light"]) {
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      await page.waitForFunction(theme => document.documentElement.dataset.theme === theme, colorScheme);
      check(await restored.evaluate(el => el.scrollWidth <= el.clientWidth + 1),
        "Card overflow at " + width + "px in " + colorScheme);
    }
  }
  await page.locator("[data-entry]").filter({ has: restored })
    .getByRole("button", { name: "Details", exact: true }).click();
  await page.locator("#activity-details").getByText(/captured-source/).first().waitFor();
  await page.getByRole("button", { name: "Close details" }).click();
  notify("item/completed", { threadId: thread.id, turnId: "t2",
    item: { ...edit("inline"), changes: [{ path: "plan.md", kind: { type: "update" },
      diff: "@@ -1 +1 @@\n-old\n+inline-source\n", uiSpec: card("Inline tasks") }] } });
  const inline = tools.filter({ hasText: "Inline tasks" });
  await inline.getByRole("button", { name: /^Source:/ }).click();
  await inline.getByText(/inline-source/).first().waitFor();
  // The companion marker opens its own evidence, not the command or net diff.
  const task = receipt("task-ledger:write", "t2", "codex-example.json", 3);
  task.file.uiSpec = card("Recover offline sessions");
  task.file.uiSpec.elements.done.props.index = 1;
  task.file.uiSpec.elements.active.props = { index: 2, status: "active",
    label: "Replay queued changes after reconnecting to the same machine" };
  receipts.push(task);
  notify("item/completed", { threadId: thread.id, turnId: "t2", item: {
    type: "commandExecution", id: "write", command: "python write.py",
    status: "completed", exitCode: 0, aggregatedOutput: "",
  } });
  notify("item/completed", { threadId: thread.id, turnId: "t2", item: edit(task.change.itemId) });
  notify("item/completed", { threadId: thread.id, turnId: "t2", item: edit("task-ledger:expired") });
  const taskRow = tools.filter({ hasText: "Recover offline sessions" });
  await page.setViewportSize({ width: 390, height: 844 });
  await taskRow.getByText("Recover offline sessions").waitFor();
  await tools.filter({ hasText: "Task history expired" }).waitFor();
  await tools.filter({ hasText: "python write.py" }).waitFor({ state: "detached" });
  check(!/codex-example/.test(await taskRow.innerText()), "Unexpected raw ledger row");
  check(await taskRow.getByText("2.", { exact: true }).evaluate(el =>
    el.clientHeight <= parseFloat(getComputedStyle(el).lineHeight) + 1), "Wrapped checklist number");
  await page.locator("[data-entry]").filter({ has: taskRow })
    .getByRole("button", { name: "Details", exact: true }).click();
  await page.locator("#activity-details").getByText(/captured-source/).first().waitFor();
  await page.getByRole("button", { name: "Close details" }).click();
  check(failures.length === 0, failures.join("\n"));
  return (await taskRow.innerText()).replace(/\s+/g, " ").trim() + "\n";
}
