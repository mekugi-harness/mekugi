async (page) => {
  const base = new URL(page.url()).origin;
  const saved = await page.request.put(base + "/api/machines/demo", {
    data: { label: "Demo", endpoint: base, token: "fixture" },
  });
  if (!saved.ok()) throw Error(await saved.text());
  const threads = ["First", "Second", "Third", "Fourth"].map((name, index) => ({
    id: name, name, cwd: "/projects/demo", status: { type: "idle" }, updatedAt: 500 - index,
  }));
  threads.push({ ...threads[0],id:"Shortcut",name:"Shortcut",updatedAt:490 });
  const actions = [];
  const message = (id, text) => ({ id, type: "agentMessage", text });
  const updates = Array.from({ length: 50 }, (_, i) => message("later-" + i, "Later update " + i));
  const longText = updates.map((item) => item.text).join("\n\n");
  const firstUnread = message("msg-1", "First unseen reply");
  const earlier = {
    id: "turn", status: "completed",
    items: [...updates.map((item) => message("old-" + item.id, "Already seen")), firstUnread,
      message("next", "Second unseen reply")],
  };
  const latest = { id: "recent", status: "completed", items: updates };
  const open = async (tab) => {
    tab.setDefaultTimeout(4000);
    await tab.setViewportSize({ width: 1280, height: 800 });
    let notify;
    await tab.routeWebSocket("**/api/control", (socket) => {
      const send = (data) => socket.send(JSON.stringify({ jsonrpc: "2.0", ...data }));
      notify = (method, params, id) => send({ method, params, id });
      socket.onMessage((raw) => {
        const { id, method, params } = JSON.parse(raw);
        if (id === undefined || !method) return;
        const thread = threads.find((t) => t.id === params?.threadId);
        if (method === "initialize") return send({ id, result: { userAgent: "Cards fixture" } });
        if (method === "thread/name/set") {
          thread.name = params.name;
          notify("thread/name/updated", { threadId: thread.id, threadName: params.name });
          return send({ id, result: {} });
        }
        if (method === "thread/fork") {
          const branch = { ...thread, id: thread.id + "-fork", name: thread.name + " fork" };
          threads.push(branch);
          return send({ id, result: { thread: branch } });
        }
        if (method === "thread/resume") {
          const initialTurnsPage = thread?.id === "Second"
            ? { data: [latest], nextCursor: "older" }
            : thread?.id === "cli"
              ? { data: [{ id: "reply", status: "completed", items: [
                  { id: "request", type: "userMessage", content: [
                    { type: "text", text: longText, text_elements: [] },
                  ] },
                  message("tail", "Unread at the very end"),
                ] }] }
              : { data: [] };
          return send({ id, result: { thread, model: "fixture", initialTurnsPage } });
        }
        if (method === "thread/turns/list" && params.cursor === "older")
          return send({ id, result: { data: [earlier] } });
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
    return (method, params, id) => notify(method, params, id);
  };
  const card = (tab, name) => tab.locator(".navigation-thread").filter({ hasText: name });
  const action = async (name, label) => {
    await card(page, name).getByRole("button").click();
    await page.getByRole("menuitem", { name: label, exact: true }).click();
  };
  const alerts = await page.context().newPage();
  await alerts.addInitScript(() => {
    window.notices = [];
    window.Notification = class extends EventTarget {
      static permission = "default";
      static async requestPermission() {
        if (!navigator.userActivation.isActive) throw Error("Missing user gesture");
        return this.permission = "granted";
      }
      constructor(title, options) {
        super();
        Object.assign(this, { title, ...options });
        window.notices = window.notices.filter((notice) => notice.tag !== this.tag);
        window.notices.push(this);
      }
      close() { this.closed = true; }
    };
  });
  const signal = await open(alerts);
  const toasts = alerts.getByRole("region", { name: "Notifications" });
  if (await alerts.evaluate(() => Notification.permission !== "default"))
    throw Error("Loading the app requested permission");
  await alerts.getByRole("button", { name: "Enable browser notifications" }).click();
  const disable = alerts.getByRole("button", { name: "Disable browser notifications" });
  await disable.waitFor();
  const target = { threadId: "Second", turnId: "turn", itemId: "push" };
  signal("thread/status/changed", {
    threadId: "Second", status: { type: "active", activeFlags: ["waitingOnApproval"] },
  });
  await toasts.getByRole("link", { name: /Second.*Approval needed/ }).waitFor();
  signal("shellGuard/requestApproval", {
    ...target, kind: "remoteWrite", executable: "git", argv: ["push"], cwd: "/projects/demo",
  }, 81);
  signal("thread/status/changed", {
    threadId: "Second", status: { type: "active", activeFlags: ["waitingOnApproval"] },
  });
  signal("thread/pendingQuestions/changed", { threadIds: ["Third"] });
  const approval = toasts.getByRole("link", { name: /Second.*Demo.*Remote write approval/ });
  await approval.waitFor();
  const question = toasts.getByRole("article").filter({ hasText: "Third" });
  await question.waitFor();
  if (await question.evaluate((card) => getComputedStyle(card).boxShadow !== "none" ||
    [...card.querySelectorAll("*")].some((el) => getComputedStyle(el).textDecorationLine.includes("underline"))))
    throw Error("Unexpected notification shadow or underline");
  await question.click({ position: { x: 2, y: 24 } });
  await alerts.getByRole("heading", { name: "Third", exact: true }).waitFor();
  signal("thread/pendingQuestions/changed", { threadIds: [] });
  await alerts.waitForFunction(() => window.notices.some((n) => n.title === "Third" && n.closed));
  await alerts.evaluate(() => {
    const request = window.notices.find((n) => n.title === "Second" && !n.closed);
    if (window.notices.filter((n) => !n.closed).length !== 1 || !request.body.includes("Remote write approval"))
      throw Error("Missing or repeated browser notification");
    request.dispatchEvent(new Event("click"));
  });
  await alerts.getByRole("heading", { name: "Second", exact: true }).waitFor();
  signal("shellGuard/requestApproval", {
    ...target, itemId: "tag", kind: "remoteWrite", executable: "git", argv: ["tag"], cwd: "/projects/demo",
  }, 83);
  await alerts.waitForFunction(() => window.notices.some((n) =>
    n.title === "Second" && !n.closed && !n.silent && n.body.includes("Remote write approval")));
  await approval.nth(1).waitFor();
  signal("serverRequest/resolved", { threadId: "Second", requestId: 81 });
  await approval.nth(1).waitFor({ state: "detached" });
  await approval.waitFor();
  signal("serverRequest/resolved", { threadId: "Second", requestId: 83 });
  await approval.waitFor({ state: "detached" });
  await disable.click();
  const before = await alerts.evaluate(() => window.notices.length);
  signal("item/commandExecution/requestApproval", {
    ...target, kind: "humanCommand", reason: "Auto-review requested confirmation", command: "deploy",
  }, 82);
  await toasts.getByRole("link", { name: /One-time human approval: Auto-review requested confirmation/ }).waitFor();
  await toasts.getByRole("button", { name: "Dismiss notification" }).click();
  await toasts.getByRole("link").waitFor({ state: "detached" });
  await card(alerts, "Second").locator(".lucide-bell").waitFor();
  if (await alerts.evaluate(() => window.notices.length) !== before)
    throw Error("Browser notifications continued after opt-out");
  await alerts.close();

  // The list can materialize the first message before the open stream has a preview.
  const fresh = { id: "fresh", name: null, preview: "# Review notes.", cwd: "/projects/demo",
    status: { type: "idle" }, updatedAt: 400 };
  threads.push(fresh);
  const tab = await page.context().newPage();
  const publish = await open(tab);
  await card(tab, "Review notes").waitFor();
  fresh.preview = "";
  await card(tab, "Review notes").getByRole("link").click();
  const heading = tab.locator("h1");
  await heading.filter({ hasText: "Review notes" }).waitFor();
  fresh.cwd = "/projects/other";
  publish("thread/settings/updated", { threadId: fresh.id, threadSettings: { cwd: fresh.cwd } });
  await tab.waitForFunction(() => document.title === "Review notes · Mekugi");
  fresh.name = "Verify release";
  fresh.preview = "# Review notes.";
  publish("thread/name/updated", { threadId: fresh.id, threadName: fresh.name });
  for (const refresh of [false, true]) {
    if (refresh) await tab.reload();
    await card(tab, fresh.name).waitFor();
    await heading.filter({ hasText: fresh.name }).waitFor();
    await tab.waitForFunction(() => document.title === "Verify release · Mekugi");
  }
  await tab.close();
  threads.pop();

  const notify = await open(page);
  const showOrder = async (...names) => {
    await page.waitForFunction((names) => {
      const cards = document.querySelectorAll(".navigation-thread");
      return names.every((name, index) => cards[index]?.textContent.includes(name));
    }, names);
  };
  const active = (threadId, ...activeFlags) =>
    notify("thread/status/changed", { threadId, status: { type: "active", activeFlags } });
  active("First", "waitingOnRetry");
  active("Second", "waitingOnCommand");
  active("Third");
  notify("thread/pendingQuestions/changed", { threadIds: ["Fourth"] });
  active("Shortcut", "waitingOnApproval");
  await showOrder("Shortcut", "Fourth", "Third", "Second", "First");
  notify("thread/wakeups/changed", { nextAt: { First: 1 } });
  await showOrder("Shortcut", "Fourth", "First", "Third", "Second");
  notify("thread/wakeups/changed", { nextAt: {} });
  notify("thread/pendingQuestions/changed", { threadIds: [] });
  for (const { id: threadId, status } of threads)
    notify("thread/status/changed", { threadId, status });
  await showOrder("First", "Second", "Third", "Fourth", "Shortcut");
  const second = card(page, "Second");
  const dot = second.getByRole("img", { name: "Unread" });
  if (await dot.count()) throw Error("Existing thread started unread");
  const write = () => page.waitForResponse((r) => r.url().endsWith("/api/threads/state/demo/Second") &&
    r.request().method() === "PUT" && r.ok());
  notify("thread/status/changed", { threadId: "Second", status: { type: "active", activeFlags: [] } });
  if (await dot.count()) throw Error("Status change marked the thread unread");
  const bell = second.locator(".lucide-bell");
  const waiting = (flags) => notify("thread/status/changed", {
    threadId: "Second", status: { type: "active", activeFlags: flags },
  });
  const resolve = (requestId) => notify("serverRequest/resolved", { threadId: "Second", requestId });
  const prompt = { threadId: "Second", turnId: "turn", itemId: "cmd" };
  notify("item/commandExecution/requestApproval", prompt, 71);
  await bell.waitFor();
  waiting(["waitingOnApproval"]);
  notify("item/commandExecution/requestApproval", { ...prompt, itemId: "another" }, 72);
  resolve(71);
  notify("thread/name/updated", { threadId: "Second", threadName: "Second pending" });
  await second.getByRole("link", { name: /Second pending/ }).waitFor();
  await bell.waitFor();
  resolve(72);
  await bell.waitFor({ state: "detached" });
  notify("thread/name/updated", { threadId: "Second", threadName: "Second" });
  notify("thread/pendingQuestions/changed", { threadIds: ["Second"] });
  await bell.waitFor();
  waiting(["waitingOnApproval"]);
  notify("thread/pendingQuestions/changed", { threadIds: [] });
  await second.getByRole("link", { name: /Waiting for approval/ }).waitFor();
  await bell.waitFor();
  waiting([]);
  await bell.waitFor({ state: "detached" });
  if (await dot.count()) throw Error("Prompt state changed read status");
  const activity = write();
  notify("item/completed", {
    threadId: "Second",
    turnId: earlier.id, item: firstUnread,
  });
  notify("item/completed", { threadId: "Second", turnId: earlier.id, item: earlier.items.at(-1) });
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
  const latestButton = page.getByRole("button", { name: "Latest", exact: true });
  const atUnread = async (text) => {
    await latestButton.waitFor();
    await page.waitForFunction((text) => {
      const view = document.querySelector(".transcript-scroller")?.getBoundingClientRect();
      const row = [...document.querySelectorAll("[data-entry]")].find((el) => el.textContent.includes(text));
      const top = row?.getBoundingClientRect().top;
      return view && top >= view.top - 1 && top < view.top + 40;
    }, text);
  };
  await atUnread(firstUnread.text);
  waiting(["waitingOnApproval"]);
  notify("item/commandExecution/requestApproval", { ...prompt, command: "pwd" }, 73);
  await bell.waitFor();
  await page.getByRole("button", { name: "Allow once" }).click();
  // No follow-up status or turn completion is necessary to clear our response.
  await bell.waitFor({ state: "detached" });
  await second.getByRole("link", { name: /Working/ }).waitFor();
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
  await atUnread(firstUnread.text);
  await latestButton.click();
  await latestButton.waitFor({ state: "hidden" });
  // A slow phone swipe must detach even before it covers a full line.
  await page.setViewportSize({ width: 390, height: 844 });
  const scroller = page.locator(".transcript-scroller");
  await scroller.evaluate((el) => el.scrollTop -= 12);
  await latestButton.waitFor();
  await page.setViewportSize({ width: 390, height: 784 });
  await scroller.evaluate(async (el) => {
    const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
    for (let i = 0; i < 12; i++) {
      const y = el.getBoundingClientRect().top + 80;
      const row = document.elementFromPoint(195, y)?.closest("[data-entry-id]");
      if (!row) throw Error("Empty space in phone transcript");
      const before = row.getBoundingClientRect().top;
      el.scrollTop -= 72;
      await frame();
      await frame();
      if (!row.isConnected || Math.abs(row.getBoundingClientRect().top - before - 72) > 1)
        throw Error("Phone transcript jumped at step " + i);
    }
  });
  await latestButton.click();
  await latestButton.waitFor({ state: "hidden" });
  await page.setViewportSize({ width: 1280, height: 800 });
  // A detached thread gets a global result receipt, not transcript events.
  notify("thread/status/changed", { threadId: "Second", status: { type: "idle" } });
  const cli = { id: "cli", name: null, preview: "", cwd: "/src/unused", status: { type: "idle" } };
  notify("thread/started", { thread: cli });
  active("Third");
  await showOrder("Third", "Second");
  if (await card(page, "unused").count()) throw Error("Pre-turn CLI thread appeared");
  active("cli");
  await card(page, "unused").waitFor();
  notify("thread/readState/changed", {
    threadId: "cli",
    readState: { firstUnread: { type: "turn", turnId: "reply" }, revision: "new" },
  });
  notify("thread/status/changed", { threadId: "cli", status: { type: "idle" } });
  notify("thread/status/changed", { threadId: "Third", status: { type: "idle" } });
  await card(page, "unused").getByRole("img", { name: "Unread" }).waitFor();
  await showOrder("unused", "Second");
  // Even when the anchor is at the bottom, new output must not pull it away.
  threads.push(cli);
  await card(page, "unused").getByRole("link").click();
  await latestButton.waitFor();
  const tail = page.getByText("Unread at the very end", { exact: true });
  await tail.waitFor();
  notify("item/completed", { threadId: "cli", turnId: "reply",
    item: message("extra", "Another result\n\n" + longText) });
  await page.getByText("Another result", { exact: true }).waitFor();
  if (!await tail.evaluate((el) => {
    const view = el.closest(".transcript-scroller").getBoundingClientRect();
    const rect = el.getBoundingClientRect();
    return rect.top >= view.top && rect.bottom <= view.bottom + 1;
  })) throw Error("New output displaced the unread reply");
  await latestButton.waitFor();
  await second.getByRole("link").click();
  threads.pop();
  notify("thread/archived", { threadId: "cli" });
  await action("Second", "Unpin");
  await peer.locator(".navigation-thread[data-pinned]").waitFor({ state: "hidden" });
  await peer.setViewportSize({ width: 390, height: 844 });
  await peer.goto(base + "/?cards");
  await card(peer, "First").waitFor();
  await peer.getByRole("button", { name: "Threads on Demo" }).click();
  await peer.getByRole("heading", { name: "Demo", exact: true }).waitFor();
  await peer.reload();
  await card(peer, "First").waitFor();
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
  const notifications = page.getByRole("region", { name: "Notifications" });
  // Six real undo windows would consume half the fixture's entire deadline.
  await page.clock.install();
  const commitUndo = () => page.clock.fastForward(5100);
  const undoToast = (label) => notifications.getByRole("status").filter({ hasText: label });
  await action("Third", "Delete");
  await card(page, "Third").waitFor({ state: "detached" });
  const deleteToast = undoToast("Thread deleted");
  await deleteToast.waitFor();
  await deleteToast.getByRole("button", { name: "Undo" }).click();
  await card(page, "Third").waitFor();
  if (actions.length) throw Error("Cancelled deletion sent a request");
  await action("Third", "Delete");
  await card(page, "Third").waitFor({ state: "detached" });
  await commitUndo();
  await notifications.getByRole("alert").waitFor({ timeout: 10000 });
  await card(page, "Third").waitFor();
  await notifications.getByRole("button", { name: "Dismiss notification" }).click();
  await action("Third", "Delete");
  await card(page, "Third").waitFor({ state: "detached" });
  await commitUndo();
  await deleteToast.waitFor({ state: "detached", timeout: 10000 });
  await page.waitForFunction(() => true);
  if (await card(page, "Third").count()) throw Error("Deleted thread reappeared");
  await second.getByRole("link").click();
  await page.locator("#composer-text").waitFor();
  const current = page.url();
  const trigger = page.getByRole("button", {name:"Thread actions", exact:true});
  await trigger.click();
  await page.getByRole("menuitem", { name: "Pin", exact: true }).click();
  await page.locator(".navigation-thread[data-pinned]").filter({ hasText: "Second" }).waitFor();
  await action("Second", "Unpin");
  await action("First", "Rename");
  const rowName = page.getByRole("textbox", { name: "Thread name" });
  if (await rowName.inputValue() !== "First") throw Error("Inactive row used active title");
  await rowName.fill("Edited first");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await card(page, "Edited first").waitFor();
  if (page.url() !== current) throw Error("Rename changed the active transcript");
  await action("Edited first", "Rename");
  await rowName.fill("First");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await card(page, "First").waitFor();
  await trigger.press("Enter");
  const menu = page.getByRole("menu", {name:"Thread actions"});
  await menu.getByRole("menuitem", {name:"Rename"}).click();
  const name = page.getByRole("textbox", {name:"Thread name"});
  await name.waitFor();
  if (await name.inputValue() !== "Second") throw Error("Wrong rename target");
  await page.keyboard.press("Escape");
  await name.waitFor({state:"hidden"});
  await page.waitForFunction(() => document.activeElement?.ariaLabel === "Thread actions");
  const archiveToast = undoToast("Thread archived");
  await trigger.click();
  await menu.getByRole("menuitem", {name:"Delete"}).click();
  await deleteToast.waitFor();
  await deleteToast.getByRole("button", { name: "Undo" }).click();
  await page.locator("#composer-text").waitFor();
  await trigger.click();
  await menu.getByRole("menuitem", {name:"Archive"}).click();
  await archiveToast.waitFor();
  await archiveToast.getByRole("button", { name: "Undo" }).click();
  await page.keyboard.press("Control+Shift+e");
  await archiveToast.waitFor();
  await archiveToast.getByRole("button", { name: "Undo" }).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Shortcuts", exact: true }).click();
  const change = page.getByRole("button", { name: "Change shortcut for Archive thread" });
  await change.click();
  await page.keyboard.press("Control+k");
  await page.getByText("Already assigned to Search.").waitFor();
  await page.keyboard.press("Control+Shift+j");
  await change.locator("kbd").filter({ hasText: /^J$/ }).waitFor();
  const keys = await change.locator("kbd").allTextContents();
  if (keys.join(" ") !== "Ctrl ⇧ J") throw Error("Wrong shortcut: " + keys.join(" "));
  await page.getByRole("button", { name: "Close dialog" }).click();
  await page.reload();
  await page.locator("#composer-text").waitFor();
  await page.keyboard.press("Control+Shift+e");
  if (await archiveToast.count()) throw Error("Old shortcut still active");
  await page.keyboard.press("Control+Shift+j");
  await archiveToast.waitFor();
  await archiveToast.getByRole("button", { name: "Undo" }).click();
  const archiveItem = menu.getByRole("menuitem", { name: "Archive", exact: true });
  await trigger.click();
  await archiveItem.getByText("Ctrl+⇧+J").waitFor();
  await page.keyboard.press("Escape");
  await second.getByRole("button").click();
  await archiveItem.getByText("Ctrl+⇧+J").waitFor();
  await page.keyboard.press("Control+Shift+j");
  await second.waitFor({ state: "detached" });
  await commitUndo();
  await archiveToast.waitFor({ state: "detached", timeout: 10000 });
  await page.locator("#composer-text").waitFor();
  await card(page, "First").waitFor();
  if (page.url() !== current) throw Error("Archive changed the active transcript");
  if (JSON.stringify(actions) !== JSON.stringify([
    ["thread/delete", "Third"], ["thread/delete", "Third"], ["thread/archive", "Second"],
  ])) throw Error("Wrong thread actions: " + JSON.stringify(actions));

  const shortcut = card(page, "Shortcut");
  await shortcut.getByRole("link").click();
  await page.getByRole("heading", {name:"Shortcut", exact:true}).waitFor();
  await page.keyboard.press("Control+Shift+j");
  await shortcut.waitFor({state:"detached"});
  await archiveToast.waitFor();
  await card(page, "First").getByRole("link").click();
  await page.getByRole("heading", {name:"First", exact:true}).waitFor();
  // The toast disappears before the RPC returns. Wait for listing cleanup.
  const removed = page.waitForResponse((r) => r.url().includes("/api/threads/state/demo/") &&
    r.request().method() === "DELETE" && r.ok(), { timeout: 10000 });
  await commitUndo();
  await removed;
  await archiveToast.waitFor({ state: "detached" });
  if (actions.at(-1)?.[1] !== "Shortcut")
    throw Error("Archive followed navigation: " + JSON.stringify(actions));
  if (await shortcut.count() || !(await card(page, "First").count()))
    throw Error("Archive restored the original row or removed the new selection");

  await action("First", "Fork");
  await page.getByRole("heading", { name: "First fork", exact: true }).waitFor();

  // Switch to the All threads workbench, filter by project in the sidebar, and verify thread actions.
  await page.getByRole("button", { name: "Threads on Demo", exact: true }).click();
  await page.getByRole("button", { name: /demo/ }).click();
  const workbenchAction = async (name, label) => {
    await page.getByRole("button", { name: "Thread actions for " + name, exact: true }).click();
    await page.getByRole("menuitem", { name: label, exact: true }).click();
  };
  await workbenchAction("Fourth", "Pin");
  await page.getByRole("button", { name: "Thread actions for Fourth", exact: true }).click();
  await archiveItem.getByText("Ctrl+⇧+J").waitFor();
  await archiveItem.press("Control+Shift+j");
  await page.getByRole("button", { name: "Thread actions for Fourth", exact: true }).waitFor({ state: "detached" });
  await commitUndo();
  await archiveToast.waitFor({ state: "detached", timeout: 10000 });
  await workbenchAction("First", "Delete");
  await page.getByRole("button", { name: "Thread actions for First", exact: true }).waitFor({ state: "detached" });
  await commitUndo();
  await deleteToast.waitFor({ state: "detached", timeout: 10000 });
  if (JSON.stringify(actions) !== JSON.stringify([
    ["thread/delete", "Third"], ["thread/delete", "Third"], ["thread/archive", "Second"],
    ["thread/archive", "Shortcut"], ["thread/archive", "Fourth"], ["thread/delete", "First"],
  ])) throw Error("Wrong workbench thread actions: " + JSON.stringify(actions));

  const agent = {
    id: "review", label: "Antigravity", kind: "agy", ready: true, defaultCwd: "/work",
    agentCapabilities: { sessionCapabilities: { fork: {}, close: {} } },
  };
  const agentItems = [{ kind: "assistant", id: "old", text: "Already seen" }];
  let publishAcp;
  await page.routeWebSocket("**/api/acp", (socket) => {
    publishAcp = (itemId, text) => {
      agentItems.push({ kind: "assistant", id: itemId, text });
      socket.send(JSON.stringify({
        jsonrpc: "2.0", method: "session/update", params: {
          agentId: agent.id, sessionId: "source", update: {
            sessionUpdate: "agent_message_chunk", itemId, generation: 1, sequence: 1,
            content: { type: "text", text },
          },
        },
      }));
    };
    socket.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      const reply = (result) => socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      if (method === "initialize") return reply({ agents: [agent] });
      if (method === "session/list")
        return reply({ sessions: [{ sessionId: "source", title: "Source" }] });
      if (method === "session/fork" && params.agentId === agent.id && params.sessionId === "source")
        return reply({ sessionId: "branch" });
      if (method === "bridge/session/snapshot")
        return reply({ attached: true, title: params.sessionId === "branch" ? "Branch" : "Source",
          items: params.sessionId === "source" ? agentItems : [] });
      reply({});
    });
  });
  await page.goto(base + "/?agent#machine=demo&acp=review&session=source");
  await page.getByRole("heading", { name: "Source", exact: true }).waitFor();
  await trigger.click();
  await menu.getByRole("menuitem", { name: "Rename" }).click();
  const info = page.getByRole("button", { name: "Where is the name saved?" });
  await info.press("Enter");
  const hint = page.getByText(/saved in Mekugi only/);
  await hint.waitFor();
  await page.keyboard.press("Escape");
  await hint.waitFor({ state: "hidden" });
  await name.fill("Review notes");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await page.getByRole("heading", { name: "Review notes" }).waitFor();
  await trigger.click();
  await menu.getByRole("menuitem", { name: "Fork" }).click();
  await page.getByRole("heading", { name: "Branch", exact: true }).waitFor();
  await card(page, "Review notes").waitFor();
  publishAcp("reply", "First unseen agent reply");
  publishAcp("later", longText);
  const source = card(page, "Review notes");
  await source.getByRole("img", { name: "Unread" }).waitFor();
  await source.getByRole("link").click();
  await atUnread("First unseen agent reply");
}
