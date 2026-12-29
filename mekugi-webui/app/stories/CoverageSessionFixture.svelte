<script lang="ts">
  import { Machine } from "../src/lib/hub.svelte";
  import type { Agent, Session } from "../src/lib/protocol";
  import SessionFeatures from "../src/lib/SessionFeatures.svelte";
  import SessionInfo from "../src/lib/SessionInfo.svelte";

  let {
    state = "complete",
  }: { state?: "complete" | "partial" | "no-metrics" | "failure" | "feature-error" } = $props();
  const session: Session = { thread: "preview", workspace: "/work/mekugi", started: 1_797_200_000 };
  const main: Agent = {
    name: "/root",
    label: "main",
    state: "idle",
    turns: 4,
    roundtrips: 14,
    inputTokens: 4421,
    cachedInputTokens: 2133,
    outputTokens: 590,
    reasoningOutputTokens: 137,
    context: 29100,
    window: 128000,
    cost: 0.024,
    tps: 32,
    skills: ["commit", "review"],
  };
  const zeroFeatures = {
    outputDeduplicationBytes: 0,
    outputDeduplicationTokens: 0,
    compactions: 0,
    selfCompactions: 0,
    compactionPreloads: 0,
    spawns: 0,
    spawnPreloads: 0,
    preloadRejections: 0,
    finals: 0,
    completionChanges: 0,
    messages: 0,
    sideQuestions: 0,
    sideQuestionRejections: 0,
    sideQuestionFailures: 0,
    waits: 0,
    allWaits: 0,
    progressWaits: 0,
    progressYields: 0,
    assignmentSources: 0,
    messageSources: 0,
    selfCompactionsCompleted: 0,
    selfCompactionFailures: 0,
  };
  const machine = new Machine(
    "Studio laptop",
    "https://studio.example.invalid",
    "fixture",
    "metrics",
  );
  const request: typeof machine.request = async <T>(
    method: Parameters<typeof machine.request>[0],
  ) => {
    switch (method) {
      case "server/diagnostics":
        return (
          state === "no-metrics"
            ? {}
            : { debugPath: "/work/logs/preview.log", providerRequests: 14 }
        ) as T;
      case "thread/subtree/list":
        return { data: [{ id: "preview" }, { id: "review" }] } as T;
      case "featureUse/read":
        if (state === "feature-error") throw new Error("Feature counts are unavailable.");
        return {
          threads: {
            preview: {
              ...zeroFeatures,
              spawns: 1,
              messages: 2,
              outputDeduplicationBytes: 240,
              invocations: { "helper.mcat": 4, "tool.cd": 1, "ui.Badge": 2 },
            },
            review: {
              ...zeroFeatures,
              waits: 1,
              finals: 1,
              invocations: {
                "js.utils.replaceText": 2,
                "tool.repair": 1,
                "tool.title": 1,
                "ui.Badge": 1,
              },
            },
          },
        } as T;
      default:
        throw new Error("This action is outside the preview.");
    }
  };
  machine.request = request;
  const root = $derived(
    state === "no-metrics"
      ? undefined
      : state === "partial"
        ? {
            ...main,
            usagePartial: true,
            costPartial: true,
            contextEstimated: true,
            roundtripsPartial: true,
          }
        : main,
  );
</script>

<div class="max-w-[24rem] bg-raised">
  <SessionInfo
    {machine}
    {session}
    {root}
    visible
    status={state === "failure"
      ? "The execution machine disconnected before this turn finished."
      : "Idle"}
    alert={state === "failure"}
  >
    <SessionFeatures {machine} thread="preview" />
  </SessionInfo>
</div>
