async (page) => {
  // Separate connector paths, deliberately colliding thread IDs. No live server or credentials.
  const peers = ["Studio", "Runner", "Archive"];
  const messages = [];
  const notify = [];
  const failures = [];
  const threads = [
    [
      { id: "shared", name: "Review keyboard controls", cwd: "/src/design",
        updatedAt: Math.floor(Date.now() / 1000) - 7200, status: { type: "idle" } },
      { id: "wait", name: "Check migration order", cwd: "/src/data",
        status: { type: "active", activeFlags: ["waitingOnUserInput"] } },
    ],
    [{ id: "shared", name: "Build Linux packages", updatedAt: Math.floor(Date.now() / 1000) - 60, cwd: "/src/release", status: { type: "idle" } }],
    [],
  ];
  const history = [{
    id: "history", status: "completed", items: [
      { id: "hook", type: "hookRun", run: {
        id: "startup", eventName: "sessionStart", status: "completed", entries: [],
      } },
      ...Array.from({ length: 34 }, (_, i) => ({
        id: "reply-" + i, type: "agentMessage", text: "Review note " + i,
      })),
    ],
  }];
  const savedTurn = (name) => {
    const text = name + " attachment contents";
    return { id: "same-turn", status: "completed", items: [
      { id: "request", type: "userMessage",
        content: [{ type: "text", text: name + " request", text_elements: [] }] },
      { id: "same-item", type: "functionCallOutput", namespace: "context", name: "attachments",
        output: [{ type: "input_text", text }],
        sourceReceipts: [
          { reference: "@same.txt", content: { type: "output", part: 0, start: 0, end: text.length } },
        ] },
      { id: "reply", type: "agentMessage", text: name + " reply" },
    ] };
  };
  const studioResume = Promise.withResolvers();
  const studioSubtree = Promise.withResolvers();
  let holdStudio = true;
  // Native lists Guardian reviewers under subAgentOther; the sidebar must hide them.
  const reviewer = { id: "reviewer", name: "Guardian review", cwd: "/src/design",
    threadSource: "guardian_review", parentThreadId: "shared", status: { type: "idle" } };
  const storedReviewer = { ...reviewer, id: "stored-reviewer", threadSource: null,
    source: { subAgent: { other: "guardian" } } };
  const listed = (i) => (i === 0 ? [...threads[0], reviewer, storedReviewer] : threads[i]);
  let offline = true;
  let failList = false;
  let acceptStart = false;
  const firstTurn = Promise.withResolvers();
  let delayed;
  const check = (condition, reason) => { if (!condition) throw new Error(reason); };
  page.on("pageerror", (e) => failures.push(e.message));
  await page.routeWebSocket("**/api/control", (socket) => {
    const url = new URL(socket.url());
    const target = peers.findIndex((peer) => url.pathname === "/" + peer + "/api/control");
    let ready = false;
    socket.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      const send = (result) => socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      const fail = (status) => socket.send(JSON.stringify({
        jsonrpc: "2.0", id, error: { code: -32000, message: "Fixture refusal", data: { status } },
      }));
      if (target < 0 || url.search || url.username || url.password) {
        failures.push("Unexpected connector URL");
        return;
      }
      if (method === "initialize") {
        if (target === 2 && !offline && params.token === "fixture-2") return fail(401);
        const expected = target === 2 && !offline ? "fixture-replaced" : "fixture-" + target;
        if (params.token !== expected) failures.push("Credential crossed machines");
        if (target === 2 && offline) return fail(502);
        ready = true;
        notify[target] = (method, params) =>
          socket.send(JSON.stringify({ jsonrpc: "2.0", method, params }));
        return send({ userAgent: "Fleet fixture" });
      }
      if (!ready || params?.token) failures.push("Unexpected authentication sequence");
      if (id === undefined) return;
      messages.push([target, method, params?.threadId, params?.cwd]);
      switch (method) {
        case "thread/list":
          if (failList && target === 0) return fail(503);
          if (delayed && target === 0) return delayed(() => send({ data: listed(0) }));
          return send({ data: params.archived || params.parentThreadId ? [] : listed(target) });
        case "thread/resume": {
          const data = [savedTurn(peers[target])];
          if (target === 0) data.push(...history);
          const resume = () => send({ thread: threads[target].find((t) => t.id === params.threadId),
            model: "fixture", initialTurnsPage: { data } });
          if (target === 0 && holdStudio) {
            holdStudio = false;
            return studioResume.resolve(resume);
          }
          return resume();
        }
        case "thread/subtree/list":
          if (target === 0 && params.threadId === "shared") studioSubtree.resolve();
          return send({ data: [threads[target][0]] });
        case "thread/start":
          if (!acceptStart) return fail(400);
          return send({ thread: { ...threads[target][0], id: "created", name: "New package" },
            model: "fixture" });
        case "turn/start":
          firstTurn.resolve({ target, params });
          return send({ turn: { id: "first" } });
        default:
          send({ data: [] });
      }
    });
  });
  const button = (name, scope = page) =>
    scope.getByRole("button", { name, exact: typeof name === "string" });
  const nav = page.getByRole("navigation", { name: "Threads" });
  const machineMenu = button(/^Switch machine:/, nav);
  const target = (name) => page.getByRole("menuitem", { name: new RegExp("^" + name) });
  const title = (name) => page.getByRole("heading", { name, exact: true });
  const workbench = page.getByRole("main");
  const open = async (i) => {
    await machineMenu.click();
    await target(peers[i]).click();
    await page.clock.runFor(50);
    await title(peers[i]).waitFor();
    check((await machineMenu.getAttribute("aria-label")).includes(peers[i]), "Wrong machine selected");
  };
  const filter = (name) => button(new RegExp("^" + name), workbench);
  const thread = (name) => workbench.getByRole("link", { name: new RegExp(name) });
  const assertList = async (expected) => {
    const names = await workbench.getByRole("link").allTextContents();
    check(names.length === expected.length && expected.every((t, i) => names[i].includes(t.name)),
      "Unexpected threads: " + JSON.stringify(names));
  };
  await page.setViewportSize({ width: 1280, height: 900 });
  const base = new URL(page.url()).origin;
  for (const [i, name] of peers.entries()) {
    if (i) {
      await button("Manage machines", nav).click();
      await button("Add machine").click();
    }
    await page.getByLabel("Machine name").fill(name);
    await page.getByLabel("Connector URL").fill(base + "/" + name);
    await page.getByLabel("Access token").fill("fixture-" + i);
    if (i === 2) {
      // Hold Archive's automatic backoff so only "Retry now" can observe the 401.
      const now = Date.now();
      await page.clock.install({ time: now });
      await page.clock.pauseAt(now + 60_000);
    }
    await button("Connect").click();
    await button(new RegExp(name + ".*" + (i === 2 ? "Offline" : "Connected")), nav).waitFor();
  }
  await machineMenu.click();
  await target("All machines 3").click();
  await page.clock.runFor(50);
  await title("All machines").waitFor();
  await thread("Check migration").waitFor();
  await thread("Build Linux").waitFor();
  const [review, migration] = threads[0];
  await assertList([migration, ...threads[1], review]);
  await page.setViewportSize({ width: 390, height: 844 });
  await nav.getByRole("link", { name: /Build Linux/ }).waitFor();
  await nav.getByRole("link", { name: /Review keyboard/ }).waitFor();
  await page.setViewportSize({ width: 1280, height: 900 });
  await title("All machines").waitFor();
  await button("New thread", nav).click();
  await page.getByTitle("Execution machine", { exact: true }).filter({ hasText: "Archive" }).waitFor();
  check(await button("Start thread").isDisabled(), "Offline draft allowed submission");
  await page.getByTitle("Execution machine", { exact: true }).filter({ hasText: "Archive" }).click();
  await page.getByRole("option", { name: /^Runner/ }).click();
  await page.getByTitle("Execution machine", { exact: true }).filter({ hasText: "Runner" }).waitFor();
  await machineMenu.click();
  await target("All machines 3").click();
  await page.clock.runFor(50);
  await button("New thread", workbench).click();
  await page.getByTitle("Execution machine", { exact: true }).filter({ hasText: "Runner" }).waitFor();
  await open(0);
  await thread("Check migration").waitFor();
  const snapshots = [];
  const capture = async (label, area) => {
    const snapshot = await area.ariaSnapshot();
    snapshots.push(label + "\n" + snapshot.replaceAll(base, "<host>")
      .replace(/#machine=[^&\s"]+/g, "#machine=<id>"));
  };
  await capture("Desktop navigation", nav);
  await capture("Studio workbench", workbench);
  await assertList([migration, review]);

  const examples = [
    { id: "work", name: "Compare connector releases", cwd: "/src/mekugi",
      status: { type: "active", activeFlags: [] } },
    { id: "approval", name: "Approval needed for deployment", cwd: "/src/ops",
      status: { type: "active", activeFlags: ["waitingOnApproval"] } },
    { id: "failed", name: "Repair disconnect handling", cwd: "/src/mekugi",
      status: { type: "systemError" } },
    { id: "unloaded", name: "Review draft", cwd: "/src/notes",
      status: { type: "notLoaded" } },
  ];
  notify[0]("thread/started", { thread: { ...storedReviewer, id: "live-reviewer" } });
  notify[0]("thread/started", { thread: {
    id: "empty-cli", name: null, preview: "", cwd: "/src/unused", status: { type: "idle" },
  } });
  for (const sample of examples)
    notify[0]("thread/started", { thread: { ...sample, preview: "First message" } });
  const notices = page.getByRole("region", { name: "Notifications" });
  await notices.getByRole("link", { name: /Approval needed for deployment.*Studio.*Approval needed/ }).waitFor();
  await capture("Incoming approval", notices.getByRole("article").filter({ hasText: "Approval needed for deployment" }));
  const migrationNotice = notices.getByRole("article").filter({ hasText: "Check migration order" });
  await migrationNotice.getByRole("button", { name: "Dismiss notification" }).click();
  const filters = workbench.getByRole("group", { name: "Filter by activity" });
  const rows = workbench.getByRole("list", { name: "Threads on Studio" });
  await thread("Review draft").waitFor();
  check(await thread("unused").count() === 0, "Pre-turn CLI thread appeared");
  check(await thread("Guardian review").count() === 0, "Live Guardian reviewer appeared");
  for (const width of [1280, 390, 320]) {
    await page.setViewportSize({ width, height: 900 });
    if (width === 390) {
      await nav.getByRole("link", { name: /Review keyboard controls/ }).waitFor();
      check(!await workbench.count(), "Phone opened the workbench without a tap");
      // The paused clock keeps the approval over the phone navigation.
      await button("Dismiss notification", notices).click();
      await button("Threads on Studio", nav).click();
    }
    if (width < 900) await button("Show sidebar", workbench).waitFor();
    check(await filters.evaluate((group) => [...group.querySelectorAll("button")].every((b) => {
      const icon = b.querySelector("svg[aria-hidden=true]");
      const bounds = b.getBoundingClientRect(), container = group.getBoundingClientRect();
      return icon && icon.getBoundingClientRect().width > 0 && bounds.height >= 44 &&
        bounds.left >= container.left - 1 && bounds.right <= container.right + 1;
    })), "Thread filters lost their icon or touch target at " + width);
    for (const [i, sample] of examples.entries()) {
      const row = thread(sample.name);
      if (sample.id === "work")
        check(await row.locator("svg").first().evaluate((svg) =>
          svg.classList.contains("motion-safe:animate-spin") && svg.classList.contains("text-positive")),
          "Running thread lost the sidebar spinner");
      check(await row.evaluate((link, expected) => {
        const label = [...link.querySelectorAll("span")].find((el) =>
          el.children.length === 0 && el.textContent === expected[0]);
        const icon = link.querySelector("[aria-hidden=true]");
        const badge = link.querySelector("[data-slot=badge]");
        if (!label || !icon || !link.textContent.includes(expected[1]) ||
          icon.getBoundingClientRect().right > label.getBoundingClientRect().left) return false;
        const badgeVisible = badge && badge.textContent === expected[1] &&
          badge.getBoundingClientRect().left >= label.getBoundingClientRect().right - 1;
        return Boolean(badgeVisible) === expected[2] && link.scrollWidth <= link.clientWidth;
      }, [sample.name, ["Working", "Waiting for approval", "System error", "Not loaded"][i], i >= 2]),
      "Status should sit by " + sample.name + " at " + width);
    }
  }
  await page.setViewportSize({ width: 1280, height: 900 });
  await capture("Inline thread statuses", rows);
  await filter("All threads").focus();
  await page.keyboard.press("Tab");
  check(await filter("Working").evaluate((b) => b === document.activeElement),
    "Thread filters lost natural keyboard order");
  await page.keyboard.press("Space");
  check(await filter("Working").getAttribute("aria-pressed") === "true",
    "Working filter did not activate via keyboard");
  await assertList([examples[0]]);
  await filter("All threads").click();
  for (const sample of examples) notify[0]("thread/archived", { threadId: sample.id });
  await thread("Review draft").waitFor({ state: "detached" });

  await filter("Needs attention").click();
  await assertList([migration]);
  await filter("All threads").click();
  await button(/^design/, nav).click();
  await assertList([review]);
  await button("Clear workspace filter").click();
  const search = workbench.getByRole("searchbox");
  await search.fill("data");
  await assertList([migration]);
  await search.clear();
  await search.press("Control+k");
  const switcher = page.getByRole("combobox", { name: "Search machines, threads and actions" });
  check(await switcher.evaluate((field) => {
    const popup = getComputedStyle(field.closest('[role="dialog"]'));
    return field === document.activeElement && getComputedStyle(field).outlineStyle === "none" &&
      popup.borderTopWidth === "0px" && popup.boxShadow === "none" &&
      popup.backgroundColor !== "rgba(0, 0, 0, 0)";
  }), "Keyboard switcher should keep focus without an outline, border or shadow");
  await switcher.press("Escape");
  check(await search.evaluate((e) => e === document.activeElement), "Quick switcher lost focus");

  const railSearch = button("Quick switcher", nav);
  const railHide = button("Hide sidebar", nav);
  const railShow = button("Show sidebar");
  const focused = (locator) => locator.evaluate((element) => element === document.activeElement);
  await button("Manage machines", nav).click();
  const saved = page.getByRole("dialog", { name: "Settings" });
  const actions = button("Actions for Runner", saved);
  const runner = saved.getByRole("listitem").filter({
    has: page.getByRole("button", { name: "Actions for Runner", exact: true }),
  });
  const status = await runner.getByText("Connected", { exact: true }).boundingBox();
  const ellipsis = await actions.boundingBox();
  check(Math.abs(status.y + status.height / 2 - ellipsis.y - ellipsis.height / 2) < 1,
    "Machine status and action menu are not aligned in the first row");
  await capture("Saved machines", saved.getByRole("list"));
  await actions.press("Enter");
  const menu = page.getByRole("menu", { name: "Actions for Runner" });
  await menu.waitFor();
  await page.clock.runFor(50);
  await capture("Machine actions", menu);
  await menu.getByRole("menuitem", { name: "Replace token" }).click();
  check(await focused(saved.getByLabel("Access token")), "Token editor lost focus");
  await button("Cancel", saved).click();
  check(await focused(actions), "Cancel did not return to Runner actions");
  await actions.click();
  await page.clock.runFor(50);
  await menu.getByRole("menuitem", { name: "Remove" }).click();
  const confirmation = saved.getByRole("group", { name: "Remove Runner" });
  check(await focused(button("Keep", confirmation)), "Removal did not default to Keep");
  await button("Keep", confirmation).click();
  check(await focused(actions), "Keep did not return to Runner actions");
  await button("Close dialog", saved).click();

  await railSearch.press("Enter");
  await switcher.press("Escape");
  check(await focused(railSearch), "Sidebar search did not restore its keyboard trigger");
  check(!await migrationNotice.isVisible(), "Switcher restored a dismissed notification");
  await page.keyboard.press("Tab");
  check(await focused(railHide), "Search and collapse are not adjacent in the tab order");
  await page.keyboard.press("Enter");
  await nav.waitFor({ state: "hidden" });
  check(await focused(railShow), "Desktop collapse did not focus the reopen control");
  await page.keyboard.press("Enter");
  await nav.waitFor();
  check(await focused(railHide), "Desktop expansion did not restore the header control");

  failList = true;
  await button("Refresh threads on Studio").click();
  await workbench.getByRole("alert").waitFor();
  await assertList([migration, review]);
  failList = false;
  await button("Retry").click();
  await workbench.getByRole("alert").waitFor({ state: "hidden" });

  const pending = new Promise((resolve) => { delayed = resolve; });
  await button("Refresh threads on Studio").click();
  const deliver = await pending;
  await assertList([migration, review]);
  await page.keyboard.press("Control+k");
  await switcher.fill("Runner");
  await switcher.press("Enter");
  await title("Runner").waitFor();
  delayed = undefined;
  deliver();
  notify[0]("thread/status/changed", {
    threadId: "shared", status: { type: "active", activeFlags: [] },
  });
  const trigger = await machineMenu.boundingBox();
  await machineMenu.press("Enter");
  await page.clock.runFor(50);
  await target("Studio").filter({ hasText: "1 working" }).waitFor();
  const picker = await page.getByRole("menu", { name: "Execution machines" }).boundingBox();
  check(picker.y + picker.height <= trigger.y, "Machine menu did not open upwards");
  await page.keyboard.press("Escape");
  await page.clock.runFor(50);
  await target("Studio").waitFor({ state: "hidden" });
  await filter("Working 0").waitFor();
  await assertList(threads[1]);
  await button("New thread", nav).click();
  await page.getByLabel("First message").fill("Only on Runner");
  await button("Start thread").click();
  await page.getByText("Fixture refusal", { exact: true }).waitFor();
  check(JSON.stringify(messages.filter((m) => m[1] === "thread/start")) ===
    JSON.stringify([[1, "thread/start", undefined, "/src/release"]]), "Wrong startup target");

  await open(0);
  await button("New thread", workbench).click();
  check(await page.locator("#new-text").textContent() === "", "First draft crossed machines");
  await open(1);
  await button("New thread", workbench).click();
  check(await page.locator("#new-text").textContent() === "Only on Runner", "First draft lost");
  acceptStart = true;
  await button("Start thread").click();
  await title("New package").waitFor();
  const first = await firstTurn.promise;
  check(first.target === 1 && first.params.threadId === "created" &&
    first.params.input[0].text === "Only on Runner", "First message crossed machines");
  await open(0);
  await thread("Review keyboard").click();
  const resumeStudio = await studioResume.promise;
  await open(1);
  await thread("Build Linux").click();
  await title("Build Linux packages").waitFor();
  const details = page.locator("#activity-details");
  const checkTurn = async (name) => {
    await page.getByText(name + " request", { exact: true }).waitFor();
    await page.getByText(name + " reply", { exact: true }).waitFor();
    const attached = page.locator("[data-entry]").filter({ hasText: "@same.txt" });
    await attached.getByText("@same.txt", { exact: true }).click();
    await attached.getByRole("button", { name: /Open in Details/ }).click();
    await details.getByText(name + " attachment contents", { exact: true }).waitFor();
  };
  await checkTurn("Runner");
  resumeStudio();
  await studioSubtree.promise;
  const runnerDetails = await details.innerText();
  check(runnerDetails.includes("Runner attachment contents") &&
    !runnerDetails.includes("Studio attachment contents"), "Background resume changed Runner Details");
  await open(0);
  await thread("Review keyboard").click();
  await title("Review keyboard controls").waitFor();
  check(await nav.getByText("Guardian review").count() === 0, "Guardian reviewer in sidebar");
  await checkTurn("Studio");
  // The paused clock keeps incoming notices over the Details toolbar.
  const dismiss = notices.getByRole("button", { name: "Dismiss notification" });
  while (await dismiss.count()) await dismiss.first().click();
  await button("Close details", details).click();
  await page.locator("#composer-text").fill("Studio draft");
  const current = nav.getByRole("link", { name: /Review keyboard controls.*design.*Studio.*Updated/ });
  await current.waitFor();
  check(await current.getAttribute("aria-current") === "page", "Active thread not marked");
  const card = await current.innerText();
  check(["design", "2h", "Review keyboard controls", "Studio"].every((text) => card.includes(text)),
    "Thread card missing project, age, title or machine: " + card);
  check(!(await nav.getByRole("link", { name: /Check migration/ }).innerText()).includes("2h"),
    "Thread without a timestamp inherited a neighbor's age");
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  const sessionURL = page.url();
  // Bring the older rows into the virtual transcript before locating the anchor.
  await page.locator(".transcript-scroller").evaluate((el) => new Promise((resolve) => {
    el.addEventListener("scroll", () => resolve(), { once: true });
    el.scrollTop = 0;
  }));
  await page.clock.runFor(100);
  const note = page.getByText("Review note 10", { exact: true });
  // The clock controls animation frames, not native scroll dispatch. Wait
  // for the second scroll before advancing the reading-position frame.
  await note.evaluate((el) => new Promise((resolve) => {
    const viewport = el.closest(".transcript-scroller");
    viewport.addEventListener("scroll", () => resolve(), { once: true });
    el.scrollIntoView({ block: "start" });
  }));
  await button("Latest").waitFor();
  const noteTop = () => note.evaluate((el) => el.getBoundingClientRect().top);
  await page.clock.runFor(100);
  const before = await noteTop();
  // As on Safari, a pointer click need not focus a button before activation.
  await button("Settings", nav).evaluate((b) =>
    b.addEventListener("mousedown", (e) => e.preventDefault(), { once: true }));

  await button("Settings", nav).click();
  await button("Conversation", settings).click();
  await settings.getByRole("combobox", { name: /Hooks visibility/ }).click();
  await page.clock.runFor(150); // Let the picker position itself while reconnects are paused.
  await page.getByRole("option", { name: "All", exact: true }).click();
  check(await page.locator('[data-kind="hook"]').count() === 1, "Hooks did not reveal the hidden run");
  const liveDiff = (area) => area.getByRole("switch", { name: "Live Diff" });
  await liveDiff(settings).click();
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  await page.clock.runFor(100);
  const after = await noteTop();
  check(Math.abs(after - before) < 1,
    "Changing Hooks in Settings moved the reading position from " + before + " to " + after);
  check(await button("Settings", nav).evaluate((b) => b === document.activeElement),
    "Closing Settings lost the footer trigger");
  await button("Display settings").click();
  const display = page.getByRole("dialog", { name: "Display settings", exact: true });
  check(await liveDiff(display).getAttribute("aria-checked") === "false",
    "Quick display did not reflect browser settings");
  await liveDiff(display).click();
  await button("Conversation settings…", display).click();
  check(await liveDiff(settings).getAttribute("aria-checked") === "true",
    "Settings did not reflect quick display");
  await button("Close dialog", settings).click();
  check(page.url() === sessionURL && await page.locator("#composer-text").textContent() === "Studio draft",
    "Settings changed the selected thread or draft");
  await open(1);
  await thread("Build Linux").click();
  await title("Build Linux packages").waitFor();
  check(await page.locator("#composer-text").textContent() === "", "Chat draft crossed machines");
  check(JSON.stringify(messages.filter((m) => m[1] === "thread/resume").map((m) => m.slice(0, 3))) ===
    JSON.stringify([[0, "thread/resume", "shared"], [1, "thread/resume", "shared"]]),
    "Wrong resume target");
  await open(0);
  await thread("Review keyboard").click();
  await title("Review keyboard controls").waitFor();
  check(await page.locator("#composer-text").textContent() === "Studio draft", "Chat draft lost");

  await open(2);
  await title("Connection unavailable").waitFor();
  check(await workbench.getByRole("link").count() === 0 && await button("New thread").count() === 0,
    "Offline machine offered another target");
  await capture("Offline", workbench);
  offline = false;
  await button("Retry now").click();
  await button("Replace token", workbench).click();
  await page.clock.resume();
  await page.getByLabel("Access token").fill("fixture-replaced");
  await button("Reconnect").click();
  await button("Close dialog").click();
  await title("No open threads").waitFor();
  await page.setViewportSize({ width: 390, height: 844 });
  await button("Threads on Archive", nav).click();
  await button("Show sidebar").click();
  check(await machineMenu.evaluate((b) => document.activeElement === b), "Drawer missed current machine");
  const headerFits = await nav.evaluate((element) => {
    const buttons = ["Quick switcher", "Hide sidebar", "New thread"].map((label) =>
      [...element.querySelectorAll("button")].find((button) =>
        (button.getAttribute("aria-label") ?? button.textContent.trim()) === label));
    return element.scrollWidth <= element.clientWidth && buttons.every((button) => {
      if (!button) return false;
      const rect = button.getBoundingClientRect();
      return rect.width >= 44 && rect.height >= 44;
    });
  });
  check(headerFits, "Phone sidebar header overflowed or shrank a touch target");
  await railHide.press("Enter");
  await nav.waitFor({ state: "hidden" });
  check(await focused(railShow), "Phone collapse did not return focus");
  await railShow.press("Enter");
  await nav.waitFor();
  await machineMenu.press("Enter");
  await target("Runner").press("Enter");
  await nav.getByRole("link", { name: /Build Linux/ }).waitFor();
  await button("Threads on Runner", nav).click();
  await title("Runner").waitFor();
  await assertList(threads[1]);
  await button("Show sidebar").click();
  await button("Settings", nav).click();
  await button("Conversation", settings).click();
  await liveDiff(settings).waitFor();
  const sheetFits = await settings.evaluate((el) => el.scrollWidth <= el.clientWidth &&
    [...el.querySelectorAll("button")].filter((b) => b.offsetWidth).every((b) =>
      b.offsetWidth >= 44 && b.offsetHeight >= 44));
  check(sheetFits, "Phone Settings overflowed or shrank a touch target");
  await button("Back to settings", settings).click();
  await button("Close dialog", settings).click();
  check(await button("Show sidebar").evaluate((b) => document.activeElement === b),
    "Closing phone Settings lost the drawer opener");
  check(await nav.count() === 0, "Drawer stayed open");
  check(await workbench.evaluate((e) => e.scrollWidth <= e.clientWidth), "Phone workbench overflow");
  await capture("Phone", workbench);
  await thread("Build Linux").click();
  await title("Build Linux packages").waitFor();
  const longName = "Check packaging and distribution for " + "release".repeat(40);
  notify[1]("thread/name/updated", { threadId: "shared", threadName: longName });
  await title(longName).waitFor();
  for (const width of [320, 390, 640, 900, 1280]) {
    await page.setViewportSize({ width, height: 844 });
    await nav.waitFor({ state: width >= 900 ? "visible" : "hidden" });
    const visible = await button(/^View threads on Runner,/).evaluate((b) => {
      const label = b.querySelector(".truncate");
      const header = b.closest("header");
      return label.clientWidth >= label.scrollWidth && header.clientWidth >= header.scrollWidth;
    });
    check(visible, "Long title hid target at " + width);
    const compact = await page.locator("header").first().evaluate((header) => {
      const bar = header.getBoundingClientRect();
      return bar.height <= 52 && [...header.querySelectorAll("button")].every((control) => {
        const box = control.getBoundingClientRect();
        return box.top >= bar.top && box.bottom <= bar.bottom &&
          (innerWidth >= 640 || (box.width >= 44 && box.height >= 44));
      });
    });
    check(compact, "Header wrapped or shrank a phone action at " + width);
  }
  await page.evaluate(() => { location.hash = "machine=missing&thread=shared"; });
  await title("Choose a machine").waitFor();
  check(await page.locator("#composer-text, #new-text").count() === 0, "Unknown link opened a draft");
  check(messages.filter((m) => m[1] === "turn/start").length === 1, "First message replayed");
  check(!page.url().includes("fixture-") && !(await page.locator("body").innerText()).includes("fixture-"),
    "Credential visible");
  check(!failures.length, failures.join("\n"));
  return snapshots.join("\n\n") + "\n";
}
