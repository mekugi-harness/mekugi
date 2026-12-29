async (page) => {
  const text = (text) => ({ type: "text", text, text_elements: [] });
  const equal = (actual, expected) => {
    if (JSON.stringify(actual) !== JSON.stringify(expected))
      throw new Error(
        `got ${JSON.stringify(actual)}; want ${JSON.stringify(expected)}`,
      );
  };
  const envelope = (answer) =>
    `<question_answers>[${JSON.stringify(answer)}]</question_answers>`;
  const png =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNYmej7HwAFZQJXtCFT+wAAAABJRU5ErkJggg==";
  const imageInput = { type: "image", url: `data:image/png;base64,${png}` };
  const pasteImage = (target) =>
    target.evaluate((element, png) => {
      const bytes = Uint8Array.from(atob(png), (char) => char.charCodeAt(0));
      const data = new DataTransfer();
      data.items.add(new File([bytes], "fixture.png", { type: "image/png" }));
      element.dispatchEvent(
        new ClipboardEvent("paste", { bubbles: true, clipboardData: data }),
      );
    }, png);
  const thread = {
    id: "questions",
    cwd: "/workspace",
    name: "Question fixture",
    preview: "Question fixture",
    status: { type: "idle" },
    turns: [],
  };
  const turn = {
    id: "turn-1",
    status: "inProgress",
    items: [
      { id: "release", type: "userMessage", content: [text("Plan the release.")] },
    ],
  };
  const questionItem = {
    id: "ask",
    type: "agentMessage",
    text: "Flattened wire summary should not be drawn.",
    delivery: "async",
    questions: [
      {
        id: "q4",
        header: "Channel",
        question: "Which release channel?",
        options: [
          {
            label: "Stable",
            description: "Only supported builds",
            preview: { kind: "text", text: "The stable update has no pre-release features." },
            recommended: true,
          },
          { label: "Preview", recommended: false },
        ],
      },
      {
        id: "q5",
        header: "Audience",
        question: "Who should be notified?",
        options: null,
      },
      {
        id: "q6",
        header: "Follow-up",
        question: "Do you have a follow-up?",
        options: null,
      },
      {
        id: "q7",
        header: "Screenshot",
        question: "Can you share a screenshot?",
        options: null,
      },
    ],
  };
  let control;
  let controlReady;
  const resumed = new Promise((resolve) => {
    controlReady = resolve;
  });
  let history = [];
  let firstSteer = true;
  let rewindPreview;
  const mutations = [];
  const imageReads = [];
  const emit = (method, params) =>
    control.send(
      JSON.stringify({
        jsonrpc: "2.0",
        method,
        params: { threadId: thread.id, ...params },
      }),
    );
  await page.route("**/api/resources/image", (route) => {
    imageReads.push(route.request().postDataJSON());
    return route.fulfill({
      contentType: "image/png",
      body: Buffer.from(png, "base64"),
    });
  });
  await page.routeWebSocket("**/api/control", (socket) => {
    socket.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      if (id === undefined) return;
      const send = (result) =>
        socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      switch (method) {
        case "initialize":
          send({ userAgent: "Question fixture" });
          break;
        case "thread/list":
          send({
            data: params.archived || params.parentThreadId ? [] : [thread],
          });
          break;
        case "thread/resume":
          control = socket;
          send({
            thread,
            initialTurnsPage: { data: history.slice().reverse() },
          });
          controlReady();
          break;
        case "thread/subtree/list":
          send({ data: [thread] });
          break;
        case "thread/turns/list":
          send({ data: history.slice().reverse() });
          break;
        case "thread/revert/preview":
          rewindPreview = params;
          send({ changeIds: [], reason: "No edits to restore." });
          break;
        case "turn/start":
        case "turn/steer": {
          mutations.push({ method, params });
          if (method === "turn/steer" && firstSteer) {
            firstSteer = false;
            socket.send(
              JSON.stringify({
                jsonrpc: "2.0",
                id,
                error: { code: -32602, message: "Fixture refused this reply." },
              }),
            );
            break;
          }
          const steer = method === "turn/steer";
          const target = steer
            ? turn
            : { id: `turn-${history.length + 1}`, items: [] };
          const item = {
            id: `reply-${mutations.length}`,
            type: "userMessage",
            content: params.input,
          };
          target.items.push(item);
          if (!steer) history.push(target);
          send(steer ? { turnId: turn.id } : { turn: target });
          emit("item/started", { turnId: target.id, item });
          emit("item/completed", { turnId: target.id, item });
          target.status = "completed";
          emit("turn/completed", { turn: target });
          break;
        }
        default:
          send({ data: [] });
      }
    });
  });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await page.getByLabel("Machine name").fill("Questions");
  await page.getByLabel("Connector URL").fill(page.url());
  await page.getByLabel("Access token").fill("a".repeat(64));
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page
    .getByRole("navigation", { name: "Threads" })
    .getByRole("link")
    .first()
    .click();
  await page.locator("#composer-text").waitFor();
  await resumed;

  history = [turn];
  emit("turn/started", { turn });
  turn.items.push(questionItem);
  emit("item/started", { turnId: turn.id, item: questionItem });
  emit("item/completed", { turnId: turn.id, item: questionItem });
  const prompt = page.locator("[data-prompt]");
  const row = page.locator('[data-kind="question"]');
  const submit = page.getByRole("button", {
    name: "Submit answer",
    exact: true,
  });
  const note = page.getByRole("textbox", { name: "Note (optional)" });
  await note.waitFor();
  equal(await page.getByRole("radio", { name: /Stable/ }).isChecked(), true);
  equal(mutations.length, 0);
  const pending = await prompt.ariaSnapshot();
  for (const width of [1280, 820, 390]) {
    await page.setViewportSize({ width, height: 640 });
    const reachable = await prompt.evaluate(async (element) => {
      await document.fonts.ready;
      await new Promise((resolve) => requestAnimationFrame(resolve));
      const panel = element.parentElement;
      const submit = element.querySelector('button[type="submit"]');
      const skip = element.querySelector('input[value="skip"]');
      const visible = (control) => {
        const rect = control.getBoundingClientRect();
        const hit = document.elementFromPoint(
          rect.left + rect.width / 2,
          rect.bottom - 1,
        );
        return control.contains(hit);
      };
      panel.scrollTop = 0;
      const start = visible(submit);
      panel.scrollTop = panel.scrollHeight;
      return {
        start,
        scrolled: panel.scrollTop > 0,
        fits: panel.scrollWidth <= panel.clientWidth,
        skip: visible(skip),
        submit: visible(submit),
      };
    });
    equal(reachable, {
      start: true,
      scrolled: true,
      fits: true,
      skip: true,
      submit: true,
    });
    await page.setViewportSize({ width, height: 900 });
    const contained = await prompt.evaluate((element) => {
      const bounds = element.getBoundingClientRect();
      return (
        bounds.width > 0 &&
        bounds.left >= 0 &&
        bounds.right <= window.innerWidth
      );
    });
    equal(contained, true);
  }
  await page.emulateMedia({ colorScheme: "dark" });
  await note.fill("Keep the rollout quiet.");
  await pasteImage(note);
  await prompt.getByRole("list", { name: "Attachments" }).waitFor();
  await submit.click();
  await page
    .getByRole("alert")
    .filter({ hasText: "Fixture refused this reply." })
    .waitFor();
  equal(await note.inputValue(), "Keep the rollout quiet.");
  await submit.click();
  await prompt.getByText("Who should be notified?").waitFor();
  await row.getByText("Keep the rollout quiet.").waitFor();
  const inlineImage = row.getByRole("listitem")
    .filter({ hasText: "Which release channel?" })
    .getByRole("img", { name: "Answer image 1" });
  await inlineImage.evaluate((image) => image.decode());
  equal(
    mutations.slice(0, 2).map(({ method, params }) => ({
      method,
      threadId: params.threadId,
      expectedTurnId: params.expectedTurnId,
      input: params.input,
    })),
    Array.from({ length: 2 }, () => ({
      method: "turn/steer",
      threadId: thread.id,
      expectedTurnId: turn.id,
      input: [
        text(
          envelope({ id: "q4", choice: 1, note: "Keep the rollout quiet." }),
        ),
        imageInput,
      ],
    })),
  );
  await prompt
    .getByRole("textbox", { name: "Your answer" })
    .fill("Support and QA");
  await submit.click();
  await prompt.getByText("Do you have a follow-up?").waitFor();
  await prompt.getByRole("radio", { name: "Skip this question" }).check();
  await submit.click();
  await prompt.getByText("Can you share a screenshot?").waitFor();
  await pasteImage(prompt.getByRole("textbox", { name: "Your answer" }));
  await prompt.getByRole("list", { name: "Attachments" }).waitFor();
  await submit.click();
  await prompt.waitFor({ state: "hidden" });
  const imageOnly = row.getByRole("listitem")
    .filter({ hasText: "Can you share a screenshot?" })
    .getByRole("img", { name: "Answer image 1" });
  await imageOnly.evaluate((image) => image.decode());
  equal(
    mutations
      .slice(2)
      .map(({ method, params }) => ({ method, input: params.input })),
    [
      {
        method: "turn/start",
        input: [text(envelope({ id: "q5", other: "Support and QA" }))],
      },
      {
        method: "turn/start",
        input: [text(envelope({ id: "q6", skipped: true }))],
      },
      {
        method: "turn/start",
        input: [text(envelope({ id: "q7", other: "[Image 1]" })), imageInput],
      },
    ],
  );
  const userRows = page.locator('[data-kind="user"]');
  equal(await userRows.count(), 1);
  await userRows.getByText("Plan the release.", { exact: true }).waitFor();
  const resolvedSnapshot = () => row.ariaSnapshot();
  const resolved = await resolvedSnapshot();
  const imageReadCount = imageReads.length;
  await page.reload();
  await row.getByText("Skipped").waitFor();
  await inlineImage.evaluate((image) => image.decode());
  await imageOnly.evaluate((image) => image.decode());
  equal(await resolvedSnapshot(), resolved);
  equal(await userRows.count(), 1);
  await userRows.getByText("Plan the release.", { exact: true }).waitFor();
  for (const reads of [imageReads.slice(0, imageReadCount), imageReads.slice(imageReadCount)]) {
    equal([...new Set(reads.map(({ body }) => body.itemId))].sort(), ["reply-2", "reply-5"]);
    for (const { thread: threadId, body } of reads)
      equal([threadId, body.index, body.image], [thread.id, 0, ""]);
  }
  equal(await prompt.count(), 0);
  const composer = page.locator("#composer-text");
  await composer.fill("/rewind");
  await composer.press("Enter");
  const dialog = page.getByRole("dialog", { name: "Rewind before a user message" });
  const answer = dialog.getByRole("button", {
    name: "Question answer: q4: Option 1: Keep the rollout quiet.",
  });
  await answer.waitFor();
  const rewind = await dialog.ariaSnapshot();
  await answer.click();
  await page.getByText("No edits to restore.").waitFor();
  equal(rewindPreview, {
    threadId: thread.id,
    beforeTurnId: turn.id,
    beforeItemId: "reply-2",
  });
  return [
    `Pending picker\n${pending}`,
    `Resolved transcript and replay\n${resolved}`,
    `Rewind points\n${rewind}\n`,
  ].join("\n\n");
}
