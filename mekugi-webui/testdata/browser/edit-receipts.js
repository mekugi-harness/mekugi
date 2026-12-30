async (page) => {
  // Completed code-mode edits carry no inline changes; their files come from
  // change receipts. A receipt-less edit stays hidden, as in the terminal.
  const thread = { id: "edits", name: "Edit receipts", cwd: "/repo",
    status: { type: "idle" }, turns: [] };
  const other = { ...thread, id: "other", name: "Other workspace", cwd: "/other" };
  const edit = (id) => ({ type: "fileChange", id, changes: [], status: "completed" });
  const receipt = (itemId, turnId, path, sequence) => ({
    change: { changeId: "c" + sequence, sequence, threadId: thread.id, authorThreadId: thread.id,
      turnId, itemId, workspace: "/repo", sourceKind: "AgentFs", sourceLabel: "fs",
      createdAt: 1, paths: [path], incomplete: false },
    file: { path, absolutePath: "/repo/" + path, status: "M", additions: 2, deletions: 1,
      changeIds: ["c" + sequence], isBinary: false },
  });
  const receipts = [receipt("kept", "t1", "src/kept.go", 1), receipt("live", "t2", "src/live.go", 2)];
  const plan = { type: "agentMessage", id: "plan",
    text: "Plan for `@./src/live.go#L2-L3`, /repo/src/live.go, src/page.go:2, src/wait.go, " +
      "src/kept.go, other/live.go and src/before.go. [Guide](docs/guide.md)" };
  let review = [];
  let filePaths = [];
  const hydrated = { id: "t1", status: "completed", items: [
    { type: "userMessage", id: "u1", content: [{ type: "text", text: "Edit files", text_elements: [] }] },
    edit("kept"), edit("lost"), plan,
  ] };
  const failures = [];
  let notify, socket;
  const check = (condition, reason) => { if (!condition) throw new Error(reason); };
  page.on("pageerror", (e) => failures.push(e.message));
  const files = new Map([["src/kept.go", "existing"], ["docs/guide.md", "Read the guide"]]);
  const otherFiles = new Set(["src/other.go"]);
  let deny = false;
  const probes = [];
  const reads = [];
  const expectProbes = (...paths) => {
    const actual = probes.splice(0).sort();
    check(JSON.stringify(actual) === JSON.stringify(paths.sort()),
      "Unexpected workspace probes " + JSON.stringify(actual));
  };
  const probing = Promise.withResolvers();
  const race = Promise.withResolvers();
  const stale = Promise.withResolvers();
  await page.route("**/api/resources/file", async (route) => {
    const { thread: id, body } = route.request().postDataJSON();
    if (body.paths) {
      if (!body.paths.length || body.paths.length > 32) failures.push("Bad probe batch size");
      if (id === other.id)
        return route.fulfill({ json: { paths: body.paths.filter((path) => otherFiles.has(path)) } });
      if (id !== thread.id) failures.push("Wrong thread " + id);
      probes.push(...body.paths);
      if (deny) return route.fulfill({ status: 403, json: { message: "Unavailable" } });
      const paths = body.paths.filter((path) => files.has(path));
      if (body.paths.includes("src/race.go") && !paths.includes("src/race.go")) {
        probing.resolve();
        await race.promise;
      }
      if (paths.includes("src/switch.go")) await stale.promise;
      return route.fulfill({ json: { paths } });
    }
    reads.push([id, body.path]);
    return route.fulfill({ json: { text: files.get(body.path) } });
  });
  await page.routeWebSocket("**/api/control", (ws) => {
    socket = ws;
    notify = (method, params) => ws.send(JSON.stringify({ jsonrpc: "2.0", method, params }));
    ws.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      if (id === undefined) return;
      const send = (result) => ws.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      switch (method) {
        case "initialize":
          return send({ userAgent: "Receipt fixture" });
        case "thread/list":
          return send({ data: params.archived || params.parentThreadId ? [] : [thread, other] });
        case "thread/resume":
          if (params.threadId === other.id)
            return send({ thread: other, model: "fixture", initialTurnsPage: { data: [
              { ...hydrated, items: [{ ...plan, text: "Elsewhere src/switch.go and src/other.go" }] },
            ] } });
          return send({ thread, model: "fixture", initialTurnsPage: { data: [hydrated] } });
        case "thread/changes/read": {
          if (params.itemId === "shell") {
            const match = receipts.find(({ change, file }) =>
              change.itemId === params.itemId && params.paths?.length === 1 &&
              params.paths[0] === file.absolutePath);
            if (!match) failures.push("Expected one exact command effect");
            return send({ threadId: thread.id, workspace: "/repo", changes: [],
              files: match ? [{ ...match.file, unifiedDiff: "@@ -1 +1 @@\n-old\n+captured " + match.file.path + "\n" }] : [] });
          }
          const composed = params.threadId === thread.id && !params.receiptItemIds && !params.callerCountsOnly;
          const found = composed ? review :
            receipts.filter(({ change }) => params.receiptItemIds?.includes(change.itemId));
          const more = params.receiptItemIds?.includes("shell") && !params.cursor;
          const rows = more ? found.slice(0, 1) : params.cursor ? found.slice(1) : found;
          const paths = composed ? filePaths : [];
          return send({ threadId: params.threadId, workspace: "/repo", changes: rows.map((r) => r.change),
            files: rows.map((r) => r.file), filePaths: paths, fileCount: paths.length || found.length,
            nextCursor: more || paths.length > rows.length ? "more" : null,
            incomplete: false, callers: [], totalAdditions: 0, totalDeletions: 0 });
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
  await tools.getByText("src/kept.go").waitFor();
  await page.getByRole("button", { name: "Display settings" }).click();
  await page.getByRole("switch", { name: "Live Diff" }).click();
  await page.keyboard.press("Escape");
  const paragraph = page.locator("p").filter({ hasText: "Plan for" });
  const live = "@./src/live.go#L2-L3";
  const paged = "src/page.go:2";
  const span = (target) => page.locator(`[data-file-candidate="${target}"]`);
  const link = (target) => span(target).and(page.getByRole("link"));
  await link("src/kept.go").waitFor();
  expectProbes("./src/live.go", "/repo/src/live.go", "src/page.go", "src/wait.go",
    "src/kept.go", "other/live.go", "src/before.go");
  const originals = await Promise.all([live, paged].map((target) => span(target).elementHandle()));
  for (const node of originals)
    check(await node.evaluate((n) => !n.role && n.tabIndex === -1 && !n.dataset.fileLink),
      "Missing file was interactive");
  const before = await paragraph.ariaSnapshot();
  const current = { threadId: thread.id, turnId: "t2" };
  const complete = (item) => notify("item/completed", { ...current, item });
  const refresh = () => notify("thread/changes/updated", { threadId: thread.id, rootThreadId: thread.id });

  notify("turn/started", { threadId: thread.id, turn: { id: "t2", status: "inProgress", items: [] } });
  notify("thread/name/updated", { threadId: thread.id, threadName: "Edit receipts renamed" });
  notify("item/fileChange/patchUpdated", { ...current, itemId: "draft",
    changes: [{ path: "other/live.go", kind: { type: "add" }, diff: "draft" }] });
  complete(edit("gone"));
  files.set("./src/live.go", "first\nsecond\nthird\nlast");
  files.set("/repo/src/live.go", files.get("./src/live.go"));
  complete(edit("live"));
  await tools.getByText("src/live.go").waitFor();
  await link(live).waitFor();
  await link("/repo/src/live.go").waitFor();
  expectProbes("./src/live.go", "/repo/src/live.go");
  const shown = await rows();
  check(shown.length === 2 && /Edit src\/kept\.go \+2 −1/.test(shown[0]) &&
    /Edit src\/live\.go \+2 −1/.test(shown[1]), "Unexpected edit rows: " + JSON.stringify(shown));
  // Saved Diff can name a new path beyond its first page. The first
  // request for wait.go still misses, even with saved edit evidence.
  review = [receipt("unavailable", "t2", "src/wait.go", 3), receipts[0]];
  filePaths = [...review.map(({ file }) => file.absolutePath), "/repo/src/page.go"];
  files.set("src/page.go", "page one\npage two\npage three");
  refresh();
  await link(paged).waitFor();
  expectProbes("src/wait.go", "src/page.go");
  check(!await link("src/wait.go").count(), "Saved Diff alone enabled a missing file");
  refresh();

  // A mixed shell receipt arrives while its first check is still in flight.
  // Only the second page carries the move destination.
  const began = (path) => page.waitForRequest((request) =>
    request.url().endsWith("/api/resources/file") && request.postDataJSON().body.paths?.includes(path));
  const batch = Array.from({ length: 33 }, (_, i) => "extra/file-" + i + ".go");
  files.set(batch[0], "already present");
  complete({ ...plan, id: "race", text: "Next src/race.go and src/switch.go " + batch.join(" ") });
  await probing.promise;
  const moved = receipt("shell", "t2", "src/race.go", 5);
  Object.assign(moved.file, { status: "R", movedFrom: "src/before.go" });
  receipts.push(receipt("shell", "t2", batch[0], 4), moved);
  files.set("src/race.go", "moved");
  complete({ id: "shell", type: "commandExecution", command: "prepare && build",
    display: { segments: ["prepare", "build"] }, status: "completed", exitCode: 0, durationMs: 2300 });
  await tools.getByText("src/race.go", { exact: false }).first().waitFor();
  race.resolve();
  await link("src/race.go").waitFor();
  expectProbes("src/race.go", "src/switch.go", ...batch, "src/race.go");

  const change = page.locator("#activity-details");
  const shell = tools.filter({ hasText: "build" }).filter({ hasText: "src/race.go" });
  const effect = shell.locator('[data-captured-edit="/repo/src/race.go"]');
  await shell.getByText("2.3s").waitFor();
  const [prepare, build, firstEdit, lastEdit, elapsed] = await shell.locator('[data-ai-element="tool"]')
    .evaluateAll(rows => rows.map(row => row.getBoundingClientRect()));
  check(firstEdit.top - build.bottom === build.top - prepare.bottom,
    "Captured edits should follow the last command at the command row gap");
  check(firstEdit.left > build.left && elapsed.top >= lastEdit.bottom,
    "Expected nested edits before the elapsed time");
  await effect.getByText(/race.go/).first().click();
  await change.getByText(/captured src\/race.go/).waitFor();
  check(!await page.locator("[data-inline-details]").count(), "Effect opened command output");
  await shell.getByRole("button", { name: /View captured change for extra\/file-0.go/ }).press("Enter");
  await change.getByText(/captured extra\/file-0.go/).waitFor();
  check(!await change.getByText(/captured src\/race.go/).count(), "Stale patch shown");
  await change.getByRole("button", { name: "Close details" }).click();
  await shell.getByText("build", { exact: true }).first().click();
  await page.locator("[data-inline-details]").getByText(/Completed/).waitFor();

  // A failed check leaves the original candidate available for a later capture.
  deny = true;
  const denied = page.waitForResponse((r) => r.url().endsWith("/api/resources/file") && r.status() === 403);
  review[0] = receipt("denied", "t2", "src/wait.go", 6);
  refresh();
  await denied;
  deny = false;
  expectProbes("src/wait.go");
  check(!await link("src/wait.go").count(), "A rejected check enabled a link");
  files.set("src/wait.go", "created");
  review[0] = receipt("created", "t2", "src/wait.go", 7);
  refresh();
  await link("src/wait.go").waitFor();
  expectProbes("src/wait.go");
  const after = await paragraph.ariaSnapshot();
  for (const node of originals)
    check(await node.evaluate((n) => n.isConnected && n.role === "link" && n.tabIndex === 0 &&
      n.dataset.fileLink === n.dataset.fileCandidate), "Original path was replaced or lost its target");

  // One explicit write while two checks were running. Both observations
  // hydrate after the edit and must leave just the original file row.
  const write = receipt("author", "t2", "src/shared.go", 8);
  write.file.catalogState = { before: "old", after: "new" };
  receipts.push(write);
  complete({ ...edit("author"), startedAtMs: 10, completedAtMs: 12 });
  await tools.getByText("src/shared.go", { exact: false }).first().waitFor();
  for (const [id, seq] of [["fmt", 9], ["verify", 10]]) {
    const observation = receipt(id, "t2", "src/shared.go", seq);
    observation.file.catalogState = write.file.catalogState;
    receipts.push(observation, receipt(id, "t2", "src/" + id + ".go", seq + 2));
    complete({ id, type: "commandExecution", command: "just " + id, status: "completed",
      exitCode: 0, startedAtMs: 5, completedAtMs: seq + 10 });
    await tools.locator('[data-captured-edit="/repo/src/' + id + '.go"]').waitFor();
  }
  check(await tools.getByText("src/shared.go", { exact: false }).count() === 1,
    "Overlapping observations duplicated the explicit edit");

  const expectDetails = (target) => {
    check(reads.length && reads.every(([id, path]) => id === thread.id && path === target),
      "Wrong Details requests " + JSON.stringify(reads));
    reads.length = 0;
  };
  await originals[0].press("Enter");
  const mark = page.locator("#activity-details mark");
  await mark.waitFor();
  check(await mark.innerText() === "second\nthird", "Wrong range for the receipt link");
  expectDetails("./src/live.go");
  await originals[1].click();
  await mark.filter({ hasText: "page two" }).waitFor();
  expectDetails("src/page.go");
  await paragraph.getByRole("link", { name: "Guide" }).click();
  await page.locator("#activity-details").getByText("Read the guide").waitFor();
  expectDetails("docs/guide.md");

  const uri = "file:///repo/src/live.go";
  complete({ ...plan, id: "uris", text: uri + "#L2, `" + uri + "#L3` and [Source](" + uri + "#L4)" });
  for (const [i, line] of ["second", "third", "last"].entries()) {
    const target = uri + "#L" + (i + 2);
    await page.locator(`[data-file-link="${target}"]`).click();
    await mark.filter({ hasText: line }).waitFor();
  }

  expectDetails("/repo/src/live.go");
  expectProbes("/repo/src/live.go");

  // An inline move may finish a check after the reader switches workspaces.
  files.set("src/switch.go", "old workspace");
  const late = began("src/switch.go");
  complete({ ...edit("inline"), changes: [{ path: "src/before.go",
    kind: { type: "update", move_path: "src/switch.go" }, diff: "moved" }] });
  const inFlight = await late;
  const canceled = page.waitForEvent("requestfailed", { predicate: (r) => r === inFlight });
  await page.getByRole("navigation", { name: "Threads" })
    .getByRole("link", { name: /Other workspace/ }).click();
  await link("src/other.go").waitFor();
  await canceled;
  stale.resolve();
  await span("src/switch.go").waitFor();
  check(!await link("src/switch.go").count(), "A stale response enabled a different workspace");
  expectProbes("src/switch.go");
  // The same mounted text must register with the new connection.
  otherFiles.add("src/switch.go");
  socket.close({ code: 1012 });
  await link("src/switch.go").waitFor();
  check(failures.length === 0, failures.join("\n"));
  return "Before edits\n" + before + "\n\nAfter edits\n" + after + "\n";
}
