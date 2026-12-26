async (page) => {
  page.setDefaultTimeout(6000);
  const base = new URL(page.url()).origin;
  const saved = await page.request.put(base + "/api/machines/demo", {
    data: { label: "Demo", endpoint: base, token: "fixture" },
  });
  if (!saved.ok()) throw Error(await saved.text());
  const thread = { id: "demo", name: "Existing thread", cwd: "/demo", status: { type: "idle" } };
  const submissions = [];
  const firstTurn = Promise.withResolvers();
  await page.routeWebSocket("**/api/control", (socket) => {
    socket.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      if (id === undefined) return;
      const send = (result) => socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      if (method === "initialize") return send({ userAgent: "Dictation fixture" });
      if (method === "thread/resume") return send({ thread, initialTurnsPage: { data: [] } });
      if (method === "thread/list" || method === "thread/subtree/list") return send({ data: [thread] });
      if (method === "profile/list") return send({ data: [{ id: null, providerId: "openai", isDefault: true }] });
      if (method === "model/list") return send({ data: [{ id: "fixture", model: "fixture", displayName: "Fixture", isDefault: true, supportedReasoningEfforts: [] }] });
      if (/^(thread|turn)\/(start|steer)$/.test(method)) submissions.push(method);
      if (method === "turn/start") {
        firstTurn.resolve(params);
        return send({ turn: { id: "first", items: [] } });
      }
      send({ data: [] });
    });
  });
  // The real AudioContext, worklet and encoder consume only generated samples.
  await page.addInitScript(() => {
    let audio;
    navigator.mediaDevices.getUserMedia = async () => {
      audio ??= new AudioContext({ sampleRate: 16000 });
      const output = audio.createMediaStreamDestination();
      const tone = audio.createOscillator();
      tone.connect(output);
      tone.start();
      window.mic = output.stream.getAudioTracks()[0];
      return output.stream;
    };
  });
  const targets = [];
  let result = "Final transcript";
  let hold = false;
  const stopped = Promise.withResolvers();
  await page.routeWebSocket("**/api/dictation", (socket) => {
    let sent = false;
    socket.onMessage((raw) => {
      const message = JSON.parse(raw);
      if (message.method === "initialize" && message.params.token === "fixture") {
        targets.push(message.params.thread ?? "new");
        socket.send(JSON.stringify({ ready: true }));
      } else if (message.audio && !sent) {
        const pcm = atob(message.audio);
        if (pcm.length % 2 || !/[^\0]/.test(pcm)) throw Error("Expected PCM16 tone");
        sent = true;
        socket.send(JSON.stringify({ text: "Partial transcript" }));
      } else if (message.stop) {
        const finish = () => socket.send(JSON.stringify({ text: result, done: true }));
        if (hold) stopped.resolve(finish);
        else finish();
      }
    });
  });
  await page.goto(base + "/?audio#machine=demo&new=1");
  const button = (name) => page.getByRole("button", { name, exact: true });
  for (const mode of ["new", "demo"]) {
    if (mode === "demo") await page.getByRole("link", { name: /Existing thread/ }).first().click();
    const draft = page.locator(mode === "new" ? "#new-text" : "#composer-text");
    await draft.click();
    await page.keyboard.type("Keep: ");
    await button("Dictate").click();
    await page.getByText("Partial transcript").waitFor().catch(async (error) => {
      throw Error(error.message + " " + await page.locator("body").innerText());
    });
    if (await draft.isVisible()) throw Error("Recording left a second editor visible");
    const recording = page.getByRole("group", { name: "Dictation" });
    await recording.getByRole("timer").filter({ hasText: "0:01" }).waitFor();
    if (!await recording.evaluate((bar) => Array.from(bar.querySelectorAll("[aria-hidden=true] span"))
        .some((sample) => sample.offsetHeight > 6))) throw Error("Tone produced no waveform");
    if (await draft.textContent() !== "Keep: ") throw Error("Preview changed draft");
    await button(mode === "new" ? "Cancel dictation" : "Stop dictation").click();
    await button("Dictate").waitFor();
    if (await page.evaluate(() => window.mic.readyState) !== "ended") throw Error("Mic still on");
    const want = mode === "new" ? "Keep: " : "Keep: Final transcript";
    if (await draft.textContent() !== want) throw Error("Wrong draft: " + await draft.textContent());
  }
  if (submissions.length || targets.join() !== "new,demo") throw Error("Wrong submission or machine target");
  await page.setViewportSize({ width: 390, height: 844 });
  const draft = page.locator("#composer-text");
  const record = async () => {
    await button("Dictate").click();
    await page.getByText("Partial transcript").waitFor();
  };
  await record();
  await page.keyboard.press("Escape");
  await draft.waitFor();
  if (await draft.textContent() !== "Keep: Final transcript") throw Error("Escape lost draft");
  await draft.fill("");
  result = "Keep for review";
  await record();
  await page.keyboard.press("Enter");
  await draft.waitFor();
  if (await draft.textContent() !== result || submissions.length) throw Error("Enter did not stop to edit");
  await draft.fill("");
  result = "";
  await record();
  await button("Send dictation").click();
  await page.getByText("No speech detected. Try again.").waitFor();
  if (submissions.length) throw Error("Empty result was sent");
  result = "/archive";
  await record();
  await button("Send dictation").click();
  await draft.waitFor();
  if (await draft.textContent() !== result || submissions.length) throw Error("Command was not kept for review");
  await draft.fill("");
  result = "Send only these words";
  hold = true;
  await record();
  await button("Send dictation").click();
  const finish = await stopped.promise;
  if (submissions.length || await button("Send dictation").isEnabled()) throw Error("Sent partial");
  finish();
  const params = await firstTurn.promise;
  if (params.threadId !== "demo" || params.input[0]?.text !== result ||
      submissions.join() !== "turn/start") throw Error("Wrong final submission");
}
