// Opt-in: sends a real first turn, including the connector's instruction files.
import { readFile } from "node:fs/promises";
import { crc32, deflateSync } from "node:zlib";
import {
  AcpConnector,
  type AcpAgentCatalog,
  type AcpPromptResult,
  type AcpSessionNewResult,
  type AcpSessionSnapshotResult,
} from "../mekugi-webui/app/src/lib/acp-transport";
import { acpCatalogToModels } from "../mekugi-webui/app/src/lib/acp-catalog";
import { TransportError } from "../mekugi-webui/app/src/lib/transport";

const [flag, endpoint, tokenFile, account, variant, ...extra] = process.argv.slice(2);
if (
  flag !== "--live" ||
  !endpoint ||
  !tokenFile ||
  !account?.trim() ||
  (variant !== undefined && variant !== "--images") ||
  extra.length
) {
  console.error(
    "Usage: bun scripts/test-gemini-neon.ts --live URL TOKEN_FILE ACCOUNT_EMAIL [--images]",
  );
  process.exit(2);
}

// Synthetic solid colors only; no local images or metadata.
function solidPng(rgb: number[]) {
  const u32 = (value: number) => {
    const b = Buffer.alloc(4);
    b.writeUInt32BE(value);
    return b;
  };
  const chunk = (tag: string, data: Buffer) => {
    const body = Buffer.concat([Buffer.from(tag), data]);
    return Buffer.concat([u32(data.length), body, u32(crc32(body))]);
  };
  const header = Buffer.concat([u32(100), u32(100), Buffer.from([8, 2, 0, 0, 0])]);
  const row = Buffer.concat([Buffer.from([0]), Buffer.alloc(300, Buffer.from(rgb))]);
  return Buffer.concat([
    Buffer.from("89504e470d0a1a0a", "hex"),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(Buffer.concat(Array(100).fill(row)))),
    chunk("IEND", Buffer.alloc(0)),
  ]).toString("base64");
}

const agentId = "gemini";
const accountId = account.trim().toLowerCase();
const cwd = process.cwd();
const withImages = variant === "--images";
const prompt = withImages
  ? "What are the solid colors of the two attached images, first then second? Reply with only the two lowercase English color names separated by one space. Do not use tools."
  : "Reply with just: OK";
const expected = withImages ? "blue green" : "OK";
const connector = new AcpConnector(endpoint, await readFile(tokenFile, "utf8"));
const started = performance.now();
const elapsed = () => ((performance.now() - started) / 1000).toFixed(1) + "s";
const hasContext = (value: unknown) =>
  JSON.stringify(value).includes("<mekugi-session-context>");

function accountMatches({ configOptions }: AcpAgentCatalog) {
  return (
    configOptions?.find((option) => option.id === "account")?.currentValue ===
    accountId
  );
}

let stage = "create draft";
try {
  const draft = await connector.request<AcpSessionNewResult>("session/new", {
    agentId,
    accountId,
    cwd,
    mcpServers: [],
  });
  const { sessionId } = draft;
  const target = { agentId, sessionId };
  stage = "verify fresh draft and selected account";
  if (!sessionId.startsWith("gemini-draft:") || !accountMatches(draft)) {
    throw new Error(stage);
  }
  stage = "select Neon";
  const { models, modelConfigId } = acpCatalogToModels(draft);
  const neon = models.find((model) => model.displayName === "Neon");
  if (!neon || !modelConfigId) throw new Error(stage);
  const config = await connector.request<AcpAgentCatalog>(
    "session/set_config_option",
    {
      ...target,
      configId: modelConfigId,
      value: neon.id,
    },
  );
  if (
    !accountMatches(config) ||
    acpCatalogToModels(config).currentModel !== neon.id
  ) {
    throw new Error(stage);
  }

  let answer = "";
  let leaked = false;
  let tools = false;
  connector.onNotification(({ method, params }) => {
    if (method !== "session/update" && method !== "bridge/permission/request")
      return;
    if (params.agentId !== agentId || params.sessionId !== sessionId) return;
    leaked ||= hasContext(params);
    if (method === "bridge/permission/request") {
      tools = true;
      void connector
        .request("bridge/permission/respond", {
          requestId: params.requestId,
          outcome: { outcome: "cancelled" },
        })
        .catch(() => connector.close());
      return;
    }
    const { sessionUpdate, content } = params.update;
    tools ||= sessionUpdate === "tool_call";
    if (
      sessionUpdate === "agent_message_chunk" &&
      !Array.isArray(content) &&
      content?.type === "text"
    ) {
      if (!answer && content.text) console.log(elapsed(), "First reply text");
      answer += content.text;
    }
  });

  stage = "send first turn";
  const result = await connector.request<AcpPromptResult>("session/prompt", {
    ...target,
    prompt: [
      { type: "text", text: prompt },
      ...(withImages
        ? [[0, 0, 255], [0, 128, 0]].map((rgb) => ({
            type: "image",
            mimeType: "image/png",
            data: solidPng(rgb),
          }))
        : []),
    ],
  });
  stage = `verify live ${expected} and end_turn without tools or context`;
  if (
    leaked ||
    tools ||
    answer.trim() !== expected ||
    result.stopReason !== "end_turn"
  ) {
    throw new Error(stage);
  }
  console.log(elapsed(), `Neon: ${expected} (end_turn)`);

  stage = "reopen transcript";
  const snapshot = await connector.request<AcpSessionSnapshotResult>(
    "bridge/session/snapshot",
    {
      ...target,
      cwd,
      limit: 40,
    },
  );
  stage = "verify saved account, model and clean transcript";
  const visible = snapshot.items.filter((item) => item.kind !== "thought");
  if (
    leaked ||
    tools ||
    hasContext(snapshot) ||
    snapshot.activeTurn ||
    snapshot.hasEarlier ||
    !accountMatches(snapshot) ||
    acpCatalogToModels(snapshot).currentModel !== neon.id ||
    visible.length !== 2 ||
    visible[0]?.kind !== "user" ||
    visible[0].text !== prompt ||
    (withImages && (visible[0].images?.length !== 2 ||
      !visible[0].images.every((image) => image.data && image.mimeType?.startsWith("image/") && !image.uri))) ||
    visible[1]?.kind !== "assistant" ||
    visible[1].text?.trim() !== expected
  )
    throw new Error(stage);
  console.log(elapsed(), `PASS: reopened Neon with the original prompt and ${expected}`);
} catch (err) {
  // Never print RPC payloads: the first message can contain private instructions.
  const reason =
    err instanceof TransportError
      ? (err.message.match(/Gemini Web rejected|processSession stalled|upload failed/)?.[0] ??
        err.kind)
      : "";
  console.error(elapsed(), "FAIL:", stage, reason);
  process.exitCode = 1;
} finally {
  connector.close();
}
