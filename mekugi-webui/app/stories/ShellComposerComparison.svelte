<script lang="ts" module>
  export type ShellState = "shell" | "normal" | "empty";
  export type FrameTheme = "dark" | "light" | "terminal";
</script>

<script lang="ts">
  import ClientComparison from "./ClientComparison.svelte";
  import NewThreadFixture from "./NewThreadFixture.svelte";
  import TerminalFrame from "./TerminalFrame.svelte";
  import dark from "./terminal/shell-dark.json";
  import light from "./terminal/shell-light.json";
  import terminal from "./terminal/shell-terminal.json";

  let {
    state,
    theme = "dark",
    terminalOnly = false,
  }: {
    state: ShellState;
    theme?: FrameTheme;
    terminalOnly?: boolean;
  } = $props();

  const variants = { dark, light, terminal };
  const source = $derived(variants[theme]);
  const selected = $derived(source.frames.find((entry) => entry.state === state));
</script>

{#if selected}
  {#snippet web()}
    <div class="web-preview rounded-lg border border-border px-3">
      <NewThreadFixture
        state="ready"
        draft={selected.draft}
        workspace="/projects/atlas"
        height="var(--preview-height)"
      />
    </div>
  {/snippet}
  {#snippet terminal()}
    <TerminalFrame
      frame={{ columns: source.columns, rows: selected.rows }}
      theme={theme === "light" ? "light" : "dark"}
    />
  {/snippet}
  <ClientComparison
    label="Composer · same synthetic draft"
    title={terminalOnly
      ? "Terminal color scheme"
      : state === "normal"
        ? "Normal draft"
        : "Shell mode"}
    web={terminalOnly ? undefined : web}
    {terminal}
    webHint="Interactive component · demo machine"
    terminalHint={"Rendered frame · " + source.columns + " × " + selected.rows.length + " cells"}
  />
{:else}
  <p role="alert">This terminal fixture does not contain the selected state.</p>
{/if}

<style>
  .web-preview {
    --preview-height: 28rem;
  }
  @media (min-width: 640px) {
    .web-preview {
      --preview-height: 17rem;
    }
  }
</style>
