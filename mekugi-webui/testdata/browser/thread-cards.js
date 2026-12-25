async (page) => {
  const base = new URL(page.url()).origin;
  const saved = await page.request.put(base + "/api/machines/demo", {
    data: { label: "Demo", endpoint: base, token: "fixture" },
  });
  if (!saved.ok()) throw Error(await saved.text());
  const threads = ["First", "Second", "Third", "Fourth"].map((name, index) => ({
    id: name, name, cwd: "/projects/demo", status: { type: "idle" }, updatedAt: 500 - index,
  }));
  const actions = [];
  const open = async (tab) => {
    tab.setDefaultTimeout(4000);
    await tab.setViewportSize({ width: 1280, height: 800 });
    let notify;
    await tab.routeWebSocket("**/api/control", (socket) => {
      const send = (data) => socket.send(JSON.stringify({ jsonrpc: "2.0", ...data }));
      notify = (method, params) => send({ method, params });
      socket.onMessage((raw) => {
        const { id, method, params } = JSON.parse(raw);
        if (id === undefined) return;
        const thread = threads.find((t) => t.id === params?.threadId);
        if (method === "initialize") return send({ id, result: { userAgent: "Cards fixture" } });
        if (method === "thread/resume")
          return send({ id, result: { thread, model: "fixture", initialTurnsPage: { data: [] } } });
        if (method === "thread/archive" || method === "thread/delete") {
          actions.push([method, thread.id]);
          if (actions.length === 1)
            return send({ id, error: { code: -32000, message: "Fixture refusal" } });
          threads.splice(threads.indexOf(thread), 1);
          return send({ id, result: {} });
        }
        send({ id, result: { data: method === "thread/list" ? threads :
          method === "thread/subtree/list" ? [thread] : [] } });
      });
    });
    await tab.goto(base + "/?cards#machine=demo&new=1");
    await tab.getByRole("link", { name: /First/ }).waitFor().catch(async e => {
      throw Error(e.message + " " + await tab.locator("body").innerText());
    });
    return (method, params) => notify(method, params);
  };
  const card = (tab, name) => tab.locator(".navigation-thread").filter({ hasText: name });
  const action = async (name, label) => {
    await card(page, name).getByRole("button").click();
    await page.getByRole("menuitem", { name: label, exact: true }).click();
  };
  const notify = await open(page);
  const second = card(page, "Second");
  const dot = second.getByRole("img", { name: "Unread" });
  if (await dot.count()) throw Error("Existing thread started unread");
  const write = () => page.waitForResponse((r) => r.url().endsWith("/api/threads/state/demo/Second") &&
    r.request().method() === "PUT" && r.ok());
  notify("thread/status/changed", { threadId: "Second", status: { type: "active", activeFlags: [] } });
  if (await dot.count()) throw Error("Status change marked the thread unread");
  const activity = write();
  notify("item/completed", {
    threadId: "Second",
    item: { id: "msg-1", type: "agentMessage", text: "Done" },
  });
  await activity;
  await dot.waitFor();
  for (const colorScheme of ["light", "dark"]) {
    await page.emulateMedia({ colorScheme });
    if (!await dot.evaluate((el) => {
      const rect = el.getBoundingClientRect();
      return rect.width >= 8 && rect.height >= 8 &&
        getComputedStyle(el).backgroundColor !== "rgba(0, 0, 0, 0)";
    })) throw Error("Invisible unread marker in " + colorScheme);
  }
  await page.reload();
  await dot.waitFor();
  const peer = await page.context().newPage();
  const notifyPeer = await open(peer);
  const peerDot = card(peer, "Second").getByRole("img", { name: "Unread" });
  await peerDot.waitFor();
  await page.bringToFront();
  await action("Second", "Pin");
  await peer.locator(".navigation-thread[data-pinned]").filter({ hasText: "Second" }).waitFor();
  if (!await dot.isVisible()) throw Error("Pin marked the thread read");
  await second.getByRole("link").click();
  await page.locator("#composer-text").waitFor();
  await dot.waitFor({ state: "hidden" });
  await peerDot.waitFor({ state: "hidden" });
  // Hold the other tab's PUT until after the active tab has acknowledged
  // the very same update. The server response must converge both cards.
  const delayed = Promise.withResolvers();
  await peer.route("**/api/threads/state/demo/Second", (route) => delayed.resolve(route), { times: 1 });
  const completion = {
    threadId: "Second",
    turn: {
      id: "later",
      completedAt: 520,
      status: "completed",
      items: [{ id: "msg-2", type: "agentMessage", text: "Later update" }],
    },
  };
  await page.locator("#composer-text").click();
  notifyPeer("turn/completed", completion);
  await peerDot.waitFor();
  const stale = await delayed.promise;
  const read = write();
  notify("turn/completed", completion);
  if ((await (await read).json()).unread) throw Error("Focused completion was unread");
  await stale.continue();
  await peerDot.waitFor({ state: "hidden" });
  if (await dot.count()) throw Error("Background update undid the foreground read");
  await action("Second", "Unpin");
  await peer.locator(".navigation-thread[data-pinned]").waitFor({ state: "hidden" });
  await peer.close();
  await page.getByRole("button", { name: "New thread", exact: true }).first().click();
  await page.locator("#new-text").waitFor();
  notify("thread/status/changed", { threadId: "Second", status: { type: "active", activeFlags: [] } });
  notify("item/completed", {
    threadId: "Second",
    item: { id: "msg-3", type: "agentMessage", delivery: "async", text: "Async update" },
  });
  await dot.waitFor();
  for (const width of [1280, 768, 390]) {
    await page.setViewportSize({ width, height: 844 });
    if (width < 900) {
      await page.getByRole("button", { name: "Show sidebar" }).click();
    }
    await dot.waitFor();
    const geometry = await second.evaluate((row) => {
      const center = (selector) => {
        const rect = row.querySelector(selector).getBoundingClientRect();
        return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
      };
      const menu = center("button svg");
      const time = center(".tabular-nums");
      const marker = center(".unread-dot");
      const status = center(".metadata:last-child svg:last-child");
      const button = row.querySelector("button").getBoundingClientRect();
      return { dx: Math.max(Math.abs(menu.x - marker.x), Math.abs(menu.x - status.x)),
        dy: Math.abs(menu.y - time.y), target: Math.min(button.width, button.height) };
    });
    if (geometry.dx > 0.5 || geometry.dy > 0.5 || (width === 390 && geometry.target < 44))
      throw Error("Misaligned thread controls at " + width + ": " + JSON.stringify(geometry));
    if (width < 900) await page.getByRole("button", { name: "Hide sidebar" }).click();
  }
  await page.setViewportSize({ width: 1280, height: 800 });
  await action("Third", "Delete");
  const dialog = page.getByRole("dialog", { name: "Delete this thread?" });
  await dialog.getByRole("button", { name: "Cancel" }).click();
  if (actions.length) throw Error("Cancelled deletion sent a request");
  await action("Third", "Delete");
  const confirm = dialog.getByRole("button", { name: "Delete", exact: true });
  await confirm.click();
  await dialog.getByRole("alert").waitFor();
  await confirm.click();
  await card(page, "Third").waitFor({ state: "detached" });
  await action("Second", "Archive");
  await second.waitFor({ state: "detached" });
  if (JSON.stringify(actions) !== JSON.stringify([
    ["thread/delete", "Third"], ["thread/delete", "Third"], ["thread/archive", "Second"],
  ])) throw Error("Wrong thread actions: " + JSON.stringify(actions));

  // Switch to the All threads workbench, filter by project in the sidebar, and verify thread actions.
  await page.getByRole("button", { name: "Threads on Demo", exact: true }).click();
  await page.getByRole("button", { name: /demo/ }).click();
  const workbenchAction = async (name, label) => {
    await page.getByRole("button", { name: "Thread actions for " + name, exact: true }).click();
    await page.getByRole("menuitem", { name: label, exact: true }).click();
  };
  await workbenchAction("Fourth", "Pin");
  await workbenchAction("Fourth", "Archive");
  await page.getByRole("button", { name: "Thread actions for Fourth", exact: true }).waitFor({ state: "detached" });
  await workbenchAction("First", "Delete");
  const wbDialog = page.getByRole("dialog", { name: "Delete this thread?" });
  await wbDialog.getByRole("button", { name: "Delete", exact: true }).click();
  await page.getByRole("button", { name: "Thread actions for First", exact: true }).waitFor({ state: "detached" });
  if (JSON.stringify(actions) !== JSON.stringify([
    ["thread/delete", "Third"], ["thread/delete", "Third"], ["thread/archive", "Second"],
    ["thread/archive", "Fourth"], ["thread/delete", "First"],
  ])) throw Error("Wrong workbench thread actions: " + JSON.stringify(actions));
}
