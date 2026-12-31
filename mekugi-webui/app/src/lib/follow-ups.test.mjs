import assert from "node:assert/strict";
import { test } from "node:test";
import { appendReply, replyContent, streamingProse } from "./follow-ups.ts";

globalThis.location ??= new URL("http://localhost/");
globalThis.addEventListener ??= () => {};
const { buildFeed } = await import("./stream.svelte.ts");
const {
  projectAcpTranscript,
  createAcpProjectionState,
  appendAcpUserMessage,
  applyAcpSessionUpdate,
  finalizeAcpStreaming,
  snapshotItemsToProjectedItems,
} = await import("./acp-projection.ts");

const frame =
  "<follow_up_actions>\n<action>Deploy to staging</action>\n<action>Review logs &amp; metrics</action>\n</follow_up_actions>";
const gemini =
  '<ElicitationsGroup message="What happened?"> <Elicitation label="Freezes in every slot" query="It freezes in A2 &amp; B2. What now?"/> <Elicitation query="Run again" label="Run again"/> </ElicitationsGroup>';

test("streaming only revisits a tag-sized overlap across ordinary deltas", () => {
  for (const [trailer, isGemini] of [
    [frame, false],
    [frame, true],
    [gemini, true],
  ]) {
    let item = { text: "" };
    for (let i = 0; i < 1000; i++) {
      item = appendReply(item, "ordinary text ");
      assert.ok(item.text.length - item.scanFrom <= 20);
    }
    const prose = item.text;
    for (const character of "\n" + trailer) {
      item = appendReply(item, character);
      assert.equal(streamingProse(item.text, isGemini, item.scanFrom).trimEnd(), prose.trimEnd());
    }
    assert.equal(replyContent(item.text, isGemini ? "gemini" : "agy").followUps.actions.length, 2);
  }
});

test("native and AGY actions preserve literal text and prose", () => {
  const actions = ["Deploy to staging", "Review logs & metrics"].map((label) => ({
    label,
    query: label,
  }));
  for (const provider of ["mekugi", "agy"]) {
    assert.deepEqual(replyContent("**Done**\n\n" + frame + " \u00a0\n", provider), {
      text: "**Done**",
      followUps: { actions },
    });
    assert.deepEqual(replyContent(gemini, provider), { text: gemini });
  }
  const encoded =
    "Done\n<follow_up_actions><action>&lt;ref&gt; &#x26; &#39;release&apos;</action></follow_up_actions>";
  assert.equal(replyContent(encoded, "mekugi").followUps.actions[0].query, "<ref> & 'release'");
});

test("Gemini keeps separate prompts and labels and rejects mixed frames", () => {
  assert.deepEqual(replyContent("Compare slots.\n" + gemini, "gemini"), {
    text: "Compare slots.",
    followUps: {
      message: "What happened?",
      actions: [
        { label: "Freezes in every slot", query: "It freezes in A2 & B2. What now?" },
        { label: "Run again", query: "Run again" },
      ],
    },
  });
  for (const text of [
    "Done\n" + frame + "\n" + gemini,
    "Done\n" + gemini + "\n" + frame,
    gemini.replace("query=", "label="),
    gemini.replace("label=", "extra="),
    gemini.replace("Run again", ""),
    gemini + " more",
  ]) {
    assert.deepEqual(replyContent(text, "gemini"), { text });
  }
});

const project = (items, status = "completed") => buildFeed([{ id: "t", status, items }]).entries[1];

test("native Gemini offers ride the same feed through streaming and replay", () => {
  const item = { type: "agentMessage", id: "a", phase: "final_answer", text: "Done\n" + gemini };
  const turn = { id: "t", status: "inProgress", items: [item] };
  const feed = (live) =>
    buildFeed([turn], "chat", new Set(live ? ["a"] : []), [], { modelProvider: "gemini-web" });
  assert.equal(feed(true).entries[1].text, "Done");
  assert.equal(feed(true).latestFollowUp, undefined);
  turn.status = "completed";
  assert.equal(feed(false).latestFollowUp.followUps.actions[1].query, "Run again");
  assert.equal(buildFeed([turn]).entries[1].text, item.text);

  turn.status = "inProgress";
  item.text = "Done\n" + frame;
  assert.equal(feed(true).entries[1].text, "Done");
  assert.equal(feed(true).latestFollowUp, undefined);
  turn.status = "completed";
  const replay = feed(false);
  assert.equal(replay.entries[1].text, "Done");
  assert.deepEqual(replay.latestFollowUp.followUps.actions, [
    { label: "Deploy to staging", query: "Deploy to staging" },
    { label: "Review logs & metrics", query: "Review logs & metrics" },
  ]);
});

test("only the last eligible assistant reply in a completed or interrupted turn projects actions", () => {
  const item = { type: "agentMessage", id: "a", text: "Done\n" + frame };
  assert.equal(project([item]).text, "Done");

  const interrupted = project([item], "interrupted");
  assert.equal(interrupted.text, "Done");
  assert.equal(interrupted.followUps?.actions.length, 2);

  const failed = project([item], "failed");
  assert.equal(failed.text, "Done");
  assert.equal(failed.followUps, undefined);

  for (const entry of [
    project([item], "inProgress"),
    project([{ ...item, phase: "partial_answer" }]),
    project([{ ...item, phase: "commentary" }]),
    project([{ ...item, delivery: "async" }]),
    project([item, { ...item, id: "b", text: "New reply" }]),
  ])
    assert.equal(entry.followUps, undefined);
});

test("manually interrupting a streamed reply turns a valid follow-up trailer into actions", () => {
  const item = { type: "agentMessage", id: "a", text: "Done\n" + frame };
  const turn = { id: "t", status: "inProgress", items: [item] };
  const feed = (live) =>
    buildFeed([turn], "chat", new Set(live ? ["a"] : []), [], { modelProvider: "gemini-web" });
  assert.equal(feed(true).entries[1].text, "Done");
  assert.equal(feed(true).latestFollowUp, undefined);
  turn.status = "interrupted";
  const stopped = feed(false);
  assert.equal(stopped.entries[1].text, "Done");
  assert.deepEqual(stopped.latestFollowUp?.followUps?.actions, [
    { label: "Deploy to staging", query: "Deploy to staging" },
    { label: "Review logs & metrics", query: "Review logs & metrics" },
  ]);
});

test("answering a question in the same turn retires actions without exposing XML", () => {
  const reply = { type: "agentMessage", id: "a", phase: "final_answer", text: "Done\n" + frame };
  const turn = { id: "t", status: "completed", items: [reply] };
  const itemRows = new WeakMap();
  const feed = () => buildFeed([turn], undefined, undefined, [], { itemRows });
  assert.equal(feed().latestFollowUp.followUps.actions.length, 2);
  turn.items.push({ type: "userMessage", id: "u", content: [{ type: "text", text: "Archived" }] });
  for (const status of ["inProgress", "completed"]) {
    turn.status = status;
    const next = feed();
    assert.equal(next.entries[1].text, "Done");
    assert.equal(next.entries[1].followUps, undefined);
    assert.equal(next.latestFollowUp, undefined);
  }
  assert.equal(
    project([{ ...reply, text: "Done\n" + frame + " extra" }, turn.items[1]]).text,
    "Done\n" + frame + " extra",
  );
});

test("ACP projection excludes tools, unfinished output and unrelated agents", () => {
  let state = appendAcpUserMessage(createAcpProjectionState(), "Investigate the crash.");
  const text = "Answer\n" + frame;
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "notice",
    title: "MCP Tool send_message_to_user_async",
    rawOutput: { accepted: true },
    status: "completed",
    rawInput: {
      server: "mekugi-code-mode",
      tool: "send_message_to_user_async",
      args: { message: text },
    },
  });
  const projectAcp = (agent = "agy") =>
    projectAcpTranscript(state, {}, undefined, "chat", undefined, agent).entries;
  assert.equal(projectAcp().at(-1).followUps, undefined);
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text },
  });
  assert.equal(projectAcp().at(-1).text, "Answer");
  assert.equal(projectAcp().at(-1).followUps, undefined);
  state = finalizeAcpStreaming(state);
  assert.equal(projectAcp().at(-1).followUps.actions.length, 2);
  assert.equal(projectAcp("acp").at(-1).text, text);
});

const assistant = (state, text) =>
  applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text },
  });
const projectActions = (state, agent = "agy") =>
  projectAcpTranscript(state, {}, undefined, "chat", undefined, agent).entries;

test("a tool after an ACP reply retires the offer without exposing its frame", () => {
  const reply = assistant(createAcpProjectionState(), "Checked.\n" + frame);
  const tool = applyAcpSessionUpdate(reply, {
    sessionUpdate: "tool_call",
    toolCallId: "verify",
    title: "git log",
    status: "completed",
  });
  for (const state of [tool, finalizeAcpStreaming(assistant(tool, "Verified."))]) {
    const [first] = projectActions(state);
    assert.equal(first.text, "Checked.");
    assert.equal(first.followUps, undefined);
  }
  assert.equal(projectActions(tool, "acp")[0].text, "Checked.\n" + frame);
});

test("AGY validates the whole reply before splitting out figures and reuses settled actions", () => {
  const prose = "Latency increased.\n<MekugiFigure id='fig_abc-1234' label='Figure: Latency' />\n";
  const live = assistant(createAcpProjectionState(), prose + frame);
  assert.ok(projectActions(live).every((entry) => !entry.text?.includes("<follow_up_actions>")));
  const settled = finalizeAcpStreaming(live);
  const entries = projectActions(settled);
  assert.equal(entries[0].text, "Latency increased.");
  assert.equal(entries[1].values[0].verb, "Figure");
  const choices = entries.at(-1).followUps;
  assert.equal(choices.actions[0].query, "Deploy to staging");
  const next = assistant(appendAcpUserMessage(settled, "More."), "Next reply");
  assert.equal(projectActions(next).find((entry) => entry.followUps)?.followUps, choices);
  const duplicate = assistant(createAcpProjectionState(), prose + frame + "\n" + prose + frame);
  assert.equal(projectActions(finalizeAcpStreaming(duplicate)).at(-1).followUps, undefined);
});

const action = (label) => "<action>" + label + "</action>";
const wrap = (children) => "Done\n<follow_up_actions>" + children + "</follow_up_actions>";

test("malformed, embedded or fenced frames are never promoted", () => {
  for (const text of [
    frame,
    "Example: " + frame,
    "Done\n" + frame + "\nmore",
    "Done\n" + frame + "\n" + frame,
    "Example:\n```xml\n" + frame + "\n```\nDone\n" + frame,
    "Example:\n~~~xml\n" + frame,
    "Example:\n```\n" + frame + "\n```",
    wrap(""),
    wrap(action("   ")),
    wrap(action("a").repeat(4)),
    wrap(action("🧪".repeat(81))),
    wrap(action("a\nb")),
    wrap(action("a&#10;b")),
    wrap(action("&bad;")),
    wrap(action("&#x110000;")),
    wrap("<action target='x'>Deploy</action>"),
    wrap(action("<b>Deploy</b>")),
  ])
    assert.deepEqual(replyContent(text, "mekugi"), { text });
  assert.ok(replyContent(wrap(action("🧪".repeat(80))), "mekugi").followUps);
});

test("Codex stop hook block preserves earlier follow-up actions unless replaced or followed by user", () => {
  const reply = {
    type: "agentMessage",
    id: "a1",
    phase: "final_answer",
    text: "Report ready.\n" + frame,
  };
  const blockedHook = {
    id: "hook:stop:1",
    type: "hookRun",
    run: {
      id: "stop:1:/home/yusing/.codex/hooks.json",
      eventName: "stop",
      handlerType: "command",
      executionMode: "sync",
      scope: "turn",
      sourcePath: "/home/yusing/.codex/hooks.json",
      source: "user",
      displayOrder: 0n,
      status: "blocked",
      statusMessage: null,
      command: "central-hook",
      startedAt: 1700000000n,
      completedAt: 1700000001n,
      durationMs: 20n,
      entries: [{ kind: "feedback", text: "Finish Central task line L2 before stopping." }],
    },
  };
  const postHookReply = {
    type: "agentMessage",
    id: "a2",
    phase: "final_answer",
    text: "Central corrected and verified.",
  };

  // Post-hook confirmation without replacement actions keeps earlier options active.
  const preserved = buildFeed([
    { id: "t1", status: "completed", items: [reply, blockedHook, postHookReply] },
  ]);
  assert.equal(preserved.entries[1].text, "Report ready.");
  assert.equal(preserved.entries[1].followUps.actions.length, 2);
  assert.equal(preserved.latestFollowUp.seq, preserved.entries[1].seq);
  assert.equal(preserved.entries[2].kind, "hook");
  assert.equal(preserved.entries[2].outcome, "error");
  assert.equal(preserved.entries[3].followUps, undefined);

  // Live blocked hook in the separate hooks channel preserves actions too.
  const liveHookFeed = buildFeed(
    [{ id: "t1", status: "completed", items: [reply, postHookReply] }],
    undefined,
    undefined,
    [{ key: "stop:1", id: "stop:1", turnId: "t1", afterItemCount: 1, run: blockedHook.run }],
  );
  assert.equal(liveHookFeed.latestFollowUp.text, "Report ready.");
  assert.equal(liveHookFeed.latestFollowUp.followUps.actions.length, 2);

  // Replacement actions on the post-hook reply take over cleanly without duplicates.
  const replacement = {
    ...postHookReply,
    text: "Central corrected.\n<follow_up_actions><action>Ship it</action></follow_up_actions>",
  };
  const replaced = buildFeed([
    { id: "t1", status: "completed", items: [reply, blockedHook, replacement] },
  ]);
  assert.equal(replaced.entries[1].text, "Report ready.");
  assert.equal(replaced.entries[1].followUps, undefined);
  assert.equal(replaced.latestFollowUp.text, "Central corrected.");
  assert.deepEqual(replaced.latestFollowUp.followUps.actions, [
    { label: "Ship it", query: "Ship it" },
  ]);
});

test("ACP hook block renders like Codex and never supersedes follow-up actions", () => {
  let state = appendAcpUserMessage(createAcpProjectionState(), "Check the workspace.");
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    messageId: "step-72",
    content: { type: "text", text: "Proposal ready.\n" + frame },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "hook",
    itemId: "hook-step-73",
    hook: {
      event: "stop",
      status: "blocked",
      text: "Notice: 'main' has landed 2 new commits.",
      observedAt: 1798538172000,
    },
  });

  // 1. Directly trailing hook block: renders like Codex hook and keeps follow-up active.
  const afterHook = projectAcpTranscript(
    finalizeAcpStreaming(state),
    {},
    undefined,
    "chat",
    undefined,
    "agy",
  );
  assert.equal(afterHook.entries[1].text, "Proposal ready.");
  assert.equal(afterHook.entries[1].followUps.actions.length, 2);
  assert.equal(afterHook.latestFollowUp.seq, afterHook.entries[1].seq);
  const hookEntry = afterHook.entries[2];
  assert.equal(hookEntry.kind, "hook");
  assert.equal(hookEntry.outcome, "error");
  assert.equal(hookEntry.values[0].kind, "hook");
  assert.equal(hookEntry.values[0].hook.event, "stop");
  assert.equal(hookEntry.values[0].hook.status, "blocked");
  assert.equal(hookEntry.values[0].hook.blocked, true);
  assert.deepEqual(hookEntry.values[0].tail, ["Notice: 'main' has landed 2 new commits."]);

  // 2. Post-hook tool + brief reply without actions still preserves pre-hook options.
  let continued = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "verify-main",
    title: "git log -n 2",
    kind: "execute",
    status: "completed",
  });
  continued = applyAcpSessionUpdate(continued, {
    sessionUpdate: "agent_message_chunk",
    messageId: "step-74",
    content: { type: "text", text: "No local conflicts." },
  });
  const preserved = projectAcpTranscript(
    finalizeAcpStreaming(continued),
    {},
    undefined,
    "chat",
    undefined,
    "agy",
  );
  assert.equal(preserved.entries[1].text, "Proposal ready.");
  assert.equal(preserved.entries[1].followUps.actions.length, 2);
  assert.equal(preserved.latestFollowUp.seq, preserved.entries[1].seq);

  // 3. Post-hook reply with replacement actions supersedes the earlier offer without raw XML.
  let replacedState = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    messageId: "step-74",
    content: {
      type: "text",
      text: "Checked main.\n<follow_up_actions><action>Proceed now</action></follow_up_actions>",
    },
  });
  const replaced = projectAcpTranscript(
    finalizeAcpStreaming(replacedState),
    {},
    undefined,
    "chat",
    undefined,
    "agy",
  );
  assert.equal(replaced.entries[1].text, "Proposal ready.");
  assert.equal(replaced.entries[1].followUps, undefined);
  assert.equal(replaced.latestFollowUp.text, "Checked main.");
  assert.deepEqual(replaced.latestFollowUp.followUps.actions, [
    { label: "Proceed now", query: "Proceed now" },
  ]);

  // 4. Snapshot hydration projects hook items identically and a later user turn clears latestFollowUp.
  const hydrated = {
    ...createAcpProjectionState(),
    items: snapshotItemsToProjectedItems([
      { kind: "user", id: "u-0", text: "Check" },
      { kind: "assistant", id: "a-1", text: "Done.\n" + frame },
      {
        kind: "hook",
        id: "hook-step-73",
        hook: { event: "stop", status: "blocked", text: "Notice: 'main' updated." },
      },
    ]),
  };
  const fromSnap = projectAcpTranscript(hydrated, {}, undefined, "chat", undefined, "agy");
  assert.equal(fromSnap.entries[2].kind, "hook");
  assert.equal(fromSnap.latestFollowUp.seq, fromSnap.entries[1].seq);
  const afterUser = projectAcpTranscript(
    appendAcpUserMessage(hydrated, "Deploy to staging"),
    {},
    undefined,
    "chat",
    undefined,
    "agy",
  );
  assert.equal(afterUser.latestFollowUp, undefined);
});

test("distinct ACP messageIds do not concatenate into a double-frame reply", () => {
  let state = applyAcpSessionUpdate(createAcpProjectionState(), {
    sessionUpdate: "agent_message_chunk",
    messageId: "step-72",
    content: { type: "text", text: "First.\n" + frame },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    messageId: "step-74",
    content: {
      type: "text",
      text: "Second.\n<follow_up_actions><action>Continue</action></follow_up_actions>",
    },
  });
  const projected = projectAcpTranscript(
    finalizeAcpStreaming(state),
    {},
    undefined,
    "chat",
    undefined,
    "agy",
  );
  assert.equal(projected.entries.length, 2);
  assert.equal(projected.entries[0].text, "First.");
  assert.equal(projected.entries[0].followUps, undefined);
  assert.equal(projected.entries[1].text, "Second.");
  assert.equal(projected.latestFollowUp.seq, projected.entries[1].seq);
});
