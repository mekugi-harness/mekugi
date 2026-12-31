async (page) => {
  const equal = (actual, expected, label = "") => {
    if (JSON.stringify(actual) !== JSON.stringify(expected)) {
      throw new Error(
        `${label ? label + ": " : ""}got ${JSON.stringify(actual)}; want ${JSON.stringify(expected)}`,
      );
    }
  };
  const thread = {
    id: "cmd-targets",
    cwd: "/workspace",
    name: "Command target fixture",
    preview: "Command target fixture",
    status: { type: "idle" },
    turns: [],
  };
  const longInspectPath =
    "mekugi-tui/apps/mekugi/internal/acpbridge/session_store.go";
  const longDeletedPath =
    "mekugi-tui/apps/mekugi/internal/acpbridge/deleted_inspect_target.go";
  const files = {
    "/workspace/src/my file.go": "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\n",
    "/workspace/src/two.go": "two 1\ntwo 2\ntwo 3\ntwo 4\n",
    "/workspace/src/fixtures": "extensionless file\n",
    "/workspace/pkg/sub/rel.go": "rel 1\nrel 2\nrel 3\nrel 4\n",
    "/workspace/src/long.go": Array.from({ length: 300 }, (_, i) => `long ${i + 1}\n`).join(""),
    [`/workspace/${longInspectPath}`]: "package acpbridge\n",
  };
  // A long sidebar list must stay inside its scroller, not stretch the page.
  const fillers = Array.from({ length: 80 }, (_, i) => ({
    ...thread,
    id: `filler-${i}`,
    name: `Filler thread ${i}`,
    preview: `Filler thread ${i}`,
  }));
  const restoredTurn = {
    id: "turn-restored",
    status: "completed",
    items: [
      {
        id: "cmd-reads",
        type: "commandExecution",
        command: 'mcat "src/my file.go" 1:2 5:6 src/two.go 3:4 src/long.go 280:281',
        cwd: "/workspace",
        status: "completed",
        exitCode: 0,
        display: {
          script: 'mcat "src/my file.go" 1:2 5:6 src/two.go 3:4 src/long.go 280:281',
          segments: ['mcat "src/my file.go" 1:2 5:6 src/two.go 3:4 src/long.go 280:281'],
          stepKinds: ["read"],
          stepSubjects: ['src/my file.go 1:2 5:6 src/two.go 3:4 src/long.go 280:281'],
          stepDetails: [
            {
              type: "reads",
              targets: [
                { path: "src/my file.go", ranges: ["1:2", "5:6"] },
                { path: "src/two.go", ranges: ["3:4"] },
                { path: "src/long.go", ranges: ["280:281"] },
              ],
            },
          ],
          effectiveCwd: "/workspace",
        },
      },
      {
        id: "cmd-subdir",
        type: "commandExecution",
        command: "mcat rel.go 2:3",
        cwd: "/workspace",
        status: "completed",
        exitCode: 0,
        display: {
          script: "mcat rel.go 2:3",
          segments: ["mcat rel.go 2:3"],
          stepKinds: ["read"],
          stepSubjects: ["rel.go 2:3"],
          stepDetails: [
            {
              type: "reads",
              targets: [{ path: "rel.go", ranges: ["2:3"] }],
            },
          ],
          effectiveCwd: "/workspace/pkg/sub",
        },
      },
      {
        id: "cmd-skill",
        type: "commandExecution",
        command: "skills-mgr get commit",
        cwd: "/workspace",
        status: "completed",
        exitCode: 0,
        display: {
          script: "skills-mgr get commit",
          segments: ["skills-mgr get commit"],
          stepKinds: ["skill"],
          stepSubjects: ["commit"],
          stepDetails: [
            {
              type: "reads",
              targets: [{ path: "commit", ranges: [] }],
            },
          ],
          effectiveCwd: "/workspace",
        },
      },
      {
        id: "cmd-fallback",
        type: "commandExecution",
        command: "cat legacy.go",
        cwd: "/workspace",
        status: "completed",
        exitCode: 0,
        display: {
          script: "cat legacy.go",
          segments: ["cat legacy.go"],
          stepKinds: ["read"],
          stepSubjects: ["legacy.go"],
          effectiveCwd: "/workspace",
        },
      },
    ],
  };

  const fileRequests = [];
  const changesCursors = [];
  let control;
  let controlReady;
  const resumed = new Promise((resolve) => {
    controlReady = resolve;
  });

  await page.route("**/api/resources/file", (route) => {
    const req = route.request().postDataJSON();
    if (req.body.paths) {
      return route.fulfill({
        json: { paths: req.body.paths.filter((path) => Object.hasOwn(files, path)) },
      });
    }
    fileRequests.push(req.body.path);
    const text = files[req.body.path];
    if (text === undefined) {
      return route.fulfill({
        status: 404,
        contentType: "application/json",
        body: JSON.stringify({ message: "Not found" }),
      });
    }
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ text }),
    });
  });

  await page.routeWebSocket("**/api/control", (socket) => {
    socket.onMessage((raw) => {
      const { id, method, params } = JSON.parse(raw);
      if (id === undefined) return;
      const send = (result) => socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      switch (method) {
        case "initialize":
          send({ userAgent: "Command target fixture" });
          break;
        case "thread/list":
          send({ data: params.archived || params.parentThreadId ? [] : [thread, ...fillers] });
          break;
        case "thread/resume":
          control = socket;
          send({ thread, initialTurnsPage: { data: [restoredTurn] } });
          controlReady();
          break;
        case "thread/subtree/list":
          send({ data: [thread] });
          break;
        case "thread/turns/list":
          send({ data: [restoredTurn] });
          break;
        case "thread/changes/read": {
          changesCursors.push(params.cursor ?? null);
          if (params.cursor === "2:1") {
            send({
              threadId: thread.id,
              workspace: "/workspace",
              changes: [],
              files: [
                {
                  path: "pkg/sub/rel.go",
                  absolutePath: "/workspace/pkg/sub/rel.go",
                  changeIds: ["c2"],
                  movedFrom: null,
                  status: "M",
                  unifiedDiff: "@@ -1,2 +1,2 @@\n rel 1\n-rel old\n+rel 2\n",
                  additions: 1,
                  deletions: 1,
                  isBinary: false,
                  coverageNotes: [],
                  scope: "workspace",
                },
              ],
              filePaths: [],
              fileCount: 2,
              nextCursor: null,
              incomplete: false,
              callers: [],
              totalAdditions: 1,
              totalDeletions: 2,
            });
          } else {
            send({
              threadId: thread.id,
              workspace: "/workspace",
              changes: [],
              files: [
                {
                  path: "src/first.go",
                  absolutePath: "/workspace/src/first.go",
                  changeIds: ["c1"],
                  movedFrom: null,
                  status: "D",
                  unifiedDiff: "@@ -1 +0,0 @@\n-a\n",
                  additions: 0,
                  deletions: 1,
                  isBinary: false,
                  coverageNotes: [],
                  scope: "workspace",
                },
              ],
              filePaths: [
                "/workspace/src/first.go",
                "/workspace/pkg/sub/rel.go",
                `/workspace/${longInspectPath}`,
                `/workspace/${longDeletedPath}`,
              ],
              fileCount: 2,
              nextCursor: "2:1",
              incomplete: false,
              callers: [],
              totalAdditions: 1,
              totalDeletions: 2,
            });
          }
          break;
        }
        default:
          send({ data: [] });
      }
    });
  });

  await page.setViewportSize({ width: 1280, height: 900 });
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await page.getByLabel("Machine name").fill("Targets");
  await page.getByLabel("Connector URL").fill(page.url());
  await page.getByLabel("Access token").fill("a".repeat(64));
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByRole("navigation", { name: "Threads" }).getByRole("link").first().click();
  await page.locator("#composer-text").waitFor();
  await resumed;

  function search(id, targets) {
    const script = `rg needle ${targets.join(" ")}`;
    control.send(JSON.stringify({
      jsonrpc: "2.0",
      method: "item/completed",
      params: {
        threadId: thread.id,
        turnId: "turn-live",
        item: {
          id,
          type: "commandExecution",
          command: script,
          cwd: "/workspace",
          status: "completed",
          exitCode: 0,
          display: {
            script,
            segments: [script],
            stepKinds: ["search"],
            stepSubjects: [`needle ${targets.join(" ")}`],
            stepDetails: [
              {
                type: "search",
                query: "needle",
                targets,
              },
            ],
            effectiveCwd: "/workspace",
          },
        },
      },
    }));
  }

  // Emit a live Search row to verify live parity + mixed file / non-file operands.
  search("cmd-search", ["src/fixtures", "logs.v2", "codex-rs/", "CONTEXT*", "src/first.go"]);

  const activity = page.locator("summary").filter({ hasText: /skill step/ });
  await activity.waitFor();
  if (!/read step/.test(await activity.innerText()))
    throw new Error("Adjacent skill and read calls did not group");
  await activity.click();
  await page.getByText("legacy.go", { exact: true }).first().waitFor();
  async function toolMode(name) {
    await page.getByRole("button", { name: "Display settings" }).click();
    await page.getByRole("combobox", { name: /Tool activity/ }).click();
    await page.getByRole("option", { name, exact: true }).click();
    await page.keyboard.press("Escape");
    await page.getByRole("dialog", { name: "Display settings" }).waitFor({ state: "hidden" });
  }
  await toolMode("Compact");
  const compact = page.locator("summary").filter({ hasText: "2 tool calls" });
  await compact.waitFor();
  await toolMode("Expanded");
  await compact.waitFor({ state: "detached" });

  // 1. Multi-path read renders on separate lines (different vertical offsets).
  const firstReadBtn = page.locator('button[data-command-target="/workspace/src/my file.go"][data-command-range="1:2"]');
  const secondReadBtn = page.locator('button[data-command-target="/workspace/src/two.go"][data-command-range="3:4"]');
  await firstReadBtn.waitFor();
  await secondReadBtn.waitFor();
  const y1 = (await firstReadBtn.boundingBox()).y;
  const y2 = (await secondReadBtn.boundingBox()).y;
  if (!(y2 > y1 + 10)) {
    throw new Error(`expected separate lines for multi-file reads, got y1=${y1} y2=${y2}`);
  }

  const fileSurface = () =>
    page.locator("#activity-details > div:last-child pre").first().evaluate((node) => {
      const style = getComputedStyle(node);
      return {
        tag: node.tagName.toLowerCase(),
        border: style.borderWidth,
        mono: /mono/i.test(style.fontFamily),
        whiteSpace: style.whiteSpace,
      };
    });

  // 2. Selecting range 1:2 and then range 5:6 on the same file highlights each range cleanly.
  await firstReadBtn.click();
  await page.locator("#activity-details mark").waitFor({ timeout: 5000 });
  equal(
    await fileSurface(),
    { tag: "pre", border: "0px", mono: true, whiteSpace: "pre" },
    "file range surface",
  );
  equal(
    (await page.locator("#activity-details mark").innerText()).trim(),
    "line 1\nline 2",
    "range 1:2 mark",
  );
  await page
    .locator('button[data-command-target="/workspace/src/my file.go"][data-command-range="5:6"]')
    .click();
  await page.waitForFunction(
    () =>
      document.querySelector("#activity-details mark")?.getAttribute("aria-label") ===
        "Lines 5–6" &&
      document.querySelector("#activity-details mark")?.innerText?.trim() === "line 5\nline 6",
    undefined,
    { timeout: 5000 },
  );

  // 2b. A deep range scrolls only the details pane, never the page or app shell.
  await page
    .locator('button[data-command-target="/workspace/src/long.go"][data-command-range="280:281"]')
    .click();
  await page.waitForFunction(
    () =>
      document.querySelector("#activity-details mark")?.innerText?.trim() ===
      "long 280\nlong 281",
    undefined,
    { timeout: 5000 },
  );
  await page.evaluate(
    () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))),
  );
  const deepScroll = await page.evaluate(() => {
    const details = document.querySelector("#activity-details");
    const pane = details.lastElementChild;
    const mark = details.querySelector("mark");
    const shifted = [];
    for (let node = details; node; node = node.parentElement) {
      if (node.scrollTop || node.scrollLeft) shifted.push(node.id || node.tagName);
    }
    const paneBox = pane.getBoundingClientRect();
    const markBox = mark.getBoundingClientRect();
    return {
      shifted,
      document: document.documentElement.scrollHeight - innerHeight,
      window: [window.scrollX, window.scrollY],
      paneScrolled: pane.scrollTop > 0,
      markVisible: markBox.top >= paneBox.top && markBox.bottom <= paneBox.bottom,
    };
  });
  equal(
    deepScroll,
    { shifted: [], document: 0, window: [0, 0], paneScrolled: true, markVisible: true },
    "deep range scroll",
  );

  // 3. Clicking the file pill without a range opens the file without a line jump (<mark>).
  await page
    .locator('button[data-command-target="/workspace/src/my file.go"]:not([data-command-range])')
    .click();
  await page.waitForFunction(
    () =>
      document.querySelector("#activity-details")?.textContent?.includes("line 1") &&
      !document.querySelector("#activity-details mark"),
    undefined,
    { timeout: 5000 },
  );

  equal(
    await fileSurface(),
    { tag: "pre", border: "0px", mono: true, whiteSpace: "pre" },
    "whole file surface",
  );

  // 4. Relative path under different effectiveCwd resolves against /workspace/pkg/sub.
  const relBtn = page.locator(
    'button[data-command-target="/workspace/pkg/sub/rel.go"][data-command-range="2:3"]',
  );
  await relBtn.click();
  await page.waitForFunction(
    () =>
      document.querySelector("#activity-details mark")?.getAttribute("aria-label") ===
        "Lines 2–3" &&
      document.querySelector("#activity-details mark")?.innerText?.trim() === "rel 2\nrel 3",
    undefined,
    { timeout: 5000 },
  );
  if (!fileRequests.includes("/workspace/pkg/sub/rel.go")) {
    throw new Error(
      `expected /api/resources/file for /workspace/pkg/sub/rel.go, got ${JSON.stringify(fileRequests)}`,
    );
  }

  // 5. Search row has distinct accent query, clickable file target, and non-file operands as text.
  const searchTarget = page.locator(
    'button[data-command-target="/workspace/src/fixtures"]:not([data-command-range])',
  );
  await searchTarget.waitFor({ timeout: 5000 });
  equal(
    await page
      .locator(
        'button[data-command-target*="logs.v2"], button[data-command-target*="codex-rs"], button[data-command-target*="CONTEXT"], button[data-command-target*="commit"]',
      )
      .count(),
    0,
    "non-file operands must not render as buttons",
  );
  await searchTarget.click();
  await page.waitForFunction(
    () =>
      document.querySelector("#activity-details")?.textContent?.includes("extensionless file") &&
      !document.querySelector("#activity-details mark"),
    undefined,
    { timeout: 5000 },
  );
  equal(
    await fileSurface(),
    { tag: "pre", border: "0px", mono: true, whiteSpace: "pre" },
    "plain text file surface",
  );

  // Deleted files still have a Saved Diff action but no workspace preview.
  await page.locator('button[data-command-diff="/workspace/src/first.go"]').waitFor();
  equal(
    await page.locator('button[data-command-target="/workspace/src/first.go"]').count(),
    0,
    "a deleted file cannot open a workspace preview",
  );

  files["/workspace/src/first.go"] = "recreated file\n";
  search("cmd-search-again", ["src/first.go"]);
  await page.locator('button[data-command-target="/workspace/src/first.go"]').first().waitFor();

  // 6. Separate Saved Diff action finds and focuses pkg/sub/rel.go beyond page 1.
  const diffBtn = page.locator('button[data-command-diff="/workspace/pkg/sub/rel.go"]');
  await diffBtn.waitFor();
  await diffBtn.click();
  await page.locator('li[data-file="/workspace/pkg/sub/rel.go"] [data-file-header] button[aria-expanded="true"]').waitFor();
  if (!changesCursors.includes("2:1")) {
    throw new Error(`expected DiffPanel to page to cursor 2:1, got ${JSON.stringify(changesCursors)}`);
  }

  // 6b. Long Inspect/read paths keep their Saved Diff button on the same line by eliding the path.
  control.send(
    JSON.stringify({
      jsonrpc: "2.0",
      method: "item/completed",
      params: {
        threadId: thread.id,
        turnId: "turn-live",
        item: {
          id: "cmd-inspect-long",
          type: "commandExecution",
          command: `inspect_file ${longInspectPath} ${longDeletedPath}`,
          cwd: "/workspace",
          status: "completed",
          exitCode: 0,
          durationMs: 73,
          aggregatedOutput: Array.from({ length: 228 }, (_, i) => `${i + 1} symbol_${i + 1}`).join(
            "\n",
          ),
          display: {
            script: `inspect_file ${longInspectPath} ${longDeletedPath}`,
            segments: [`inspect_file ${longInspectPath} ${longDeletedPath}`],
            stepKinds: ["inspect"],
            stepSubjects: [`${longInspectPath} ${longDeletedPath}`],
            stepDetails: [
              {
                type: "reads",
                targets: [
                  { path: longInspectPath, ranges: [] },
                  { path: longDeletedPath, ranges: [] },
                ],
              },
            ],
            effectiveCwd: "/workspace",
          },
        },
      },
    }),
  );
  const longInspectTarget = page.locator(
    `button[data-command-target="/workspace/${longInspectPath}"]`,
  );
  const longInspectDiff = page.locator(
    `button[data-command-diff="/workspace/${longInspectPath}"]`,
  );
  const longDeletedDiff = page.locator(
    `button[data-command-diff="/workspace/${longDeletedPath}"]`,
  );
  await longInspectTarget.waitFor({ timeout: 5000 });
  await longInspectDiff.waitFor({ timeout: 5000 });
  await longDeletedDiff.waitFor({ timeout: 5000 });
  const assertSameLine = async (targetLoc, diffLoc, label) => {
    const [tBox, dBox] = await Promise.all([targetLoc.boundingBox(), diffLoc.boundingBox()]);
    if (!tBox || !dBox) throw new Error(`${label}: missing bounding box`);
    const tMid = tBox.y + tBox.height / 2;
    const dMid = dBox.y + dBox.height / 2;
    if (Math.abs(tMid - dMid) > 6 || dBox.x < tBox.x + tBox.width - 1) {
      throw new Error(
        `${label}: Diff button wrapped or overlapped target (target=${JSON.stringify(tBox)} diff=${JSON.stringify(dBox)})`,
      );
    }
  };
  await assertSameLine(longInspectTarget, longInspectDiff, "long addressable inspect row");
  const longDeletedPathEl = longDeletedDiff.locator("xpath=preceding-sibling::span[1]");
  await assertSameLine(longDeletedPathEl, longDeletedDiff, "long non-addressable inspect row");

  // 7. Verify dark theme and narrow mobile viewport have no horizontal overflow.
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  await page.setViewportSize({ width: 390, height: 844 });
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth > document.documentElement.clientWidth + 1,
  );
  equal(overflow, false, "mobile horizontal overflow");
  return "ok";
}
