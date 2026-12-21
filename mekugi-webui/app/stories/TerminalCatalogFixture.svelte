<script lang="ts">
  import TerminalFrame from "./TerminalFrame.svelte";
  import catalog from "./terminal/catalog.json";

  import imagePreview from "./terminal/image-preview.json";

  let { area, fixture }: { area: string; fixture?: string } = $props();
  let local = $state<string>();
  const group = $derived(catalog.find((entry) => entry.id === area));
  const frame = $derived(
    group?.frames.find((entry) => entry.id === (local ?? fixture)) ?? group?.frames[0],
  );
  $effect.pre(() => {
    if (fixture || area) local = undefined;
  });
</script>

<main class="mx-auto max-w-6xl space-y-5 p-5 sm:p-7">
  {#if group && frame}
    <header class="space-y-1">
      <p class="text-sm text-muted">Terminal renderer · {group.frames.length} fixture frames</p>
      <h1 class="text-xl font-semibold">{group.title}</h1>
    </header>
    <label class="grid max-w-2xl gap-1">
      <span id="terminal-state-title" class="text-sm font-semibold">Rendered state</span>
      <select
        class="min-w-0 rounded-md border border-border bg-composer px-2 py-1.5"
        aria-labelledby="terminal-state-title"
        value={frame.id}
        onchange={(event) => (local = event.currentTarget.value)}
      >
        {#each group.frames as entry (entry.id)}
          <option value={entry.id}>{entry.id}</option>
        {/each}
      </select>
    </label>
    <section class="min-w-0 space-y-1" aria-label="TUI" data-terminal-fixture={frame.id}>
      <p class="wrap-anywhere text-sm text-muted">
        Read-only frame · {frame.columns} × {frame.rows.length} cells · {frame.fixture}
      </p>
      {#key frame.id}
        <TerminalFrame
          frame={{
            columns: frame.columns,
            rows: frame.rows,
            images:
              frame.snapshotHash === imagePreview.snapshotHash
                ? imagePreview.frames.find((entry) => entry.id === "native-hidpi")?.images
                : undefined,
          }}
          theme={frame.theme === "light" ? "light" : "dark"}
        />
      {/key}
    </section>
  {:else}
    <p role="alert">The terminal fixture group is unavailable.</p>
  {/if}
</main>
