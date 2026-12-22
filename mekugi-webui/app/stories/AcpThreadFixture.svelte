<script lang="ts">
  import AcpThreadView, { type AcpThreadFixture } from "../src/lib/AcpThreadView.svelte";
  import { Machine } from "../src/lib/hub.svelte";
  import * as Tooltip from "../src/lib/ui/tooltip";

  let {
    fixture,
    machineLabel = "arch-dev",
    sessionId = "sess-agy-01",
    height = "100dvh",
  }: {
    fixture: AcpThreadFixture;
    machineLabel?: string;
    sessionId?: string;
    height?: string;
  } = $props();

  const machine = $derived.by(() => {
    const m = new Machine(machineLabel, "https://example.invalid", "fixture", "preview-acp");
    m.connection = "open";
    return m;
  });
</script>

<Tooltip.Provider delayDuration={300}>
  <div class="flex flex-col bg-surface" style:height>
    <AcpThreadView
      {machine}
      agentId={fixture.agent.id}
      {sessionId}
      sidebar={true}
      onsidebar={() => {}}
      {fixture}
    />
  </div>
</Tooltip.Provider>
