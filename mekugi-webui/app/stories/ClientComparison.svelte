<script lang="ts">
  import type { Snippet } from "svelte";

  let {
    label,
    title,
    web,
    terminal,
    terminalHint,
    webHint = "Interactive component · synthetic fixture",
    wideTerminal = false,
  }: {
    label: string;
    title: string;
    web?: Snippet;
    terminal: Snippet;
    terminalHint: string;
    webHint?: string;
    wideTerminal?: boolean;
  } = $props();
</script>

<main class={["mx-auto space-y-5 p-5 sm:p-7", wideTerminal ? "max-w-[100rem]" : "max-w-6xl"]}>
  <header>
    <p class="text-sm text-muted">{label}</p>
    <h1 class="text-xl font-semibold">{title}</h1>
  </header>

  <div
    class={[
      "grid min-w-0 items-start gap-4",
      web && (wideTerminal ? "lg:grid-cols-[minmax(20rem,2fr)_minmax(0,3fr)]" : "lg:grid-cols-2"),
    ]}
  >
    {#if web}
      <section class="min-w-0 space-y-2" aria-label="WebUI">
        <div>
          <h2 class="font-semibold">WebUI</h2>
          <p class="text-sm text-muted">{webHint}</p>
        </div>
        {@render web()}
      </section>
    {/if}
    <section class="min-w-0 space-y-2" aria-label="TUI">
      <div>
        <h2 class="font-semibold">TUI</h2>
        <p class="text-sm text-muted">{terminalHint}</p>
      </div>
      {@render terminal()}
    </section>
  </div>
</main>
