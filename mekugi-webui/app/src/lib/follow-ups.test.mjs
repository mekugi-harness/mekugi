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
} = await import("./acp-projection.ts");

const frame =
  "<follow_up_actions>\n<action>Deploy to staging</action>\n<action>Review logs &amp; metrics</action>\n</follow_up_actions>";
const gemini =
  '<ElicitationsGroup message="What happened?"> <Elicitation label="Freezes in every slot" query="It freezes in A2 &amp; B2. What now?"/> <Elicitation query="Run again" label="Run again"/> </ElicitationsGroup>';

test("streaming only revisits a tag-sized overlap across ordinary deltas", () => {
  for (const trailer of [frame, gemini]) {
    const isGemini = trailer === gemini;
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

test("Gemini keeps separate prompts and labels and never interprets Mekugi markup", () => {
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
    "Done\n" + frame,
    gemini.replace("query=", "label="),
    gemini.replace("label=", "extra="),
    gemini.replace("Run again", ""),
    gemini + " more",
  ]) {
    assert.deepEqual(replyContent(text, "gemini"), { text });
  }
});

const project = (items, status = "completed") => buildFeed([{ id: "t", status, items }]).entries[1];

test("only the last eligible assistant reply in a completed turn projects actions", () => {
  const item = { type: "agentMessage", id: "a", text: "Done\n" + frame };
  assert.equal(project([item]).text, "Done");
  for (const entry of [
    project([item], "interrupted"),
    project([item], "failed"),
    project([item], "inProgress"),
    project([{ ...item, phase: "partial_answer" }]),
    project([{ ...item, phase: "commentary" }]),
    project([{ ...item, delivery: "async" }]),
    project([item, { ...item, id: "b", text: "New reply" }]),
  ])
    assert.equal(entry.followUps, undefined);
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
  const text = "Answer\n" + gemini;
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
  const projectAcp = (agent = "gemini") =>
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
  assert.equal(projectAcp("agy").at(-1).text, text);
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
  for (const [agent, trailer] of [
    ["agy", frame],
    ["gemini", gemini],
  ]) {
    const reply = assistant(createAcpProjectionState(), "Checked.\n" + trailer);
    const tool = applyAcpSessionUpdate(reply, {
      sessionUpdate: "tool_call",
      toolCallId: "verify",
      title: "git log",
      status: "completed",
    });
    for (const state of [tool, finalizeAcpStreaming(assistant(tool, "Verified."))]) {
      const [first] = projectActions(state, agent);
      assert.equal(first.text, "Checked.");
      assert.equal(first.followUps, undefined);
    }
    assert.equal(projectActions(tool, "acp")[0].text, "Checked.\n" + trailer);
  }
});

test("AGY validates the whole reply before splitting out figures and reuses settled actions", () => {
  const prose = "Latency increased.\n[Figure: Latency](mekugi:figure/fig_abc-1234)\n";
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
  assert.equal(
    projectActions(next, "gemini").find((entry) => entry.followUps),
    undefined,
  );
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
