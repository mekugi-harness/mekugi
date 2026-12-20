<script lang="ts">
  import FigureView from "../src/lib/FigureView.svelte";
  import ClientComparison from "./ClientComparison.svelte";
  import TerminalFrame from "./TerminalFrame.svelte";
  import catalog from "./terminal/catalog.json";

  let {
    title,
    figure,
    fixture,
    group = "activity",
    label = "Inline figure · same payload",
    wideTerminal = false,
  }: {
    title: string;
    figure: object;
    fixture: string;
    group?: "session" | "activity";
    label?: string;
    wideTerminal?: boolean;
  } = $props();

  const frame = $derived(
    catalog.find((entry) => entry.id === group)?.frames.find((entry) => entry.id === fixture),
  );
  const raw = $derived(JSON.stringify(figure));
</script>

{#if frame}
  <ClientComparison
    {label}
    {title}
    {wideTerminal}
    terminalHint={"Rendered frame · " + frame.columns + " × " + frame.rows.length + " cells"}
  >
    {#snippet web()}
      <div class="rounded-lg border border-border p-3">
        {#key fixture}
          <FigureView {raw} />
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
