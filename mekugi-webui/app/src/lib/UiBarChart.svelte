<script lang="ts">
  import type { UIElement } from "@json-render/core";

  let { element }: { element: UIElement } = $props();
  const chart = $derived(
    element.props as { title: string; rows: { label: string; value: number }[] },
  );
  const max = $derived(Math.max(1, ...chart.rows.map((row) => row.value)));
</script>

<figure class="grid min-w-0 gap-3 rounded-2xl bg-ground p-4">
  <figcaption class="font-semibold">{chart.title}</figcaption>
  <ul class="grid gap-3">
    {#each chart.rows as row}
      <li class="grid min-w-0 gap-1">
        <div class="flex justify-between gap-3">
          <span class="min-w-0 wrap-anywhere">{row.label}</span>
          <span class="shrink-0 tabular-nums">{row.value}</span>
        </div>
        <div class="h-2 rounded-full bg-rule" aria-hidden="true">
          <div
            class="h-full rounded-full bg-accent-ink"
            style:width={`${(row.value / max) * 100}%`}
          ></div>
        </div>
      </li>
    {/each}
  </ul>
</figure>
