import { describe, expect, test } from "bun:test";
import { ConversationGoneError } from "./gemini-web";
import {
  NativeGeminiRunner,
  buildRolloverPrompt,
  type ExternalRunnerEvent,
  type GeminiRunnerTransport,
} from "./native-runner";

describe("NativeGeminiRunner (ADR-0005)", () => {
  test("buildRolloverPrompt prepends instructions and deduplicated preload sources", () => {
    const prompt = buildRolloverPrompt("Implement feature X", {
      instructions: "Always run tests in SBX.",
      previousPreloadSource: "handoff-summary-1",
      sources: ["handoff-summary-1", "extra-context-2"],
    });
    expect(prompt).toContain("<preloaded_instructions>\nAlways run tests in SBX.\n</preloaded_instructions>");
    expect(prompt).toContain("<preloaded_context>\nhandoff-summary-1\n\nextra-context-2\n</preloaded_context>");
    expect(prompt.endsWith("Implement feature X")).toBe(true);
  });

  test("turn/start binds remote session, streams deltas, and emits native ThreadItems", async () => {
    const events: ExternalRunnerEvent[] = [];
    let capturedPrompt = "";
    const transport: GeminiRunnerTransport = {
      async streamTurn({ prompt, onChunk }) {
        capturedPrompt = prompt;
        onChunk({ kind: "bound", cid: "c_123", rid: "r_1", rcid: "rc_1", accountId: "acct-1" });
        onChunk({ kind: "thought", text: "planning..." });
        onChunk({ kind: "text", text: "Hello " });
        onChunk({ kind: "text", text: "world" });
        onChunk({
          kind: "item",
          item: {
            type: "commandExecution",
            id: "cmd-1",
            command: "git status",
            status: "completed",
          },
        });
        return { stopReason: "end_turn" };
      },
      async deleteConversation() {},
    };

    const runner = new NativeGeminiRunner(transport, (ev) => events.push(ev));
    await runner.handleRequest({
      method: "turn/start",
      id: 1,
      threadId: "t-1",
      turnId: "turn-1",
      prompt: "Check status",
      cwd: "/tmp",
      preload: {
        instructions: "Stay concise",
        previousPreloadSource: "prev-handoff",
      },
    });

    expect(capturedPrompt).toContain("Stay concise");
    expect(capturedPrompt).toContain("prev-handoff");
    expect(events.some((e) => e.event === "session/bound" && e.remoteSessionId === "c_123")).toBe(true);
    expect(events.some((e) => e.event === "item/delta" && e.kind === "reasoning" && e.delta === "planning...")).toBe(true);
    expect(events.some((e) => e.event === "item/completed" && e.item.type === "commandExecution")).toBe(true);
    expect(events.some((e) => e.event === "item/completed" && e.item.type === "agentMessage" && e.item.text === "Hello world")).toBe(true);
    expect(events.at(-1)).toEqual({
      event: "turn/completed",
      id: 1,
      threadId: "t-1",
      turnId: "turn-1",
      stopReason: "end_turn",
    });
  });

  test("session/delete calls deleteConversation and treats ConversationGoneError as ok", async () => {
    const deleted: string[] = [];
    const events: ExternalRunnerEvent[] = [];
    const transport: GeminiRunnerTransport = {
      async streamTurn() {
        return {};
      },
      async deleteConversation(cid) {
        deleted.push(cid);
        if (cid === "c_gone") {
          throw new ConversationGoneError("already deleted");
        }
      },
    };

    const runner = new NativeGeminiRunner(transport, (ev) => events.push(ev));
    await runner.handleRequest({
      method: "session/delete",
      id: 2,
      threadId: "t-1",
      remoteSessionId: "c_old",
    });
    await runner.handleRequest({
      method: "session/delete",
      id: 3,
      threadId: "t-1",
      remoteSessionId: "c_gone",
    });

    expect(deleted).toEqual(["c_old", "c_gone"]);
    expect(events).toEqual([
      { event: "rpc/ok", id: 2 },
      { event: "rpc/ok", id: 3 },
    ]);
  });

  test("forwards media attachments on turn/start and skips preload on follow-up turns", async () => {
    const seenPrompts: string[] = [];
    const seenAttachments: Array<Array<{ name: string; mimeType: string; dataBase64: string }>> = [];
    const events: ExternalRunnerEvent[] = [];

    const transport: GeminiRunnerTransport = {
      async streamTurn({ prompt, attachments, onChunk }) {
        seenPrompts.push(prompt);
        seenAttachments.push(attachments ?? []);
        onChunk({ kind: "bound", cid: "c_att_1", rid: "r_att_1", rcid: "rc_att_1" });
        onChunk({ kind: "text", text: "ok" });
        return { stopReason: "end_turn" };
      },
      async deleteConversation() {},
    };

    const runner = new NativeGeminiRunner(transport, (ev) => events.push(ev));

    // First turn (no remoteSessionId): preload injected + media attachment forwarded.
    await runner.handleRequest({
      method: "turn/start",
      id: 10,
      threadId: "t-att",
      turnId: "turn-1",
      prompt: "describe this image",
      cwd: "/tmp",
      preload: {
        instructions: "### /tmp/AGENTS.md\n\nStanding rule\n\n## Skills\n- my-skill",
      },
      attachments: [
        { name: "shot.png", mimeType: "image/png", dataBase64: "iVBORw0KGgo=" },
      ],
    });

    // Follow-up turn (remoteSessionId bound): preload must NOT be duplicated.
    await runner.handleRequest({
      method: "turn/start",
      id: 11,
      threadId: "t-att",
      turnId: "turn-2",
      prompt: "follow up question",
      cwd: "/tmp",
      remoteSessionId: "c_att_1",
      remoteResponseId: "r_att_1",
      remoteChoiceId: "rc_att_1",
      preload: {
        instructions: "### /tmp/AGENTS.md\n\nStanding rule",
      },
    });

    expect(seenPrompts[0]).toContain("<preloaded_instructions>");
    expect(seenPrompts[0]).toContain("## Skills");
    expect(seenPrompts[0]).toContain("describe this image");
    expect(seenAttachments[0]).toEqual([
      { name: "shot.png", mimeType: "image/png", dataBase64: "iVBORw0KGgo=" },
    ]);
    expect(seenPrompts[1]).toBe("follow up question");
    expect(seenPrompts[1]).not.toContain("<preloaded_instructions>");
  });

  test("dictation/open, send, and close stream transcript events and stop cleanly", async () => {
    const events: ExternalRunnerEvent[] = [];
    const sent: Array<{ audio: string[]; stop: boolean }> = [];
    let closed = false;
    let releaseDone!: () => void;
    const waitDone = new Promise<void>((resolve) => {
      releaseDone = resolve;
    });

    const transport: GeminiRunnerTransport = {
      async streamTurn() {
        return { stopReason: "end_turn" };
      },
      async deleteConversation() {},
      async openDictation() {
        return {
          async open() {},
          async send(audio, stop) {
            sent.push({ audio, stop });
            if (stop) releaseDone();
          },
          close() {
            closed = true;
          },
          events: (async function* () {
            yield { text: "hello" };
            await waitDone;
            return { text: "hello world", done: true };
          })(),
        };
      },
    };

    const runner = new NativeGeminiRunner(transport, (ev) => events.push(ev));
    await runner.handleRequest({
      method: "dictation/open",
      id: 20,
      sessionId: "dict-1",
    });
    await runner.handleRequest({
      method: "dictation/send",
      id: 21,
      sessionId: "dict-1",
      audio: ["AAAA"],
      stop: false,
    });
    await runner.handleRequest({
      method: "dictation/send",
      id: 22,
      sessionId: "dict-1",
      audio: [],
      stop: true,
    });
    await new Promise((r) => setTimeout(r, 10));
    await runner.handleRequest({
      method: "dictation/close",
      id: 23,
      sessionId: "dict-1",
    });

    expect(sent).toEqual([
      { audio: ["AAAA"], stop: false },
      { audio: [], stop: true },
    ]);
    expect(closed).toBe(true);
    expect(events).toContainEqual({
      event: "dictation/event",
      sessionId: "dict-1",
      ready: true,
    });
    expect(events).toContainEqual({
      event: "dictation/event",
      sessionId: "dict-1",
      text: "hello",
    });
    expect(events).toContainEqual({
      event: "dictation/event",
      sessionId: "dict-1",
      text: "hello world",
      done: true,
    });
  });

});
