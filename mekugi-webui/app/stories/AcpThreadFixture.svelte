<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { AcpStreamAdapter, type AcpStreamFixture } from "../src/lib/acp-stream.svelte";
  import { provideSettings } from "../src/lib/settings-context";
  import Notifications from "../src/lib/Notifications.svelte";
  import ThreadView from "../src/lib/ThreadView.svelte";
  import { undo } from "../src/lib/undo.svelte";
  import { Machine } from "../src/lib/hub.svelte";
  import * as Tooltip from "../src/lib/ui/tooltip";

  provideSettings(() => {});

  let {
    fixture,
    machineLabel = "arch-dev",
    agentId = "agy",
    sessionId = "sess-agy-01",
    actions = false,
    preview = false,
    onsend,
    height = "100dvh",
  }: {
    fixture: AcpStreamFixture;
    machineLabel?: string;
    agentId?: string;
    sessionId?: string;
    actions?: boolean;
    preview?: boolean;
    onsend?: (query: string) => Promise<void>;
    height?: string;
  } = $props();

  const machine = $derived.by(() => {
    const m = new Machine(machineLabel, "https://example.invalid", "fixture", "preview-acp");
    m.connection = "open";
    return m;
  });
  let container: HTMLDivElement;
  onDestroy(() => undo.reset());
  onMount(() => {
    if (preview)
      container
        .querySelector<HTMLButtonElement>('[aria-label="Follow-up actions"] button')
        ?.click();
    if (actions)
      container
        .querySelector<HTMLButtonElement>('button[aria-label="Thread actions"]')
        ?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  });
  const acpAdapter = $derived.by(() => {
    const adapter = new AcpStreamAdapter(machine, agentId, sessionId, fixture);
    if (onsend) adapter.sendFollowUp = onsend;
    return adapter;
  });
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
  <Notifications
    items={[]}
    undos={undo.items}
    error={undo.error}
    onclear={() => undo.clearError()}
    onundo={(id) => undo.cancel(id)}
    onundopause={(id) => undo.pause(id)}
    onundoresume={(id) => undo.resume(id)}
  />
</Tooltip.Provider>
