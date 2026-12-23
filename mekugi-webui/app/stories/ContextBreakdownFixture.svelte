<script lang="ts">
  import ContextBreakdown, { type ThreadContextReadResponse } from "../src/lib/ContextBreakdown.svelte";
  import { Machine } from "../src/lib/hub.svelte";
  import { TransportError } from "../src/lib/transport";
  import Dialog from "../src/lib/ui/Dialog.svelte";

  let {
    state = "active",
  }: { state?: "active" | "estimated" | "near-compact" | "error" } = $props();

  const FIXTURES: Record<Exclude<typeof state, "error">, ThreadContextReadResponse> = {
    active: {
      threadId: "thr-demo",
      model: "gpt-5.4",
      reasoningEffort: "high",
      usedTokens: 132_500,
      contextWindow: 512_000,
      autoCompactLimit: 486_700,
      usageNoticePercent: 50,
      estimated: false,
      categories: [
        { id: "systemInstructions", label: "System prompt & instructions", tokens: 8_200 },
        { id: "systemTools", label: "System tools", tokens: 11_300 },
        { id: "mcpTools", label: "MCP tools", tokens: 1_400 },
        { id: "skills", label: "Loaded skills", tokens: 1_100 },
        { id: "userMessages", label: "User messages", tokens: 6_400 },
        { id: "agentResponses", label: "Agent responses", tokens: 51_400 },
        { id: "toolActivity", label: "Tool calls & outputs", tokens: 50_500 },
        { id: "runtimeNotices", label: "Notices & subagents", tokens: 2_200 },
        { id: "freeSpace", label: "Free space", tokens: 379_500 },
      ],
      skills: [
        { name: "rust-review", path: "~/.agents/skills/rust-review/SKILL.md", tokens: 680 },
        { name: "kantei", path: "~/.agents/skills/kantei/SKILL.md", tokens: 420 },
      ],
      mcpServers: [
        { name: "plane", tokens: 920 },
        { name: "github", tokens: 480 },
      ],
      sources: [
        { name: "architecture.png", tokens: 1_850 },
      ],
    },
    estimated: {
      threadId: "thr-new",
      model: "claude-opus-4-6",
      reasoningEffort: "medium",
      usedTokens: 12_400,
      contextWindow: 200_000,
      autoCompactLimit: 180_000,
      usageNoticePercent: 50,
      estimated: true,
      categories: [
        { id: "systemInstructions", label: "System prompt & instructions", tokens: 5_200 },
        { id: "systemTools", label: "System tools", tokens: 7_200 },
        { id: "freeSpace", label: "Free space", tokens: 187_600 },
      ],
      skills: [],
      mcpServers: [],
      sources: [],
    },
    "near-compact": {
      threadId: "thr-hot",
      model: "gpt-5.4",
      reasoningEffort: "xhigh",
      usedTokens: 176_000,
      contextWindow: 200_000,
      autoCompactLimit: 180_000,
      usageNoticePercent: 50,
      estimated: false,
      categories: [
        { id: "systemInstructions", label: "System prompt & instructions", tokens: 8_000 },
        { id: "systemTools", label: "System tools", tokens: 12_000 },
        { id: "skills", label: "Loaded skills", tokens: 6_000 },
        { id: "userMessages", label: "User messages", tokens: 24_000 },
        { id: "agentResponses", label: "Agent responses", tokens: 52_000 },
        { id: "toolActivity", label: "Tool calls & outputs", tokens: 68_000 },
        { id: "runtimeNotices", label: "Notices & subagents", tokens: 6_000 },
        { id: "freeSpace", label: "Free space", tokens: 24_000 },
      ],
      skills: [
        { name: "perf-audit", path: "~/.agents/skills/perf-audit/SKILL.md", tokens: 6_000 },
      ],
      mcpServers: [],
      sources: [],
    },
  };

  const machine = new Machine("Studio laptop", "https://studio.example.invalid", "fixture", "context");
  const request: typeof machine.request = async <T>(
    method: Parameters<typeof machine.request>[0],
  ) => {
    if (method === "thread/context/read") {
      if (state === "error") throw new TransportError("Context breakdown unavailable for unloaded thread.", "refused");
      return FIXTURES[state] as T;
    }
    throw new Error("Unexpected method: " + method);
  };
  machine.request = request;
</script>

<div class="min-h-screen bg-ground p-6">
  <Dialog wide title="Context usage" onclose={() => {}}>
    <ContextBreakdown {machine} thread="thr-demo" onclose={() => {}} />
  </Dialog>
</div>
