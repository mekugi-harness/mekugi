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
    assignmentSources: 4,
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
  const authored = (id, type, props, fallbackText) => ({
    id: "code-mode-visualization:" + id,
    type: "functionCallOutput",
    namespace: "functions",
    name: "exec",
    output: JSON.stringify({ version: 1, root: "view",
      elements: { view: { type, props } }, fallbackText }),
  });
  const architecture = authored("flow", "FlowDiagram", {
    title: "How a response reaches your terminal",
    layers: [[{ id: "client", label: "Client", detail: "Request and context" }],
      [{ id: "runtime", label: "Runtime", detail: "Runs tools" }],
      [{ id: "model", label: "Model", detail: "Plan and answer" }]],
    links: [{ from: "client", to: "runtime", label: "Request" },
      { from: "runtime", to: "model", label: "Context" }],
  }, "Client, runtime, and model cooperate on a single request.");
  const trend = authored("line", "LineChart", {
    title: "Conversation payload",
    labels: ["Turn 1", "Turn 2", "Turn 3", "Turn 4", "Turn 5", "Turn 6"],
    xLabel: "Conversation turn", unit: "K tokens",
    series: [{ label: "Replay", values: [10, 28, 45, 62, 80, 100] },
      { label: "Continuation", values: [18, 18, 18, 18, 18, 18] }],
  }, "Replay rises to 100K tokens; continuation stays flat.");
  const diagramFigure = page.locator('figure[data-visualization="flow"]');
  const trendFigure = page.locator('figure[data-visualization="line"]');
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
        id: "context",
        type: "functionCallOutput",
        namespace: "context",
        name: "attachments",
        output: [
          { type: "input_text", text: "skip café\nReady to ship." },
          {
            type: "input_image",
            image_url: "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==",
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
      architecture,
      trend,
      {
        id: "reset", type: "contextCompaction", summaryFree: true,
        contextTokens: 171300, contextWindow: 285000,
        startedAtMs: 1700000093000, completedAtMs: 1700000094120,
      },
      { id: "report", type: "agentMessage", text: report },
    ],
  };
  const family = [thread, ...descendants];
  const history = [turn];
  const startupOptions = [];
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
          send({ thread, model: "custom/vendor-model", initialTurnsPage: { data: history } });
          break;
        case "model/list":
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
          startupOptions.push({ model: params.model, config: params.config });
          socket.send(JSON.stringify({
            jsonrpc: "2.0", id,
            error: { code: -32600, message: "No default model is available." },
          }));
          break;
        case "thread/subtree/list":
          send({ data: family });
          break;
        case "thread/turns/list":
          send({ data: history });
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
  const expected = [
    { model: null },
    { model: "gpt-test", config: { model_reasoning_effort: "medium" } },
    { model: "gpt-test" },
  ];
  if (JSON.stringify(startupOptions) !== JSON.stringify(expected)) {
    throw new Error(`Unexpected model or reasoning sent at startup: ${JSON.stringify(startupOptions)}`);
  }
  await sidebar.getByRole("link", { name: thread.name }).click();
  await page.getByTitle("Model settings", { exact: true }).click();
  await page.getByRole("radio", { name: "Vendor model", exact: true }).waitFor();
  if (await page.getByRole("radio", { name: "GPT fixture", exact: true }).count()) {
    throw new Error("The composer picker showed the machine's default catalog");
  }
  await page.keyboard.press("Escape");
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
      for (const figure of [diagramFigure, trendFigure]) {
        await figure.scrollIntoViewIfNeeded();
        if (!await figure.evaluate((node) => {
          const box = node.getBoundingClientRect();
          return box.width > 250 && box.left >= 0 && box.right <= innerWidth &&
            document.documentElement.scrollWidth <= innerWidth;
        })) throw new Error("An inline visual overflowed the transcript");
      }
      const expectedFlow = await diagramFigure.evaluate((figure) =>
        figure.clientWidth - parseFloat(getComputedStyle(figure).paddingInline) * 2 >= 608
          ? "horizontal" : "vertical");
      if (!await diagramFigure.locator('[data-visual-layout="' + expectedFlow + '"]').isVisible())
        throw new Error("Unexpected responsive flow orientation");
      if (device === "Desktop" && palette === "dark") {
        await diagramFigure.getByText("Show connections", { exact: true }).press("Enter");
        await diagramFigure.getByText("· Context", { exact: true }).waitFor();
        await diagramFigure.getByText("Show connections", { exact: true }).press("Enter");
        const previous = trendFigure.getByRole("button", { name: "Previous point" });
        const readout = trendFigure.locator('[aria-live="polite"]');
        await previous.press("Enter");
        await readout.getByText("Replay: 80 K tokens", { exact: false }).waitFor();
        await trendFigure.getByRole("button", { name: "Next point" }).press("Enter");
        await readout.getByText("Replay: 100 K tokens", { exact: false }).waitFor();
        await trendFigure.getByText("View data table", { exact: true }).press("Enter");
        await trendFigure.getByRole("table", { name: "Conversation payload data" }).waitFor();
        await trendFigure.getByText("View data table", { exact: true }).press("Enter");
      }
      const spacing = () => progress.evaluate(async (row) => {
        await document.fonts.ready;
        const prose = row.querySelector(".prose").getBoundingClientRect();
        const summary = row.nextElementSibling.querySelector("summary").getBoundingClientRect();
        const prompts = Array.from(document.querySelectorAll('[data-slot="bubble-content"]'),
          (bubble) => bubble.getBoundingClientRect());
        return {
          readGap: Math.round(summary.top - prose.bottom),
          promptGap: Math.round(prompts[1].top - prompts[0].bottom),
          promptHeight: Math.round(prompts[1].height),
        };
      });
      const rhythm = await spacing();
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
        const bounds = prose.getBoundingClientRect();
        const table = prose.querySelector("table").getBoundingClientRect();
        const composer = document.getElementById("composer-text")
          .closest('[data-slot="prompt-input"]').getBoundingClientRect();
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
          aligned: Math.abs(bounds.left - composer.left) <= 1 &&
            Math.abs(bounds.right - composer.right) <= 1,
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
      await panel.getByText("Features", { exact: true }).click();
      await features.waitFor();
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
        const canReachTail = popover.scrollTop > 0 &&
          Array.from(popover.querySelectorAll("button")).some((button) =>
            button.textContent.trim() === "Archive" &&
              button.getBoundingClientRect().bottom <= tail);
        popover.scrollTop = 0;
        return {
          contained,
          cellsFit,
          canReachTail,
          panelWidth: Math.round(panel.width),
          columns: Array.from(table.querySelectorAll("thead th"), (column) =>
            Math.round(column.getBoundingClientRect().width)),
          background: styles.backgroundColor,
          ink: styles.color,
        };
      });
      const label = `${device}, ${palette}, ${transcript.width}×${transcript.height}`;
      for (const [check, passed] of Object.entries({
        "transcript contained": transcript.contained,
        "composer and transcript share a column": transcript.aligned,
        "context reset label fits": resetFits,
        "code block scrolls locally": transcript.codeScrolls,
        "code block has its own action": await reply.getByRole("button", { name: "Copy code" })
          .evaluate((button) => !!button.offsetWidth && !button.innerText.trim() && !!button.querySelector("svg")),
        "long paths stay inside the popover": pathsFit,
        "popover and Features table contained": layout.contained,
        "Features labels and counts fit their cells": layout.cellsFit,
        "popover scrolls to its footer": layout.canReachTail,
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
        `  Popover: ${layout.panelWidth}px; long paths elided; footer reachable\n` +
        `  Features columns: ${layout.columns.join(" / ")}px\n` +
        `  Popover background / ink: ${layout.background} / ${layout.ink}\n`,
      );
      await page.keyboard.press("Escape");
      await panel.waitFor({ state: "hidden" });

      const details = page.locator("#activity-details");
      await answer.getByRole("button", { name: "Details", exact: true }).press("Enter");
      await details.getByRole("button", { name: "Close details" }).click();
      await details.waitFor({ state: "hidden" });

      const attached = page.locator("[data-entry]").filter({ hasText: "@delivery.txt" });
      await attached.getByRole("button", { name: "Details" }).click();
      await details.getByRole("img", { name: "Image 2" }).evaluate((img) => img.decode());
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
      const composer = document.getElementById("composer-text")
        .closest('[data-slot="prompt-input"]').getBoundingClientRect();
      return font === expected &&
        text.width / font >= 40 && text.width / font <= 47 &&
        Math.abs(text.left - composer.left) < 2 &&
        Math.abs(text.width - composer.width) < 2 &&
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
  await page.keyboard.press("Escape");
  await tabs.waitFor({ state: "hidden" });
  await page.setViewportSize({ width: 1920, height: 720 });
  const opener = page.locator("[data-entry]").filter({ has: reply })
    .getByRole("button", { name: "Details", exact: true });
  await opener.press("Enter");
  await tabs.getByRole("tab", { name: "Changes" }).click();
  await tabs.getByRole("tab", { name: "Details" }).click();
  // Read an earlier row while Details is docked. Returning keyboard focus
  // to the original action must not scroll the reader back to that reply.
  await progress.evaluate((row) => row.scrollIntoView({ block: "start" }));
  if (await opener.evaluate((button) => button.getBoundingClientRect().top < innerHeight))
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
  const liveVisuals = [architecture, trend].map((source) => ({ ...source, id: source.id + "-live" }));
  for (const [index, kind] of ["flow", "line"].entries()) {
    emit("item/completed", { item: liveVisuals[index] });
    await page.locator(`figure[data-visualization="${kind}"]`).nth(1).waitFor();
  }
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
  const completed = { ...live, status: "completed", items: [...liveVisuals, item] };
  history.push(completed);
  emit("turn/completed", { turn: completed });
  await copyCode.nth(1).waitFor();
  if (await copyCode.count() !== 2) throw new Error("Expected one action per settled code block");
  await page.reload();
  await diagramFigure.nth(1).waitFor();
  await trendFigure.nth(1).waitFor();
  return [
    `Session metrics\n${metricsBaseline}`,
    `Features table\n${featuresBaseline}`,
    `Edit rows\n${edits}`,
    `Attachment Details\n${attachmentBaseline}`,
    `Context boundary\n${resetLabel}`,
    cases.join("\n"),
  ].join("\n\n");
}
