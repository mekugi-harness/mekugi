async (page) => {
  const base = new URL(page.url()).origin;
  page.setDefaultTimeout(15000);
  const thread = { id: "native", name: "Native", cwd: "/work", status: { type: "idle" }, turns: [] };
  const turn = { id: "turn", status: "completed", items: [
    { type: "agentMessage", id: "answer", text: "![Native](native.png)\n\n[View layout](/work/layout.png)" },
  ] };
  await page.routeWebSocket("**/api/control", socket => {
    socket.onMessage(raw => {
      const { id, method } = JSON.parse(raw);
      if (id === undefined) return;
      const send = result => socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      if (method === "initialize") return send({ userAgent: "Image fixture" });
      if (method === "thread/resume") return send({ thread, initialTurnsPage: { data: [turn] } });
      send({ data: ["thread/list", "thread/subtree/list"].includes(method) ? [thread] : [] });
    });
  });
  const requests = [];
  await page.route("**/api/resources/attachment-image", async route => {
    const { thread, body } = route.request().postDataJSON();
    requests.push({ thread, body });
    await route.fulfill({ response: await page.request.get(base + "/icon-64.png") });
  });
  const verify = async (name, width) => {
    const image = page.getByRole("img", { name, exact: true });
    const actual = await image.evaluate(async img => { await img.decode(); return img.naturalWidth; });
    if (actual !== width || !await image.isVisible()) throw Error(name + ": " + actual);
  };
  const remote = "https://example.invalid/image.png";
  let contacted = false;
  await page.route(remote, route => { contacted = true; return route.abort(); });
  await page.goto(base + "/?agy#machine=demo&acp=review&session=source", { waitUntil: "commit" });
  await verify("Proposal", 180);
  await verify("Workspace", 64);
  const clip = page.locator('video[aria-label="Replay"]');
  await clip.scrollIntoViewIfNeeded();
  const played = await clip.evaluate(async video => {
    if (!video.controls || !video.paused || !video.src.startsWith("blob:")) return false;
    video.muted = true;
    await video.play();
    await new Promise(resolve => video.requestVideoFrameCallback(resolve));
    video.pause();
    return video.videoWidth === 320;
  });
  if (!played) throw Error("Transcript video did not play");
  await page.getByText("Image unavailable · Missing", { exact: true }).waitFor();
  await page.locator('a[href="' + remote + '"]').getByText("Image unavailable · Remote").waitFor();
  if (contacted || requests.length) throw Error("ACP image used the wrong host");
  await page.getByRole("button", { name: "Open Proposal" }).click();
  await page.getByRole("dialog", { name: "Proposal" }).waitFor();
  await page.keyboard.press("Escape");
  const mark = page.locator("#activity-details mark");
  await page.getByRole("link", { name: "Source", exact: true }).click();
  await mark.filter({ hasText: '"name": "Mekugi"' }).waitFor();
  await page.locator('[data-file-link="manifest.webmanifest:4"]').click();
  await mark.filter({ hasText: '"short_name": "Mekugi"' }).waitFor();
  await page.goto(base + "/?native#machine=demo&thread=native");
  await verify("Native", 64);
  await verify("View layout", 64);
  await page.getByRole("link", { name: "View layout" }).click();
  await page.getByRole("dialog", { name: "/work/layout.png" }).waitFor();
  if (!requests.some(({ thread, body }) => thread === "native" && body.markdown &&
    body.itemId === "answer" && body.path === "native.png")) throw Error(JSON.stringify(requests));
}
