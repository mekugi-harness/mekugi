async (page) => {
  const equal = (actual, expected, label = "") => {
    if (JSON.stringify(actual) !== JSON.stringify(expected)) {
      throw new Error(
        `${label ? label + ": " : ""}got ${JSON.stringify(actual)}; want ${JSON.stringify(expected)}`,
      );
    }
  };
  const textPart = (text) => ({ type: "text", text, text_elements: [] });
  const longOutput = Array.from({ length: 30 }, (_, i) => `line ${i + 1}`).join("\n");
  const fillerItems = Array.from({ length: 24 }, (_, i) => ({
    id: `filler-msg-${i}`,
    type: "agentMessage",
    text: `Intermediate update ${i + 1}: keeping the transcript tall so the original question scrolls well above the viewport.\n\nSecond paragraph for item ${i + 1}.`,
    phase: "commentary",
  }));

  const turn = {
    id: "turn-1",
    status: "completed",
    items: [
      { id: "u-1", type: "userMessage", content: [textPart("Investigate UX improvements")] },
      {
        id: "ask-1",
        type: "agentMessage",
        text: "Question",
        delivery: "async",
        questions: [
          {
            id: "q1",
            header: "Target",
            question: "Which target should we update first?",
            options: [{ label: "WebUI", recommended: true }, { label: "TUI" }],
          },
        ],
      },
      ...fillerItems,
      {
        id: "thought-single",
        type: "reasoning",
        summary: ["Single-line thought without extra body"],
        content: [],
      },
      {
        id: "between-thoughts",
        type: "agentMessage",
        text: "Separator between thoughts.",
        phase: "commentary",
      },
      {
        id: "thought-multi",
        type: "reasoning",
        summary: ["**Multi-line thought**\n\nHidden thought body details."],
        content: [],
      },
      {
        id: "cmd-short",
        type: "commandExecution",
        command: "git status -sb",
        cwd: "/workspace",
        status: "completed",
        exitCode: 0,
        durationMs: 12,
        aggregatedOutput: "## main\n M src/App.svelte\n",
      },
      {
        id: "cmd-long",
        type: "commandExecution",
        command: "cat verbose.log",
        cwd: "/workspace",
        status: "completed",
        exitCode: 0,
        durationMs: 42,
        aggregatedOutput: longOutput,
      },
      {
        id: "reply-delayed",
        type: "userMessage",
        content: [textPart('<question_answers>[{"id":"q1","choice":1}]</question_answers>')],
      },
    ],
  };

  const thread = {
    id: "ux-thread",
    cwd: "/workspace",
    name: "Release polish session",
    preview: "Release polish session",
    status: { type: "idle" },
    turns: [turn],
  };

  await page.routeWebSocket("**/api/control", (socket) => {
    socket.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      if (id === undefined) return;
      const send = (result) =>
        socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      switch (method) {
        case "initialize":
          send({ userAgent: "UX fixture" });
          break;
        case "thread/list":
          send({
            data: params.archived || params.parentThreadId ? [] : [thread],
          });
          break;
        case "thread/resume":
        case "thread/read":
          send({ thread, model: "fixture", modelProvider: "fixture", cwd: "/workspace" });
          break;
        case "thread/item/read": {
          const item = turn.items.find((candidate) => candidate.id === params.itemId);
          send({ item });
          break;
        }
        case "model/list":
          send({
            data: [{ id: "fixture", displayName: "Fixture", isDefault: true, supportedReasoningEfforts: [] }],
          });
          break;
        default:
          send({ data: [] });
      }
    });
  });

  await page.setViewportSize({ width: 1280, height: 720 });
  await page.getByLabel("Machine name").fill("UX Box");
  await page.getByLabel("Connector URL").fill(page.url());
  await page.getByLabel("Access token").fill("a".repeat(64));
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.waitForFunction(() => document.title === "UX Box · Mekugi");
  await page
    .getByRole("navigation", { name: "Threads" })
    .getByRole("link", { name: /Release polish session/ })
    .click();
  await page.getByText("Which target should we update first?").waitFor();

  // 1. Page title uses the session title instead of the machine name.
  await page.waitForFunction(() => document.title === "Release polish session · Mekugi");
  equal(await page.title(), "Release polish session · Mekugi", "session page title");

  // 2. Thoughts: single-line thought never opens Details pane; multi-line thought expands inline.
  const singleThought = page.locator('[data-entry]').filter({ hasText: "Single-line thought without extra body" });
  await singleThought.scrollIntoViewIfNeeded();
  await singleThought.click();
  equal(await page.getByRole("heading", { name: "reasoning" }).count(), 0, "single thought no details pane");

  const multiThought = page.locator('[data-entry]').filter({ hasText: "Multi-line thought" });
  await multiThought.getByRole("button", { name: /Multi-line thought/ }).click();
  await multiThought.getByText("Hidden thought body details.").waitFor();
  equal(await page.locator("aside").count(), 0, "multi thought expands inline without aside");

  // 3. Short command details expand inline; long command details open the Details pane.
  const shortCmd = page.locator('[data-entry]').filter({ hasText: "git status -sb" });
  await shortCmd.scrollIntoViewIfNeeded();
  await shortCmd.click();
  const inlinePanel = shortCmd.locator("[data-inline-details]");
  await inlinePanel.waitFor();
  await inlinePanel.getByText("M src/App.svelte").waitFor();
  equal(await page.locator("aside").count(), 0, "short details stays inline");
  // Clicking the row header again collapses inline details.
  await shortCmd.getByText("git status -sb").first().click();
  await inlinePanel.waitFor({ state: "detached" });

  // Clicking Open in Details pops it into the Details pane.
  await shortCmd.click();
  await inlinePanel.waitFor();
  await inlinePanel.getByRole("button", { name: /Open in Details/ }).click();
  await page.locator("aside").getByText("M src/App.svelte").waitFor();
  await inlinePanel.waitFor({ state: "detached" });
  await page.locator("aside").getByRole("button", { name: "Close details" }).click();
  await page.locator("aside").waitFor({ state: "detached" });

  // Long command (> 20 lines) opens the Details pane directly.
  const longCmd = page.locator('[data-entry]').filter({ hasText: "cat verbose.log" });
  await longCmd.scrollIntoViewIfNeeded();
  await longCmd.click();
  await page.locator("aside").getByText("line 30").waitFor();
  equal(await longCmd.locator("[data-inline-details]").count(), 0, "long details uses Details pane");
  await page.locator("aside").getByRole("button", { name: "Close details" }).click();
  await page.locator("aside").waitFor({ state: "detached" });

  // 4. Delayed question_reply anchor jumps back to the original question even when pinned at bottom.
  const anchorBtn = page.getByRole("button", { name: /Answered.*Target: WebUI/ });
  await anchorBtn.scrollIntoViewIfNeeded();
  // Ensure we are pinned at the bottom before clicking the anchor.
  const scroller = page.locator(".overflow-y-auto.overscroll-contain").first();
  await scroller.evaluate((el) => {
    el.scrollTop = el.scrollHeight;
  });
  await page.waitForTimeout(100);
  await anchorBtn.click();
  // Wait past the smooth scroll + guard timer and verify the question row is visible in the viewport.
  await page.waitForFunction(() => {
    const scrollerEl = document.querySelector(".overflow-y-auto.overscroll-contain");
    const qRow = Array.from(document.querySelectorAll("[data-entry]")).find((el) =>
      el.textContent?.includes("Which target should we update first?"),
    );
    if (!scrollerEl || !qRow) return false;
    const view = scrollerEl.getBoundingClientRect();
    const rect = qRow.getBoundingClientRect();
    return rect.top >= view.top - 10 && rect.bottom <= view.bottom + 10;
  }, undefined, { timeout: 5000 });
  // Ensure it does NOT snap back to the bottom after settling.
  await page.waitForTimeout(800);
  const stillVisible = await page.evaluate(() => {
    const scrollerEl = document.querySelector(".overflow-y-auto.overscroll-contain");
    const qRow = Array.from(document.querySelectorAll("[data-entry]")).find((el) =>
      el.textContent?.includes("Which target should we update first?"),
    );
    if (!scrollerEl || !qRow) return false;
    const view = scrollerEl.getBoundingClientRect();
    const rect = qRow.getBoundingClientRect();
    return rect.top >= view.top - 10 && rect.bottom <= view.bottom + 10;
  });
  equal(stillVisible, true, "question stays visible after anchor jump settles");

  return "ok";
}
