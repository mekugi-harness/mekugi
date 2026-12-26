async (page) => {
  const base = new URL(page.url()).origin;
  const saved = await page.request.put(base + "/api/machines/demo", {
    data: { label: "Demo", endpoint: base, token: "fixture" },
  });
  if (!saved.ok()) throw Error(await saved.text());
  const threadId = "root";
  const turnId = "delegation";
  const thread = {
    id: threadId, name: "Roster", cwd: "/demo", status: { type: "active", activeFlags: [] },
    turns: [],
  };
  const family = [thread];
  let notify;
  await page.routeWebSocket("**/api/control", (socket) => {
    const send = (data) => socket.send(JSON.stringify({ jsonrpc: "2.0", ...data }));
    notify = (method, params) => send({ method, params });
    socket.onMessage((raw) => {
      const { id, method } = JSON.parse(raw);
      if (id === undefined) return;
      if (method === "initialize") return send({ id, result: { userAgent: "Roster fixture" } });
      if (method === "thread/resume")
        return send({ id, result: { thread, model: "fixture", initialTurnsPage: { data: [] } } });
      send({ id, result: { data: method === "thread/list" ? [thread] :
        method === "thread/subtree/list" ? family : [] } });
    });
  });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(base + "/?agents#machine=demo&new=1");
  await page.getByRole("link", { name: /Roster/ }).click();
  const agents = page.locator('[data-inspector-trigger="agents"]');
  await page.getByRole("button", { name: "Agents (1)", exact: true }).waitFor();
  notify("turn/started", { threadId, turn: { id: turnId, status: "inProgress", items: [] } });
  // Successful native starts don't send thread/started or a collab tool call.
  const names = ["fleet", "worker", "proof", "review"];
  for (const id of names) {
    family.push({ ...thread, id, parentThreadId: threadId, agentNickname: id });
    const item = {
      type: "subAgentActivity", kind: "started", id: "spawn-" + id,
      agentThreadId: id, agentPath: "/root/" + id,
    };
    for (const method of ["item/started", "item/completed"]) notify(method, { threadId, turnId, item });
  }
  await agents.click();
  const roster = page.getByRole("tabpanel", { name: "agents", exact: true });
  for (const name of names) await roster.getByText(name, { exact: true }).waitFor();
  const proof = roster.getByRole("listitem").filter({ hasText: "proof" });
  for (const activity of ["Waiting for model response", "Reading files"]) {
    notify("thread/activity/updated", { rootThreadId: threadId, threadId: "proof", activity });
    await proof.getByText(activity, { exact: true }).waitFor();
  }
}
