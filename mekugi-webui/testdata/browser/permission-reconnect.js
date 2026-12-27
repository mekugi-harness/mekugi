async (page) => {
  // Like the native app-server, permissionProfile/list by threadId fails until
  // thread/resume has loaded the thread. Reconnection must not race the two.
  const thread = { id: "settled", name: "Settle permissions", cwd: "/workspace",
    status: { type: "idle" }, turns: [] };
  const failures = [];
  const lists = [];
  let socket;
  let connections = 0;
  let profile = ":danger-full-access";
  let guard = true;
  const settings = () => ({
    model: "fixture", activePermissionProfile: { id: profile }, remoteWriteGuard: guard,
  });
  const updates = [];
  const relisted = Promise.withResolvers();
  const check = (condition, reason) => { if (!condition) throw new Error(reason); };
  page.on("pageerror", (e) => failures.push(e.message));
  await page.routeWebSocket("**/api/control", (ws) => {
    const connection = ++connections;
    const loaded = new Set();
    socket = ws;
    ws.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      if (id === undefined) return;
      const send = (result) => ws.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      switch (method) {
        case "initialize":
          return send({ userAgent: "Permission fixture" });
        case "thread/list":
          return send({ data: params.archived || params.parentThreadId ? [] : [thread] });
        case "thread/resume":
          // Hold the reconnect resume so an eager catalog request would overtake it.
          return setTimeout(() => {
            loaded.add(params.threadId);
            send({ thread, ...settings(), initialTurnsPage: { data: [] } });
          }, connection > 1 ? 300 : 0);
        case "thread/settings/update":
          updates.push(params);
          profile = params.permissions ?? profile;
          guard = params.remoteWriteGuard ?? guard;
          send({});
          ws.send(JSON.stringify({ jsonrpc: "2.0", method: "thread/settings/updated",
            params: { threadId: thread.id, threadSettings: settings() } }));
          return;
        case "permissionProfile/list":
          lists.push([connection, loaded.has(params.threadId)]);
          if (!loaded.has(params.threadId)) {
            ws.send(JSON.stringify({ jsonrpc: "2.0", id, error: {
              code: -32600, message: "thread not found: " + params.threadId } }));
          } else {
            send({ data: [
              { id: ":read-only", label: "Read only", allowed: true },
              { id: ":workspace", label: "Workspace", allowed: true },
              { id: ":danger-full-access", label: "Full access", allowed: true },
            ] });
          }
          if (connection > 1) relisted.resolve();
          return;
        default:
          return send({ data: [] });
      }
    });
  });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.getByLabel("Machine name").fill("Settings");
  await page.getByLabel("Connector URL").fill(page.url());
  await page.getByLabel("Access token").fill("a".repeat(64));
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByRole("navigation", { name: "Threads" })
    .getByRole("link", { name: /Settle permissions/ }).click();
  const permissions = page.locator('button[title="Permissions"]');
  await permissions.filter({ hasText: "Full access" }).waitFor();
  const toggle = page.getByRole("switch", { name: "Remote write guard" });
  check(await toggle.isChecked(), "Guard should start on");
  await permissions.click();
  await page.getByRole("option", { name: "Workspace" }).click();
  await permissions.filter({ hasText: "Workspace" }).waitFor();
  await toggle.click();
  await page.getByRole("switch", { name: "Remote write guard", checked: false }).waitFor();

  // A connector restart drops the socket; the page reconnects and resumes again.
  socket.close({ code: 1012 });
  await relisted.promise;
  await permissions.filter({ hasText: "Workspace" }).waitFor();
  check(!(await toggle.isChecked()), "Reconnecting must not reset the live guard");
  await toggle.click();
  await page.getByRole("switch", { name: "Remote write guard", checked: true }).waitFor();
  check(updates.length === 3 && updates[0].permissions === ":workspace" &&
    updates[1].remoteWriteGuard === false && updates[2].remoteWriteGuard === true &&
    updates.every((p) => p.threadId === thread.id && Object.keys(p).length === 2),
    "Settings should change independently: " + JSON.stringify(updates));
  const error = page.getByText(/Could not list permissions/);
  if (await error.count()) {
    throw new Error("Permission listing raced thread/resume: " + await error.first().textContent());
  }
  check(lists.every(([, loaded]) => loaded), "Listed before resume: " + JSON.stringify(lists));
  check(failures.length === 0, failures.join("\n"));
  return "ok";
}
