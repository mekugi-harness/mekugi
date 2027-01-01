import { once } from "node:events";
import { createInterface } from "node:readline";
import { accountClient, catalog, cookieStore, ensureDevboxPermissions, syncAccounts, type SyncOptions } from "./accounts";
import { record } from "./gemini-speech";
import { GeminiUpstreamError } from "./gemini-web";
import { stream, type StreamRequest } from "./transport";

type Request =
  | { op: "sync"; params: SyncOptions }
  | { op: "speech"; accountId: string }
  | { op: "catalog"; accountId?: string | null }
  | { op: "delete"; accountId: string; cursor: string }
  | StreamRequest;

function send(result: unknown) {
  process.stdout.write(JSON.stringify({ result }) + "\n");
}

async function run() {
  const abort = new AbortController();
  const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
  lines.once("close", () => abort.abort());
  const store = cookieStore();
  try {
    const [line] = await once(lines, "line");
    const req = JSON.parse(line) as Request;
    switch (req.op) {
      case "sync":
        return send(await syncAccounts(store, req.params));
      case "catalog":
        return send(await catalog(store, req.accountId));
      case "delete": {
        const client = await accountClient(store, req.accountId);
        await client.deleteConversation(JSON.parse(req.cursor).cid);
        return send({});
      }
      case "speech": {
        const client = await accountClient(store, req.accountId);
        return await record(client, lines, send, abort.signal);
      }
      case "stream": {
        let accepted = false;
        let toolActive = false;
        const toolListeners = new Set<(active: boolean) => void>();
        let choose: ((value: number | null) => void) | undefined;
        lines.once("close", () => choose?.(null));
        lines.on("line", (line) => {
          const event = JSON.parse(line);
          if (typeof event.tool === "boolean") {
            if (event.tool) accepted = true;
            toolActive = event.tool;
            for (const listener of toolListeners) listener(event.tool);
          }
          if ("choice" in event) {
            choose?.(event.choice);
            choose = undefined;
          }
        });
        const client = await accountClient(store, req.accountId);
        await ensureDevboxPermissions(client, abort.signal).catch(() => 0);
        return await stream(client, req, abort.signal, send, (question) => {
          abort.signal.throwIfAborted();
          return new Promise((resolve) => {
            choose = resolve;
            send(question);
          });
        }, () => accepted, {
          isActive: () => toolActive,
          subscribe: (listener) => {
            toolListeners.add(listener);
            return () => toolListeners.delete(listener);
          },
        });
      }
      default: throw new Error("Unknown Gemini operation.");
    }
  } finally {
    lines.close();
    process.stdin.pause();
  }
}

if (import.meta.main) {
  try {
    await run();
  } catch (error) {
    process.stdout.write(JSON.stringify({
      error: error instanceof Error ? error.message : "Gemini Web failed.",
      ...(error instanceof GeminiUpstreamError ? { retryable: true } : {}),
    }) + "\n");
  }
}
