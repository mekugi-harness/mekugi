async (page) => {
  const threads = [
    { id: "review", name: "Review hooks", cwd: "/workspace",
      status: { type: "idle" }, turns: [] },
    { id: "bypass", name: "Bypass hooks", cwd: "/workspace",
      status: { type: "idle" }, turns: [] },
  ];
  const inventories = [];
  const writes = [];
  const hook = {
    handlerType: "command",
    command: "printf reviewed",
    sourcePath: "/workspace/hooks.json",
    eventName: "sessionStart",
    enabled: true,
  };
  await page.routeWebSocket("**/api/control", (socket) => {
    socket.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      if (id === undefined) return;
      const send = (result) => socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      if (method === "initialize") return send({ userAgent: "Hook fixture" });
      if (method === "thread/list")
        return send({ data: params.archived || params.parentThreadId ? [] : threads });
      if (method === "thread/resume") return send({
        thread: threads.find((thread) => thread.id === params.threadId),
        initialTurnsPage: { data: [] },
      });
      if (method === "hooks/list") {
        inventories.push(params.threadId);
        return send({
          bypassHookTrust: params.threadId === "bypass",
          data: [{ cwd: "/workspace", hooks: [
            { ...hook, key: "new", currentHash: "one", trustStatus: "untrusted" },
            { ...hook, key: "edited", currentHash: "decl/content", trustStatus: "modified" },
          ] }],
        });
      }
      if (method === "hooks/trust") {
        writes.push(params);
        if (writes.length === 1) {
          return socket.send(JSON.stringify({
            jsonrpc: "2.0", id,
            error: { code: -32602, message: "Fixture could not save." },
          }));
        }
        return send({});
      }
      return send({ data: [] });
    });
  });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await page.getByLabel("Machine name").fill("Hooks");
  await page.getByLabel("Connector URL").fill(page.url());
  await page.getByLabel("Access token").fill("a".repeat(64));
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  const sidebar = page.getByRole("navigation", { name: "Threads" });
  await sidebar.getByRole("link", { name: /Review hooks/ }).click();
  const dock = page.locator("[data-prompt]");
  const proceed = dock.getByRole("button", { name: "Continue without trusting" });
  const trust = dock.getByRole("button", { name: "Trust this hook" });
  const composer = page.locator("#composer-text");
  await proceed.waitFor();
  if (!(await composer.isDisabled())) throw new Error("Composer open during review");
  const pending = await dock.ariaSnapshot();
  await proceed.click();
  await dock.getByText("Trust: modified").waitFor();
  if (writes.length) throw new Error("Continue saved trust");
  await trust.click();
  await dock.getByRole("alert").filter({ hasText: "Fixture could not save." }).waitFor();
  await trust.click();
  await dock.waitFor({ state: "detached" });
  const expected = { threadId: "review", key: "edited", currentHash: "decl/content" };
  if (JSON.stringify(writes) !== JSON.stringify([expected, expected]))
    throw new Error(`Unexpected trust requests: ${JSON.stringify(writes)}`);
  await sidebar.getByRole("link", { name: /Bypass hooks/ }).click();
  await sidebar.getByRole("link", { name: /Bypass hooks/ }).waitFor();
  await page.waitForFunction(() => !document.querySelector("#composer-text")?.disabled);
  if (inventories.join() !== "review,bypass" || await dock.count())
    throw new Error(`Bypass failed: ${inventories}`);
  return pending + "\n";
}
