<script lang="ts">
  import type { Approval, QuestionCall } from "../src/lib/protocol";
  import Prompt from "../src/lib/Prompt.svelte";
  import ClientComparison from "./ClientComparison.svelte";
  import TerminalFrame from "./TerminalFrame.svelte";
  import catalog from "./terminal/catalog.json";

  let { title, item, fixture }: { title: string; item: Approval | QuestionCall; fixture: string } =
    $props();
  const frame = $derived(
    catalog.find((group) => group.id === "session")?.frames.find((entry) => entry.id === fixture),
  );
</script>

{#if frame}
  <ClientComparison
    label="Conversation · same request"
    {title}
    terminalHint={"Rendered frame · " + frame.columns + " × " + frame.rows.length + " cells"}
  >
    {#snippet web()}
      <div class="rounded-lg border border-border p-3">
        {#key item.id}
          <Prompt {item} />
        {/key}
      </div>
    {/snippet}
    {#snippet terminal()}
      <TerminalFrame frame={{ columns: frame.columns, rows: frame.rows }} theme="dark" />
    {/snippet}
  </ClientComparison>
{:else}
  <p role="alert">The terminal fixture is unavailable.</p>
{/if}
