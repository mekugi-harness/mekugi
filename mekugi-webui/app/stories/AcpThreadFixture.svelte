<script lang="ts">
  import { onMount } from "svelte";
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
    actions = false,
    height = "100dvh",
  }: {
    fixture: AcpStreamFixture;
    machineLabel?: string;
    agentId?: string;
    sessionId?: string;
    actions?: boolean;
    height?: string;
  } = $props();

  const machine = $derived.by(() => {
    const m = new Machine(machineLabel, "https://example.invalid", "fixture", "preview-acp");
    m.connection = "open";
    return m;
  });
  let container: HTMLDivElement;
  onMount(() => {
    if (actions)
      container
        .querySelector<HTMLButtonElement>('button[aria-label="Thread actions"]')
        ?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  });
  const acpAdapter = $derived(new AcpStreamAdapter(machine, agentId, sessionId, fixture));
</script>

<Tooltip.Provider delayDuration={300}>
  <div bind:this={container} class="flex flex-col bg-surface" style:height>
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
