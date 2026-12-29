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
  let controlSocket;
  await page.routeWebSocket("**/api/control", (socket) => {
    controlSocket = socket;
    socket.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      if (id === undefined) return;
      const send = (result) => socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      if (method === "initialize") return send({ userAgent: "Dictation fixture" });
      if (method === "thread/resume") return send({ thread, initialTurnsPage: { data: [] } });
      if (method === "thread/list" || method === "thread/subtree/list") return send({ data: [thread] });
      if (method === "profile/list") return send({ data: [{ id: null, providerId: "openai", isDefault: true }] });
      if (method === "model/list") return send({
        data: [{ id: "fixture", model: "fixture", displayName: "Fixture", isDefault: true, supportedReasoningEfforts: [] }],
        gemini: thread.modelProvider === "gemini-web" ? { selectedId: "owner", accounts: [] } : null,
      });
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
  const warmed = [];
  let rejectStart = false;
  let warmedDraft = Promise.withResolvers();
  let result = "Final transcript";
  let hold = false;
  let stopped = Promise.withResolvers();
  let admission;
  let audioBytes = 0;
  await page.routeWebSocket("**/api/dictation", (socket) => {
    let sent = false;
    let target;
    socket.onMessage((raw) => {
      const message = JSON.parse(raw);
      if (message.method === "initialize" && message.params.token === "fixture") {
        target = message.params.prewarm ?? message.params;
        if (message.params.prewarm) {
          warmed.push(target.thread ?? "new");
          warmedDraft.resolve();
          return;
        }
      }
      if (message.start || message.method === "initialize") {
        if (message.start && rejectStart) {
          rejectStart = false;
          socket.send(JSON.stringify({ failure: "Expired warm connection" }));
          return;
        }
        targets.push([target.geminiAccountId ?? target.thread ?? "new", !!message.start]);
        const admit = () => socket.send(JSON.stringify({ ready: true }));
        if (admission) {
          if (admission.starting) socket.send(JSON.stringify({ agyStarting: true }));
          admission.resolve(admit);
        } else admit();
      } else if (message.audio) {
        const pcm = atob(message.audio);
        audioBytes += pcm.length;
        if (sent) return;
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
  const toggle = "Control+Shift+Space";
  for (const mode of ["new", "demo"]) {
    if (mode === "demo") await page.getByRole("link", { name: /Existing thread/ }).first().click();
    const draft = page.locator(mode === "new" ? "#new-text" : "#composer-text");
    await button("Dictate").waitFor();
    await draft.click();
    await warmedDraft.promise;
    warmedDraft = Promise.withResolvers();
    if (warmed.at(-1) !== mode || audioBytes || await page.evaluate(() => window.mic?.readyState === "live"))
      throw Error("Focus should only prewarm the selected target");
    await page.keyboard.type("Keep: ");
    await button("Dictate").waitFor();
    const chord = { key: " ", ctrlKey: true, shiftKey: true };
    await page.locator("body").dispatchEvent("keydown", chord);
    await draft.dispatchEvent("keydown", { ...chord, isComposing: true });
    await draft.dispatchEvent("keydown", { ...chord, altKey: true });
    if (!await draft.isVisible()) throw Error("Unexpected microphone activation");
    if (mode === "demo") {
      await page.keyboard.press("Meta+Shift+d");
      await page.getByTitle(/Display settings.*: debug/).waitFor();
    }
    await page.keyboard.press(toggle);
    await page.getByText("Partial transcript").waitFor().catch(async (error) => {
      throw Error(error.message + " " + await page.locator("body").innerText());
    });
    if (await draft.isVisible()) throw Error("Recording left a second editor visible");
    const recording = page.getByRole("group", { name: "Dictation" });
    await recording.getByRole("timer").filter({ hasText: "0:01" }).waitFor();
    if (!await recording.evaluate((bar) => Array.from(bar.querySelectorAll("[aria-hidden=true] span"))
        .some((sample) => sample.getBoundingClientRect().height > 6))) throw Error("Tone produced no waveform");
    if (await draft.textContent() !== "Keep: ") throw Error("Preview changed draft");
    await recording.dispatchEvent("keydown", { ...chord, repeat: true });
    if (!await button("Stop dictation").isEnabled()) throw Error("Key repeat stopped recording");
    await page.keyboard.press(toggle);
    await button("Dictate").waitFor();
    if (await page.evaluate(() => window.mic.readyState) !== "ended") throw Error("Mic still on");
    if (await draft.textContent() !== "Keep: Final transcript") throw Error("Wrong draft: " + await draft.textContent());
    if (!await draft.evaluate((field) => field === document.activeElement)) throw Error("Draft lost focus");
    if (mode === "new") {
      await warmedDraft.promise;
      rejectStart = true;
      await button("Dictate").click();
      await page.getByText("Partial transcript").waitFor();
      if (rejectStart) throw Error("Didn't claim the warmed connection");
      await button("Cancel dictation").click();
      await draft.waitFor();
      if (await draft.textContent() !== "Keep: Final transcript") throw Error("Cancel lost draft");
    }
    audioBytes = 0;
    warmedDraft = Promise.withResolvers();
  }
  if (submissions.length || targets.join() !== "new,true,new,false,demo,true") throw Error("Wrong submission or machine target");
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
  // Server startup overlaps local recording. Only ready may release audio.
  const starting = page.getByText("Starting AGY server…");
  admission = { ...Promise.withResolvers(), starting: true };
  audioBytes = 0;
  await button("Dictate").click();
  const ready = await admission.promise;
  await page.getByRole("timer").filter({ hasText: "0:01" }).waitFor();
  await starting.waitFor();
  if (audioBytes) throw Error("Startup released audio before ready");
  ready();
  await page.getByText("Partial transcript").waitFor();
  if (await starting.isVisible()) throw Error("Startup still visible after ready");
  await button("Cancel dictation").click();
  await draft.waitFor();

  // An abandoned connection cannot send its buffered audio to a retry.
  admission = { ...Promise.withResolvers(), starting: true };
  audioBytes = 0;
  await button("Dictate").click();
  await admission.promise;
  await page.getByRole("timer").filter({ hasText: "0:01" }).waitFor();
  await button("Cancel dictation").click();
  await draft.waitFor();
  if (audioBytes || await page.evaluate(() => window.mic.readyState !== "ended")) throw Error("Leaked capture");

  // Stop before admission. More than 3 s of base64 PCM exceeds the socket
  // high-water mark. No audio goes out early or gets dropped on drain.
  admission = Promise.withResolvers();
  audioBytes = 0;
  result = "Early words";
  await button("Dictate").click();
  const admit = await admission.promise;
  await page.getByRole("timer").filter({ hasText: "0:04" }).waitFor();
  if (await starting.isVisible()) throw Error("Startup leaked into the next recording");
  await button("Stop dictation").click();
  await page.waitForFunction(() => window.mic.readyState === "ended");
  if (audioBytes) throw Error("Sent before ready");
  admission = undefined;
  admit();
  await draft.waitFor();
  if (audioBytes < 4 * 16000 * 2 || await draft.textContent() !== result) throw Error("Lost buffered speech");
  await draft.fill("");

  hold = true;
  for (const [edit, final, want] of [
    ["", "Revised text", "Revised text"],
    ["Edited transcript", "Partial transcript today", "Edited transcript today"],
    ["Partial transcript!", "Revised text", "Revised text!"],
    ["My wording", "Different words", "My wording"],
  ]) {
    result = final;
    await record();
    await button("Stop dictation").click();
    const release = await stopped.promise;
    const pending = page.getByRole("textbox", { name: "Edit dictation" });
    await pending.waitFor();
    if (await pending.inputValue() !== "Partial transcript" ||
        !await pending.evaluate((e) => document.activeElement === e)) throw Error("Not editable on Stop");
    if (edit) await pending.fill(edit);
    if (await draft.textContent() || await button("Send dictation").isEnabled()) throw Error("Premature commit");
    release();
    await draft.waitFor();
    if (await draft.textContent() !== want || submissions.length) throw Error("Lost edits: " + await draft.textContent());
    if (edit === "My wording") await page.getByText(/Final transcript: Different words/).waitFor();
    await draft.fill("");
    stopped = Promise.withResolvers();
  }

  result = "Must be discarded";
  await record();
  await button("Stop dictation").click();
  const late = await stopped.promise;
  await page.getByRole("textbox", { name: "Edit dictation" }).fill("Discard my edit");
  await page.keyboard.press("Escape");
  await draft.waitFor();
  late();
  if (await draft.textContent() || submissions.length) throw Error("Cancelled edit committed");
  stopped = Promise.withResolvers();

  // Incoming approval prompts and transient control-socket reconnects must not
  // silently cancel an active recording or block stopping it with the shortcut.
  hold = false;
  result = "Kept across approval";
  await record();
  controlSocket.send(JSON.stringify({
    jsonrpc: "2.0",
    id: 91,
    method: "item/commandExecution/requestApproval",
    params: { threadId: "demo", turnId: "t1", itemId: "cmd-1", command: "echo ok" },
  }));
  await page.getByText("Approve command execution").waitFor();
  if (!await button("Stop dictation").isEnabled()) throw Error("Approval cancelled active dictation");
  await page.keyboard.press(toggle);
  await draft.waitFor();
  if (await draft.textContent() !== result) throw Error("Approval lost dictation: " + await draft.textContent());
  controlSocket.send(JSON.stringify({
    jsonrpc: "2.0",
    method: "serverRequest/resolved",
    params: { threadId: "demo", requestId: 91 },
  }));
  await page.getByText("Approve command execution").waitFor({ state: "detached" });
  await draft.fill("");

  result = "Kept across reconnect";
  await record();
  controlSocket.close();
  if (!await button("Stop dictation").isEnabled()) throw Error("Control drop cancelled active dictation");
  await button("Stop dictation").click();
  await draft.waitFor();
  if (await draft.textContent() !== result) throw Error("Reconnect lost dictation: " + await draft.textContent());
  await button("Dictate").waitFor();
  await draft.fill("");

  hold = true;
  stopped = Promise.withResolvers();
  result = "Send only these words";
  await record();
  await button("Send dictation").click();
  const finish = await stopped.promise;
  if (submissions.length || await button("Send dictation").isEnabled()) throw Error("Sent partial");
  finish();
  const params = await firstTurn.promise;
  if (params.threadId !== "demo" || params.input[0]?.text !== result ||
      submissions.join() !== "turn/start") throw Error("Wrong final submission");

  // The Gemini worker can lose its final WebChannel response after Stop.
  // Preserve the preview or local edit without treating it as a submission.
  thread.modelProvider = "gemini-web";
  await page.reload();
  await page.clock.install();
  for (const edit of ["", "Kept my edit"]) {
    stopped = Promise.withResolvers();
    await record();
    if (targets.at(-1)[0] !== "owner") throw Error("Wrong speech account");
    await button(edit ? "Stop dictation" : "Send dictation").click();
    await stopped.promise;
    if (edit) await page.getByRole("textbox", { name: "Edit dictation" }).fill(edit);
    await page.clock.fastForward(21000);
    await draft.waitFor();
    if (await draft.textContent() !== (edit || "Partial transcript") || submissions.length !== 1)
      throw Error("Lost or sent unfinished speech: " + await draft.textContent());
    await draft.fill("");
  }
}
