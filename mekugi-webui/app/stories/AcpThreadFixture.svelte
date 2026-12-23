<script lang="ts">
  import { AcpStreamAdapter, type AcpStreamFixture } from "../src/lib/acp-stream.svelte";
  import { provideSettings } from "../src/lib/settings-context";
  import ThreadView from "../src/lib/ThreadView.svelte";
  import { Machine } from "../src/lib/hub.svelte";
  import * as Tooltip from "../src/lib/ui/tooltip";

  provideSettings(() => {});

  let {
    fixture,
    machineLabel = "arch-dev",
    agentId = "agy",
    sessionId = "sess-agy-01",
    height = "100dvh",
  }: {
    fixture: AcpStreamFixture;
    machineLabel?: string;
    agentId?: string;
    sessionId?: string;
    height?: string;
  } = $props();

  const machine = $derived.by(() => {
    const m = new Machine(machineLabel, "https://example.invalid", "fixture", "preview-acp");
    m.connection = "open";
    return m;
  });
  const acpAdapter = $derived(new AcpStreamAdapter(machine, agentId, sessionId, fixture));
</script>

<Tooltip.Provider delayDuration={300}>
  <div class="flex flex-col bg-surface" style:height>
    <ThreadView
      {machine}
      id={sessionId}
      acpAgent={agentId}
      acpFixture={fixture}
      {acpAdapter}
      sidebar={true}
      onsidebar={() => {}}
      oninitial={() => {}}
    />
  </div>
</Tooltip.Provider>
