async (page) => {
  const workspace = "/workspace/releases/" +
    "customer-notification-rollout/".repeat(4) + "delivery-checks";
  const total = {
    totalTokens: 88400,
    inputTokens: 84750,
    cachedInputTokens: 61500,
    cacheWriteInputTokens: 0,
    outputTokens: 3650,
    reasoningOutputTokens: 910,
  };
  const thread = {
    id: "0ad95b5d-2036-438e-ab48-b484f2b2ce4c",
    cwd: workspace,
    name: "Release readiness review",
    status: { type: "idle" },
    createdAt: 1787650200,
    tokenUsage: {
      total,
      last: { ...total, totalTokens: 27180 },
      modelContextWindow: 272000,
      estimatedCostUsd: 0.42,
      costPartial: true,
      outputTokensPerSecond: 28.4,
      workDurationMs: 120000,
      roundtrips: 17,
      usagePartial: true,
      roundtripsPartial: true,
      turns: 3,
      lastResponseAt: 1787650350,
      lastCompletedAt: 1787650440,
      workStartedAt: null,
    },
    turns: [],
  };
  const descendants = ["delivery-review", "docs-review"].map((id) => ({
    id,
    cwd: workspace,
    parentThreadId: thread.id,
    name: id,
    status: { type: "idle" },
    turns: [],
  }));
  const counts = {
    outputDeduplicationBytes: 2024426,
    outputDeduplicationTokens: 82152,
    compactions: 4,
    selfCompactions: 3,
    compactionPreloads: 2,
    spawns: 3,
    spawnPreloads: 2,
    preloadRejections: 1,
    finals: 5,
    completionChanges: 2,
    messages: 18,
    sideQuestions: 4,
    sideQuestionRejections: 1,
    sideQuestionFailures: 0,
    waits: 8,
    allWaits: 2,
    progressWaits: 6,
    progressYields: 3,
    reloadSourceFailures: 1,
    followups: 2,
    spawnSources: 3,
    followupSources: 1,
    assignmentSources: 4,
    figureHelpCalls: 2,
    figureHelpIndex: 1,
    figureHelpByType: 1,
    figureHelpUnknown: 0,
    figureCalls: 6,
    figureValid: 5,
    figureRejected: 1,
    figureRetained: 4,
    figureOmitted: 1,
    figureReceiptsOmitted: 0,
    figureReports: 2,
    asyncQuestionRequests: 3,
    asyncQuestions: 4,
    asyncPreviewTextOptions: 2,
    asyncPreviewFigureRequests: 2,
    asyncPreviewFigureOptions: 3,
    asyncPreviewFigureRejectedRequests: 1,
    messageSources: 3,
    selfCompactionsCompleted: 2,
    selfCompactionFailures: 1,
  };
  const scaled = (factor) => Object.fromEntries(
    Object.entries(counts).map(([key, value]) => [key, value * factor]),
  );
  const report = [
    "## Delivery notes\n\n" +
      "The notification rollout is ready for the next release window. " +
      "Support has rehearsed the retry and rollback procedures, and the QA " +
      "team has reviewed the change history against the runbook. " +
      "Keep the old delivery schedule available until the first cohort " +
      "finishes without an increase in failed sends.",
    "The reconciliation worker generated " +
      "notificationReceiptWithAnUnbrokenCustomerDeliveryIdentifier".repeat(3) +
      " as the reference for this run. Preserve the reference in the handoff.",
    "```text\n" +
      `verify-delivery --receipts "${workspace}/reconciliation/receipts.json" --preserve-retry-history --validate-rollout-window\n` +
      "```",
    "| Step | Owner |\n| --- | --- |\n| Reconciliation | Support |\n| Rollback | Release lead |",
    "If the reconciliation count changes, pause expansion, compare the " +
      "last successful receipt with the worker log, and ask Support to " +
      "confirm the incident handoff before resuming delivery.",
  ].join("\n\n");
  const turn = {
    id: "turn-review",
    status: "completed",
    items: [
      {
        id: "request",
        type: "userMessage",
        content: [{
          type: "text",
          text: "Summarize the rollout and record the reconciliation command.",
          text_elements: [],
        }],
      },
      {
        id: "follow-up",
        type: "userMessage",
        content: [{ type: "text", text: "Include the checks.", text_elements: [] }],
      },
      {
        id: "progress", type: "agentMessage", text: "Checking the notes.", startedAtMs: 1700000000000,
      },
      {
        id: "reads", type: "commandExecution", startedAtMs: 1700000060000,
        command: "cat plan && cat checks", cwd: workspace, status: "completed", exitCode: 0,
        aggregatedOutput: "Ready to review.",
        display: {
          script: "cat plan && cat checks", effectiveCwd: workspace,
          segments: ["cat plan", "cat checks"], stepKinds: ["read", "read"],
          stepSubjects: ["plan", "checks"],
        },
      },
      {
        id: "thought", type: "reasoning",
        summary: ["Check how the thread list is retained when the connector disconnects."],
        content: [],
      },
      {
        id: "wrapped-command", type: "commandExecution",
        command: "git log -n 15 --grep=" + "delivery".repeat(14),
        cwd: workspace, status: "completed", exitCode: 0,
      },
      {
        id: "first-check", type: "reasoning", summary: ["Review the log."], content: [],
      },
      {
        id: "second-check", type: "reasoning", summary: ["Verify the release."], content: [],
      },
      {
        id: "failed-command", type: "commandExecution",
        command: "bun test", cwd: "/work/mekugi", status: "failed", exitCode: 1,
        aggregatedOutput: "Expected visible thread list.",
      },
      {
        id: "context",
        type: "functionCallOutput",
        namespace: "context",
        name: "attachments",
        output: [
          { type: "input_text", text: "skip café\nReady to ship." },
          {
            type: "input_image",
            image_url: "data:image/gif;base64,R0lGODlhYABAAPAAAEaCtAAAACH5BAAAAAAALAAAAABgAEAAAAJWhI+py+0Po5y02ouz3rz7D4biSJbmiabqyrbuC8fyTNf2jef6zvf+DwwKh8Si8YhMKpfMpvMJjUqn1Kr1is1qt9yu9wsOi8fksvmMTqvX7Lb7DY/LVwUAOw==",
            detail: "low",
          },
          { type: "input_image", file_id: "expired" },
        ],
        sourceReceipts: [
          { reference: "@delivery.txt", content: { type: "output", part: 0, start: 5, end: 25 } },
          { reference: "Image 2", content: { type: "image", part: 1 } },
          { reference: "Image 3", content: { type: "image", part: 2 } },
        ],
      },
      // Successive writes to one file share a transcript row.
      ...[
        ["src/fs_call.rs", "@@ -1 +1,2 @@\n-old\n+new\n+more"],
        ["src/fs_call.rs", "@@ -3 +3 @@\n-before\n+after"],
        ["src/mod.rs", "@@ -1 +1 @@\n-mod old;\n+mod fs_call;"],
      ].map(([path, diff], i) => ({
        id: `edit-${i + 1}`,
        type: "fileChange",
        status: "completed",
        changes: [{ path: `${workspace}/${path}`, kind: { type: "update", move_path: null }, diff }],
      })),
      {
        id: "reset", type: "contextCompaction", summaryFree: true,
        contextTokens: 171300, contextWindow: 285000,
        startedAtMs: 1700000093000, completedAtMs: 1700000094120,
      },
      { id: "report", type: "agentMessage", text: report },
    ],
  };
  const family = [thread, ...descendants];
  const startupOptions = [];
  const catalogRequested = Promise.withResolvers();
  let control;
  await page.routeWebSocket("**/api/control", (socket) => {
    socket.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      if (id === undefined) return;
      const send = (result) => socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      switch (method) {
        case "initialize":
          send({ userAgent: "Session render fixture" });
          break;
        case "thread/list":
          send({ data: params.archived || params.parentThreadId ? [] : [thread] });
          break;
        case "thread/resume":
          control = socket;
          send({ thread, model: "custom/vendor-model", initialTurnsPage: { data: [turn] } });
          break;
        case "thread/presets/list":
          send({ presets: {} });
          break;
        case "profile/list":
          send({
            data: [
              { id: null, providerId: "openai", baseUrl: null, isDefault: true },
              { id: "juniper", providerId: "juniper", baseUrl: "https://juniper.example/v1", isDefault: false },
              { id: "juniper-quick", providerId: "juniper", baseUrl: "https://juniper.example/quick", isDefault: false },
            ],
          });
          break;
        case "model/list":
          if (params.profile === "juniper") {
            catalogRequested.resolve(() => socket.send(JSON.stringify({
              jsonrpc: "2.0", id, error: { code: -32600, message: "Catalog unavailable" },
            })));
            break;
          }
          if (params.profile === "juniper-quick") {
            send({ data: [{ id: "sprout-quick", displayName: "Sprout", isDefault: true,
              supportedReasoningEfforts: [] }] });
            break;
          }
          send({ data: params.threadId === thread.id
            ? [{ id: "custom/vendor-model", displayName: "Vendor model" }]
            : [{
              id: "gpt-test",
              displayName: "GPT fixture",
              isDefault: false,
              defaultReasoningEffort: "none",
              supportedReasoningEfforts: [{ reasoningEffort: "low" }, { reasoningEffort: "medium" }],
            }] });
          break;
        case "thread/start":
          startupOptions.push({ profile: params.profile, model: params.model, config: params.config });
          socket.send(JSON.stringify({
            jsonrpc: "2.0", id,
            error: { code: -32600, message: "No default model is available." },
          }));
          break;
        case "thread/subtree/list":
          send({ data: family });
          break;
        case "thread/changes/read":
          send(params.callerCountsOnly
            ? { callers: [{ threadId: thread.id, additions: 5, deletions: 1 }] }
            : { data: [] });
          break;
        case "thread/turns/list":
          send({ data: [turn] });
          break;
        case "server/diagnostics":
          send({ debugPath: `${workspace}/native/debug.log`, providerRequests: 19 });
          break;
        case "featureUse/read":
          send({ threads: Object.fromEntries(
            family.map(({ id }, i) => [id, scaled(i + 1)]),
          ) });
          break;
        default:
          send({ data: [] });
      }
    });
  });

  // The CLI starts a headless Chromium page; pin the zone for session dates.
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTimezoneOverride", { timezoneId: "UTC" });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.getByLabel("Machine name").fill("Release workstation");
  await page.getByLabel("Connector URL").fill(page.url());
  await page.getByLabel("Access token").fill("a".repeat(64));
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  const sidebar = page.getByRole("navigation", { name: "Threads" });
  await sidebar.getByRole("button", { name: "New thread", exact: true }).click();
  // Real Bash coloring must appear in the editing field, without a painted prefix.
  const bash = 'printf "%s" "$HOME"';
  async function shellSyntax(field) {
    const overlay = field.locator("..").locator('pre[aria-hidden="true"]');
    await field.fill("!" + bash);
    await overlay.locator('span[style*="--shiki-"]').first().waitFor({ timeout: 3000 });
    if (await overlay.textContent() !== bash || await field.inputValue() !== bash)
      throw new Error("The Bash draft or syntax overlay contains the routing prefix");
    const tokens = await overlay.locator('span[style*="--shiki-"]').evaluateAll(
      (spans) => new Set(spans.map((span) => getComputedStyle(span).color)).size,
    );
    if (tokens < 2)
      throw new Error("The shell draft must render distinct Bash token colors");
    const [paint, input] = await Promise.all([overlay.boundingBox(), field.boundingBox()]);
    if (!paint || !input || Math.abs(paint.x - input.x) > 1 ||
      Math.abs(paint.y - input.y) > 1 || Math.abs(paint.width - input.width) > 1)
      throw new Error("The Bash syntax overlay must align with the editable field");
    await field.selectText();
    await overlay.waitFor({ state: "hidden" });
    if (await field.evaluate((input) => getComputedStyle(input).color) === "rgba(0, 0, 0, 0)")
      throw new Error("Selected shell text must remain readable");
    await field.press("End");
    await overlay.waitFor({ state: "visible" });
    return overlay;
  }
  const first = page.locator("#new-text");
  const firstOverlay = await shellSyntax(first);
  await first.fill("pwd");
  const firstShell = await first.ariaSnapshot();
  await page.getByRole("button", { name: "Exit shell" }).click();
  await firstOverlay.waitFor({ state: "detached" });
  await page.getByLabel("First message").fill("Keep this draft until the model is selected.");
  const start = page.getByRole("button", { name: "Start thread", exact: true });
  const noDefault = page.getByText("No default model is available.", { exact: true });
  await start.click();
  await noDefault.waitFor();
  const settings = page.getByTitle("Model settings", { exact: true });
  await settings.click();
  await page.getByRole("radio", { name: "GPT fixture", exact: true }).click();
  const reasoning = page.getByRole("radiogroup", { name: "Reasoning effort" });
  if (await page.getByRole("radiogroup", { name: "Speed" }).count()) {
    throw new Error("The new-thread picker exposed a thread-only speed control");
  }
  await reasoning.getByRole("radio", { name: "medium", exact: true }).click();
  await page.keyboard.press("Escape");
  await start.click();
  await noDefault.waitFor();

  await settings.click();
  const defaultEffort = reasoning.getByRole("radio", { name: "Default", exact: true });
  await defaultEffort.click();
  if (await defaultEffort.getAttribute("aria-checked") !== "true") {
    throw new Error("Reset reasoning was not selected");
  }
  await page.keyboard.press("Escape");
  await start.click();
  await noDefault.waitFor();
  const profile = page.getByTitle("Model profile", { exact: true });
  await profile.click();
  const menu = page.getByRole("listbox", { name: "Profile" });
  await menu.waitFor();
  const profileBaseline = await menu.ariaSnapshot();
  await menu.getByText("juniper (juniper)", { exact: true }).click();
  const failCatalog = await catalogRequested.promise;
  await first.press("Enter");
  if (await start.isEnabled()) throw new Error("Pending catalog allowed startup");
  failCatalog();
  await page.getByText("Catalog unavailable", { exact: false }).waitFor();
  await first.press("Enter");
  if (await start.isEnabled()) throw new Error("Failed catalog allowed startup");
  await profile.click();
  await menu.getByText("juniper (juniper-quick)", { exact: true }).click();
  await settings.filter({ hasText: "Sprout" }).waitFor();
  await start.click();
  await noDefault.waitFor();
  const expected = [
    { model: null },
    { model: "gpt-test", config: { model_reasoning_effort: "medium" } },
    { model: "gpt-test" },
    { profile: "juniper-quick", model: "sprout-quick" },
  ];
  if (JSON.stringify(startupOptions) !== JSON.stringify(expected)) {
    throw new Error(`Unexpected model or reasoning sent at startup: ${JSON.stringify(startupOptions)}`);
  }
  await sidebar.getByRole("link", { name: thread.name }).click();
  const command = page.locator("#composer-text");
  const ring = page.getByRole("button", { name: /Context usage: 10%/ });
  await ring.hover();
  await page.getByRole("tooltip").filter({ hasText: "27,180 of 272,000 tokens" }).waitFor();
  await command.hover();
  const commandOverlay = await shellSyntax(command);
  await command.fill("");
  await commandOverlay.waitFor({ state: "detached" });
  const shellTarget = await page.locator('[data-slot="prompt-input"] [title="Release workstation"]').innerText();
  const shellPrompt = await command.getAttribute("placeholder");
  await command.press("Backspace");
  await page.getByTitle("Model settings", { exact: true }).click();
  await page.getByRole("radio", { name: "Vendor model", exact: true }).waitFor();
  if (await page.getByRole("radio", { name: "GPT fixture", exact: true }).count()) {
    throw new Error("The composer picker showed the machine's default catalog");
  }
  await page.keyboard.press("Escape");
  // Verify keyboard focus in the actual preset editor, not just the recipe.
  await page.getByRole("button", { name: "Attach", exact: true }).click();
  await page.getByRole("menuitem", { name: "Presets", exact: true }).click();
  await page.getByRole("button", { name: "Add preset 1", exact: true }).click();
  const preset = page.getByRole("dialog", { name: "Add preset 1", exact: true });
  const presetPrompt = preset.getByLabel("Prompt or slash command");
  const presetLabel = preset.getByLabel("Label", { exact: true });
  const fieldFrame = (field) => field.evaluate(async (element) => {
    getComputedStyle(element).borderTopColor;
    await Promise.all(element.getAnimations().map((animation) => animation.finished));
    const style = getComputedStyle(element);
    return [style.borderTopColor, style.boxShadow, style.outlineStyle].join("|");
  });
  await presetPrompt.click();
  if (await presetPrompt.evaluate((field) => getComputedStyle(field).outlineStyle !== "none")) {
    throw new Error("Clicking the preset prompt showed a keyboard outline");
  }
  const resting = await fieldFrame(presetLabel);
  await page.keyboard.press("Tab");
  if (
    !(await presetLabel.evaluate((field) => {
      const style = getComputedStyle(field);
      return field === document.activeElement && field.matches(":focus-visible") &&
        field.matches(":read-write") && style.outlineStyle === "none" &&
        style.caretColor !== "rgba(0, 0, 0, 0)";
    })) || await fieldFrame(presetLabel) !== resting
  ) throw new Error("Tab should focus the editable preset Label with a caret and no focus border");
  await page.keyboard.press("Escape");
  await preset.waitFor({ state: "hidden" });
  const edits = await page.locator("[data-entry]").filter({ hasText: ".rs" }).evaluateAll(
    (rows) => rows.map((row) => row.innerText.replace(/\s+/g, " ").trim()).join("\n"));

  const reset = page.getByRole("button", { name: /^Context reset/ });
  const resetLabel = await reset.innerText();
  const reply = page.locator(".prose").filter({
    has: page.getByRole("heading", { name: "Delivery notes" }),
  });
  const trigger = page.getByRole("button", { name: "Session details", exact: true });
  const panel = page.getByRole("dialog", { name: "Session details", exact: true });
  // A freshly opened phone popover focuses its first action. Escape should
  // dismiss the popover without requiring an intervening click.
  await page.setViewportSize({ width: 360, height: 800 });
  await trigger.click();
  await panel.locator(":focus").waitFor();
  await page.keyboard.press("Escape");
  await panel.waitFor({ state: "hidden" });

  const features = panel.getByRole("table");
  const progress = page.locator("[data-entry]").filter({ hasText: "Checking the notes." });
  const copy = progress.getByRole("button", { name: "Copy response" });
  const inspection = page.locator("summary").filter({ hasText: "2 read steps" });
  const thought = page.locator("[data-entry]").filter({ hasText: /Check how the thread list/ });
  const wrapped = page.locator("[data-entry]").filter({ hasText: "git log" });
  const grouped = page.locator("[data-entry]").filter({ hasText: "2 thoughts" });
  const failedCommand = page.locator("[data-entry]").filter({ hasText: /Expected visible thread list/ });
  const activityGeometry = (row) => row.evaluate(async (element) => {
    await document.fonts.ready;
    const semantic = element.querySelector('[data-slot="trace-line"] [data-slot="trace-icon"] svg');
    const details = element.querySelector('button[aria-label="Details"]');
    const midpoint = (node) => {
      const { top, height } = node.getClientRects()[0];
      return top + height / 2;
    };
    const line = semantic.closest('[data-slot="trace-line"]');
    const centers = [semantic, element.querySelector(".marker > span"), line.lastElementChild];
    if (line.closest('[data-ai-element="tool"]') && matchMedia("(width >= 40rem)").matches)
      centers.push(line.nextElementSibling.querySelector("code"));
    const positions = centers.map(midpoint);
    const offset = Math.max(...positions) - Math.min(...positions);
    if (element.querySelector('[data-kind="reasoning"]')) {
      if (details) throw new Error("Thoughts should expand without a separate Details action");
      return { offset };
    }
    const box = details.getBoundingClientRect();
    return {
      offset,
      target: Math.min(box.width, box.height),
      contained: box.top >= element.getBoundingClientRect().top,
    };
  });
  const cases = [];
  let metricsBaseline;
  let featuresBaseline;
  let attachmentBaseline;
  for (const [device, width, height] of [
    ["Desktop", 1280, 900],
    ["Tablet", 820, 900],
    ["Phone", 390, 844],
  ]) {
    await page.setViewportSize({ width, height });
    await sidebar.waitFor({ state: device === "Desktop" ? "visible" : "hidden" });
    for (const palette of ["light", "dark"]) {
      await page.emulateMedia({ colorScheme: palette, reducedMotion: "reduce" });
      await page.waitForFunction((theme) =>
        document.documentElement.dataset.theme === theme, palette);
      await progress.scrollIntoViewIfNeeded();
      await inspection.waitFor();
      const spacing = () => progress.evaluate(async (row) => {
        await document.fonts.ready;
        // On phones the actions sit below the text, inside the same entry.
        const progressBox = row.getBoundingClientRect();
        const summary = row.nextElementSibling.querySelector("summary").getBoundingClientRect();
        const bubbles = document.querySelectorAll('[data-slot="bubble-content"]');
        const prompts = Array.from(bubbles,
          (bubble) => bubble.closest("[data-entry]").getBoundingClientRect());
        return {
          readGap: Math.round(summary.top - progressBox.bottom),
          promptGap: Math.round(prompts[1].top - prompts[0].bottom),
          promptHeight: Math.round(bubbles[1].getBoundingClientRect().height),
        };
      });
      const rhythm = await spacing();
      const offsets = [];
      for (const row of [thought, wrapped, grouped, failedCommand]) {
        await row.scrollIntoViewIfNeeded();
        const geometry = await activityGeometry(row);
        offsets.push(geometry.offset);
        if (geometry.offset > 1 || ("target" in geometry &&
          (!geometry.contained || (device === "Phone" && geometry.target < 44))))
          throw new Error("The activity Details marker is off its heading or loses its touch target: " +
            JSON.stringify(geometry));
      }
      const commandGap = await failedCommand.evaluate((row) => {
        const command = Array.from(row.querySelectorAll("code")).find((node) => node.textContent === "bun test");
        const path = Array.from(row.querySelectorAll("bdi")).find((node) => node.textContent === "/work/mekugi");
        const prefix = path?.closest("span.text-muted")?.firstChild;
        const begin = prefix?.textContent.indexOf("in") ?? -1;
        if (!command || !prefix || prefix.nodeType !== Node.TEXT_NODE || begin < 0)
          throw new Error("The failed command lost its command or working directory");
        const range = document.createRange();
        range.setStart(prefix, begin);
        range.setEnd(prefix, begin + 1);
        return range.getBoundingClientRect().left - command.getBoundingClientRect().right;
      });
      if (commandGap < 5)
        throw new Error("The failed command touches its working-directory label: " + commandGap);
      const prompts = page.locator("[data-entry]").filter({ has: page.locator('[data-kind="user"]') });
      if (await prompts.getByRole("button", { name: "Details" }).count())
        throw new Error("A plain prompt offered duplicate Details");
      await copy.focus();
      await page.waitForFunction(() => {
        const clock = document.activeElement.closest("[data-entry]")?.querySelector("time");
        return clock && getComputedStyle(clock).opacity === "1";
      }, null, { timeout: 2500 });
      if (JSON.stringify(await spacing()) !== JSON.stringify(rhythm))
        throw new Error("Focusing Copy moved the transcript");
      if (rhythm.readGap < 0 || rhythm.readGap > 16 || rhythm.promptGap > 8 || rhythm.promptHeight > 48)
        throw new Error("Unexpected transcript spacing: " + JSON.stringify(rhythm));
      if (device === "Phone" && !await copy.evaluate((button) => {
        const { width, height } = button.getBoundingClientRect();
        return width >= 44 && height >= 44;
      })) throw new Error("Progress actions shrank on phone");
      await reply.scrollIntoViewIfNeeded();
      const answer = page.locator("[data-entry]").filter({ has: reply });
      for (const name of ["Copy response", "Details"]) {
        const action = answer.getByRole("button", { name, exact: true });
        if (!await action.evaluate((button, expected) => {
          const box = button.getBoundingClientRect();
          return !button.innerText.trim() && button.title === expected && !!button.querySelector("svg") &&
            (innerWidth >= 640 || (box.width >= 44 && box.height >= 44));
        }, name)) throw new Error("Expected a touch-safe icon button with tooltip: " + name);
      }
      const transcript = await reply.evaluate(async (prose) => {
        await document.fonts.ready;
        const [paragraph, reference] = prose.querySelectorAll("p");
        const block = prose.querySelector("pre");
        // Inline copy leaves Details beside the prose on wide screens.
        const entry = prose.closest("[data-entry]");
        const column = entry.getBoundingClientRect();
        const details = entry.querySelector('button[aria-label="Details"]').getBoundingClientRect();
        const bounds = prose.getBoundingClientRect();
        const table = prose.querySelector("table").getBoundingClientRect();
        const composer = document.getElementById("composer-text")
          .closest('[data-slot="prompt-input"]').getBoundingClientRect();
        const rail = document.querySelector('[aria-label="Scrub messages and answers"]');
        const range = document.createRange();
        range.selectNodeContents(paragraph);
        const proseLines = new Set(Array.from(range.getClientRects(), (r) => r.top)).size;
        block.scrollLeft = block.scrollWidth;
        const codeScrolls = block.scrollLeft > 0;
        block.scrollLeft = 0;
        return {
          proseLines,
          width: innerWidth,
          height: innerHeight,
          proseWidth: Math.round(bounds.width),
          railClear: innerWidth < 640 ? !rail?.offsetWidth :
            !!rail?.offsetWidth && rail.getBoundingClientRect().right < bounds.left,
          aligned: Math.abs(bounds.left - composer.left) <= 1 &&
            Math.abs(column.right - composer.right) <= 1 &&
            (innerWidth < 640 ? Math.abs(bounds.right - column.right) <= 1 :
              bounds.right <= details.left && Math.abs(details.right - column.right) <= 1),
          contained: bounds.left >= 0 && bounds.right <= innerWidth &&
            document.documentElement.scrollWidth === innerWidth &&
            reference.scrollWidth <= reference.clientWidth &&
            Math.abs(table.left - bounds.left) <= 1 && Math.abs(table.right - bounds.right) <= 1 &&
            block.getBoundingClientRect().right <= bounds.right,
          codeScrolls,
        };
      });
      const resetFits = await reset.evaluate((button) => {
        const bounds = button.getBoundingClientRect();
        return bounds.left >= 0 && bounds.right <= innerWidth && button.scrollWidth <= button.clientWidth;
      });
      await trigger.click();
      await panel.getByText("Provider requests", { exact: true }).waitFor();
      const metrics = await panel.locator("dl").first().evaluate((list) =>
        Array.from(list.querySelectorAll("dt"), (term) =>
          `${term.textContent.trim()}: ${term.nextElementSibling.textContent.trim()}`,
        ).join("\n"));
      const pathsFit = await panel.evaluate((element) => {
        const panelBox = element.getBoundingClientRect();
        const paths = element.querySelectorAll("[title] > bdi");
        return paths.length === 2 && Array.from(paths).every(({ parentElement: path }) => {
          const box = path.getBoundingClientRect();
          return box.left > panelBox.left && box.right < panelBox.right &&
            path.scrollWidth > path.clientWidth;
        });
      });
      const disclosure = panel.getByText("Features", { exact: true });
      const caret = () => disclosure.evaluate(async (summary) => {
        const marker = getComputedStyle(summary, "::before");
        if (marker.content === "none" || !parseFloat(marker.borderLeftWidth))
          throw new Error("Features has no visible disclosure marker");
        await Promise.all(summary.getAnimations().map((animation) => animation.finished));
        return marker.rotate;
      });
      const closed = await caret();
      await disclosure.click();
      await features.waitFor();
      if (closed === await caret()) throw new Error("Features marker did not rotate");
      const featureTable = await features.ariaSnapshot();
      const layout = await features.evaluate(async (table) => {
        await document.fonts.ready;
        const popover = table.closest('[role="dialog"]');
        const panel = popover.getBoundingClientRect();
        const tableBox = table.getBoundingClientRect();
        const styles = getComputedStyle(popover);
        const cells = Array.from(table.querySelectorAll("tr > *"));
        const contained = panel.left >= 0 && panel.right <= innerWidth &&
          panel.top >= 0 && panel.bottom <= innerHeight &&
          popover.scrollWidth <= popover.clientWidth &&
          tableBox.left > panel.left && tableBox.right < panel.right;
        const cellsFit = cells.every((cell) => cell.scrollWidth <= cell.clientWidth);
        popover.scrollTop = popover.scrollHeight;
        const tail = popover.getBoundingClientRect().bottom;
        const canReachTail = table.getBoundingClientRect().bottom <= tail + 1;
        popover.scrollTop = 0;
        return {
          contained,
          cellsFit,
          canReachTail,
          panelWidth: Math.round(panel.width),
          columns: Array.from(table.querySelectorAll("thead th"), (column) =>
            Math.round(100 * column.getBoundingClientRect().width / tableBox.width)),
          background: styles.backgroundColor,
          ink: styles.color,
        };
      });
      const label = `${device}, ${palette}, ${transcript.width}×${transcript.height}`;
      for (const [check, passed] of Object.entries({
        "transcript contained": transcript.contained,
        "composer and transcript share a column": transcript.aligned,
        "navigator clears the reading column": transcript.railClear,
        "context reset label fits": resetFits,
        "code block scrolls locally": transcript.codeScrolls,
        "code block has its own action": await reply.getByRole("button", { name: "Copy code" })
          .evaluate((button) => !!button.offsetWidth && !button.innerText.trim() && !!button.querySelector("svg")),
        "long paths stay inside the popover": pathsFit,
        "popover and Features table contained": layout.contained,
        "Features labels and counts fit their cells": layout.cellsFit,
        "last Features row is reachable": layout.canReachTail,
      })) {
        if (!passed) throw new Error(`${label}: ${check}`);
      }
      metricsBaseline ??= metrics;
      featuresBaseline ??= featureTable;
      if (metrics !== metricsBaseline || featureTable !== featuresBaseline)
        throw new Error(`${label}: metrics or Features content changed across viewports or palettes`);
      cases.push(
        `${label}\n` +
        `  Sidebar: ${await sidebar.isVisible() ? "docked" : "closed drawer"}\n` +
        `  Transcript: ${transcript.proseWidth}px, ${transcript.proseLines} prose lines; code scrolls locally\n` +
        `  Prompts: ${rhythm.promptGap}px apart; progress to inspection: ${rhythm.readGap}px\n` +
        `  Activity offsets (thought, wrapped command, group, failure): ${offsets.join(" / ")}px\n` +
        `  Popover: ${layout.panelWidth}px; long paths elided; last row reachable\n` +
        `  Features columns: ${layout.columns.join("% / ")}%\n` +
        `  Popover background / ink: ${layout.background} / ${layout.ink}\n`,
      );
      await page.keyboard.press("Escape");
      await panel.waitFor({ state: "hidden" });

      const actions = page.getByRole("button", { name: "Thread actions", exact: true });
      await actions.click();
      const menu = page.getByRole("menu", { name: "Thread actions" });
      await menu.getByRole("menuitem", { name: "Delete" }).waitFor();
      cases.push((await menu.ariaSnapshot()).replace(/^/gm, "  ") + "\n");
      await page.keyboard.press("Escape");
      await menu.waitFor({state:"hidden"});

      const details = page.locator("#activity-details");
      await answer.getByRole("button", { name: "Details", exact: true }).press("Enter");
      await details.getByRole("button", { name: "Close details" }).click();
      await details.waitFor({ state: "hidden" });

      const attached = page.locator("[data-entry]").filter({ hasText: "@delivery.txt" });
      await attached.getByText("@delivery.txt", {exact:true}).click();
      await attached.getByRole("button", { name: /Open in Details/ }).click();
      await details.getByRole("img", { name: "Image 2" }).evaluate((img) => img.decode());
      if (palette === "dark") {
        const trigger = details.getByRole("button", { name: "Open Image 2" });
        await trigger.click();
        const viewer = page.getByRole("dialog", { name: "Image 2" });
        const image = viewer.getByRole("img");
        await image.evaluate((img) => img.decode());
        await image.hover();
        const original = await image.boundingBox();
        const cx = original.x + original.width / 2;
        const cy = original.y + original.height / 2;
        const target = { img: await image.elementHandle(), width: original.width };
        const zoomed = ({ img, width }) => img.getBoundingClientRect().width > width;
        const fitted = ({ img, width }) => Math.abs(img.getBoundingClientRect().width - width) < 1;
        await page.mouse.wheel(0, -400);
        await page.waitForFunction(zoomed, target);
        const enlarged = await image.boundingBox();
        await page.mouse.move(cx, cy);
        await page.mouse.down();
        await page.mouse.move(cx + 14, cy + 10, { steps: 3 });
        await page.mouse.up();
        await page.waitForFunction(({ img, x, y }) => {
          const moved = img.getBoundingClientRect();
          return Math.abs(moved.x - x - 14) <= 1 && Math.abs(moved.y - y - 10) <= 1;
        }, { ...target, x: enlarged.x, y: enlarged.y });
        await page.keyboard.press("0");
        await page.waitForFunction(fitted, target);
        await image.dispatchEvent("wheel", { ctrlKey: true, deltaY: -30, clientX: cx, clientY: cy });
        await page.waitForFunction(zoomed, target);
        await image.dblclick();
        await page.waitForFunction(fitted, target);
        await page.keyboard.press("=");
        await page.waitForFunction(zoomed, target);
        const centered = await image.boundingBox();
        await page.keyboard.press("ArrowRight");
        await page.waitForFunction(({ img, x }) => img.getBoundingClientRect().x < x,
          { ...target, x: centered.x });
        await page.keyboard.press("Escape");
        await viewer.waitFor({ state: "hidden" });
        await trigger.click();
        await image.hover();
        if (Math.abs((await image.boundingBox()).width - original.width) > 1)
          throw new Error("Reopening the image kept the previous zoom");
        await page.keyboard.press("Escape");
        await viewer.waitFor({ state: "hidden" });
      }
      const sources = await details.getByRole("list").evaluate((list) => {
        const box = list.getBoundingClientRect();
        if (box.left < 0 || box.right > innerWidth || list.scrollWidth > list.clientWidth)
          throw new Error("Attachments overflow the Details panel");
        return list.innerText;
      });
      attachmentBaseline ??= sources;
      if (sources !== attachmentBaseline) throw new Error(`${label}: attachment content changed`);
      await details.getByRole("button", { name: "Close details" }).click();
      await details.waitFor({ state: "hidden" });
    }
  }
  // Desktop scaling increases glyphs and control dimensions without widening
  // the reading measure in characters or misaligning it with the draft.
  for (const [width, height, expectedFont] of [
    [1920, 1080, 16],
    [2560, 1440, 18],
    [3840, 2160, 20],
    [2560, 720, 16],
  ]) {
    await page.setViewportSize({ width, height });
    await reply.scrollIntoViewIfNeeded();
    const fit = await reply.evaluate((prose, expected) => {
      const font = parseFloat(getComputedStyle(prose).fontSize);
      const text = prose.getBoundingClientRect();
      const column = prose.closest("[data-entry]").getBoundingClientRect();
      const composer = document.getElementById("composer-text")
        .closest('[data-slot="prompt-input"]').getBoundingClientRect();
      return font === expected &&
        text.width / font >= 40 && text.width / font <= 47 &&
        Math.abs(text.left - composer.left) < 2 &&
        Math.abs(column.width - composer.width) < 2 &&
        document.documentElement.scrollWidth <= innerWidth;
    }, expectedFont);
    if (!fit) throw new Error("Unbalanced reading and draft sizing at " + width + "×" + height);
  }
  await page.setViewportSize({ width: 390, height: 844 });
  // A narrow header offers the same inspector via Session details. Once
  // docked, switching tabs should preserve a selected source.
  await trigger.click();
  await panel.getByRole("button", { name: "Changes", exact: true }).click();
  const tabs = page.getByRole("tablist", { name: "Inspector" });
  await tabs.getByRole("tab", { name: "Changes", selected: true }).waitFor();
  await tabs.getByRole("tab", { name: "Changes" }).press("ArrowLeft");
  await page.keyboard.press("Enter");
  await tabs.getByRole("tab", { name: "Agents", selected: true }).waitFor();
  const context = page.getByRole("button", { name: "Context breakdown for main" });
  await context.waitFor();
  const card = page.getByRole("listitem").filter({ has: context });
  const heading = await page.getByRole("tabpanel", { name: "agents", exact: true })
    .getByRole("heading", { name: "Agents", exact: true }).boundingBox();
  const totalPosition = await page.getByTitle("Input tokens", { exact: true }).boundingBox();
  if (totalPosition.x <= heading.x + heading.width ||
      Math.abs(totalPosition.y + totalPosition.height / 2 - heading.y - heading.height / 2) > 2)
    throw new Error("Agent totals are not on the header row");
  const diff = card.getByTitle("Lines this agent changed");
  await diff.waitFor();
  if (!await diff.evaluate((el) => {
    const name = el.parentElement.previousElementSibling.getBoundingClientRect();
    const stat = el.getBoundingClientRect();
    return stat.left >= name.right &&
      Math.abs(name.top + name.height / 2 - stat.top - stat.height / 2) < 1;
  })) throw new Error("Diff statistics are not beside the agent name");
  if (await card.getByText("Throughput", { exact: true }).count())
    throw new Error("Agent usage leaked into the collapsed card");
  if (!await context.evaluate((el) => {
    const status = el.previousElementSibling.getBoundingClientRect();
    const bar = el.firstElementChild.getBoundingClientRect();
    return bar.top >= status.bottom && bar.height <= 6 && bar.width > 80;
  })) throw new Error("The context bar is not the third roster row");
  await context.press("Enter");
  const usage = page.getByRole("dialog", { name: "Context breakdown for main" });
  await usage.getByText("Throughput").waitFor();
  const rosterBaseline = await usage.ariaSnapshot();
  if (!await usage.evaluate((el) => {
    const box = el.getBoundingClientRect();
    return box.left >= 0 && box.right <= innerWidth && el.scrollWidth <= el.clientWidth;
  })) throw new Error("Agent usage popover overflowed the phone inspector");
  await page.keyboard.press("Escape");
  await usage.waitFor({ state: "hidden" });
  if (!await context.evaluate((button) => button === document.activeElement))
    throw new Error("Closing usage did not restore focus to its context bar");
  await card.getByText("main", { exact: true }).hover();
  await usage.getByText("Throughput").waitFor();
  if (!await context.evaluate((button) => button === document.activeElement))
    throw new Error("Hovering agent usage stole keyboard focus");
  await usage.hover();
  if (!await usage.isVisible())
    throw new Error("Moving from the roster card to its popover dismissed it");
  await tabs.hover();
  await usage.waitFor({ state: "hidden" });
  await page.keyboard.press("Escape");
  await tabs.waitFor({ state: "hidden" });
  await page.setViewportSize({ width: 1920, height: 540 });
  const opener = page.locator("[data-entry]").filter({ has: reply })
    .getByRole("button", { name: "Details", exact: true });
  await opener.press("Enter");
  await tabs.getByRole("tab", { name: "Changes" }).click();
  await tabs.getByRole("tab", { name: "Details" }).click();
  // Read an earlier row while Details is docked. Returning keyboard focus
  // to the original action must not scroll the reader back to that reply.
  await progress.evaluate((row) => { row.closest(".transcript-scroller").scrollTop = 0; });
  if (await opener.evaluate((button) => button.getBoundingClientRect().top <
    button.closest(".transcript-scroller").getBoundingClientRect().bottom))
    throw new Error("Details opener should be off screen before dismissal");
  const before = await progress.evaluate((row) => row.getBoundingClientRect().top);
  const closeDetails = page.locator("#activity-details").getByRole("button", { name: "Close details" });
  await closeDetails.press("Enter");
  await closeDetails.waitFor({ state: "detached" });
  if (!await opener.evaluate((button) => button === document.activeElement))
    throw new Error("Closing Details did not restore focus to the reply");
  const after = await progress.evaluate((row) => row.getBoundingClientRect().top);
  if (Math.abs(after - before) > 1)
    throw new Error("Closing Details moved the reading position from " + before + " to " + after);
  await page.setViewportSize({ width: 390, height: 844 });
  // Stream two fences in distinct paints. Per-block actions belong to settled text;
  // whole-response actions and code remain usable throughout.
  const live = { id: "followup", status: "inProgress", items: [] };
  const item = { id: "samples", type: "agentMessage", text: "Example snippets" };
  const emit = (method, params) => control.send(JSON.stringify({
    jsonrpc: "2.0", method, params: { threadId: thread.id, turnId: live.id, ...params },
  }));
  emit("turn/started", { turn: live });
  emit("item/started", { item });
  const samples = page.locator("[data-entry]").filter({ hasText: "Example snippets" });
  const copyCode = samples.getByRole("button", { name: "Copy code" });
  for (const word of ["alpha", "beta"]) {
    const delta = "\n\n```text\n" + word + "\n```";
    item.text += delta;
    emit("item/agentMessage/delta", { itemId: item.id, delta });
    await samples.locator("pre code").filter({ hasText: word }).waitFor();
    if (await copyCode.count() || !await samples.getByRole("button", { name: "Copy response" }).isVisible())
      throw new Error("Streaming code should keep response copy without a per-fence toolbar");
  }
  emit("item/completed", { item });
  emit("turn/completed", { turn: { ...live, status: "completed", items: [item] } });
  await copyCode.nth(1).waitFor();
  if (await copyCode.count() !== 2) throw new Error("Expected one action per settled code block");
  const failed = { ...live, id: "timeout" };
  emit("turn/started", { turnId: failed.id, turn: failed });
  emit("turn/completed", {
    turnId: failed.id,
    turn: { ...failed, status: "failed", durationMs: 1672778, error: { message: "No response after 240s." } },
  });
  const alert = page.locator("[data-thread-activity]").getByRole("status").filter({ hasText: "240s" });
  const failure = await alert.innerText();
  return [
    `Profiles\n${profileBaseline}`,
    `Shell composer\n${firstShell}\n${shellPrompt}\n${shellTarget}`,
    `Agent usage\n${rosterBaseline}`,
    `Session metrics\n${metricsBaseline}`,
    `Features table\n${featuresBaseline}`,
    `Edit rows\n${edits}`,
    `Attachment Details\n${attachmentBaseline}`,
    `Context boundary\n${resetLabel}`,
    `Failed turn\n${failure}`,
    cases.join("\n"),
  ].join("\n\n");
}
