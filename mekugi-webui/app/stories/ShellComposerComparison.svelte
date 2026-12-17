<script lang="ts" module>
  export type ShellState = "shell" | "normal" | "empty";
  export type FrameTheme = "dark" | "light" | "terminal";
</script>

<script lang="ts">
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

<main class="mx-auto max-w-6xl space-y-5 p-5 sm:p-7">
  <div>
    <p class="text-sm text-muted">Composer · same synthetic draft</p>
    <h1 class="text-xl font-semibold">
      {terminalOnly ? "Terminal color scheme" : state === "normal" ? "Normal draft" : "Shell mode"}
    </h1>
  </div>

  {#if selected}
    <div class={["grid min-w-0 items-start gap-4", !terminalOnly && "lg:grid-cols-2"]}>
      {#if !terminalOnly}
        <section class="min-w-0 space-y-2" aria-label="WebUI">
          <div>
            <h2 class="font-semibold">WebUI</h2>
            <p class="text-sm text-muted">Interactive component · demo machine</p>
          </div>
          <div class="web-preview rounded-lg border border-border px-3">
            <NewThreadFixture
              state="ready"
              draft={selected.draft}
              workspace="/projects/atlas"
              height="var(--preview-height)"
            />
          </div>
        </section>
      {/if}
      <section class="min-w-0 space-y-2" aria-label="TUI">
        <div>
          <h2 class="font-semibold">TUI</h2>
          <p class="text-sm text-muted">
            Rendered frame · {source.columns} × {selected.rows.length} cells
          </p>
        </div>
        <TerminalFrame
          frame={{ columns: source.columns, rows: selected.rows }}
          theme={theme === "light" ? "light" : "dark"}
        />
      </section>
    </div>
  {:else}
    <p role="alert">This terminal fixture does not contain the selected state.</p>
  {/if}
</main>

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
