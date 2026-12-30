import { createInterface } from "node:readline";

const send = (message) => console.log(JSON.stringify({ jsonrpc: "2.0", ...message }));
const sessionId = "source";
for await (const raw of createInterface({ input: process.stdin })) {
  const { id, method } = JSON.parse(raw);
  if (id === undefined) continue;
  if (method === "initialize") {
    send({ id, result: { protocolVersion: 1, agentCapabilities: { loadSession: true }, authMethods: [] } });
  } else if (method === "session/list") {
    send({ id, result: { sessions: [{ sessionId, title: "Proposal" }] } });
  } else {
    if (method === "session/load") {
      const text = [
        "[Source](file://" + process.argv[3] + "/manifest.webmanifest#L3)",
        "`manifest.webmanifest:4`",
        "![Proposal](" + process.argv[2] + ")",
        "![Workspace](icon-64.png)",
        "![Replay](" + process.argv[2].replace("btw-proposal.png", "demo.webm") + ")",
        "![Missing](missing.png)",
        "![Remote](https://example.invalid/image.png)",
      ].join("\n\n");
      send({ method: "session/update", params: { sessionId, update: {
        sessionUpdate: "agent_message_chunk", content: { type: "text", text },
      } } });
    }
    send({ id, result: {} });
  }
}
