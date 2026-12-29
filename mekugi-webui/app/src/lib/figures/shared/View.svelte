<script lang="ts">
  import type { Source } from "./model";
  let { sources, preview }: { sources: Source[]; preview: boolean } = $props();
</script>

{#if sources.length}
  <div class="mt-2 flex flex-wrap items-center gap-x-4">
    <span class="text-muted">Sources</span>
    {#each sources as source, i (i)}
      {#if preview}<span>{source.label}</span>{:else}
        <a
          class="inline-flex min-h-11 min-w-11 items-center text-accent underline underline-offset-4 sm:min-h-8"
          href={source.url}
          target="_blank"
          rel="noopener noreferrer">{source.label}</a
        >{/if}
    {/each}
  </div>
{/if}
