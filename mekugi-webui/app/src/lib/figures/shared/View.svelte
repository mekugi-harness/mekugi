<script lang="ts">
  import type { Source } from "./model";
  let { sources }: { sources: Source[] } = $props();
</script>

{#if sources.length}
  <div class="mt-2 flex flex-wrap items-center gap-x-4 border-t border-border pt-1">
    <span class="text-muted">Sources</span>
    {#each sources as source, i (i)}
      <a
        class="inline-flex min-h-11 min-w-11 items-center text-accent underline underline-offset-4 focus-visible:outline-2 sm:min-h-8"
        href={source.url}
        target="_blank"
        rel="noopener noreferrer">{source.label}</a
      >
    {/each}
  </div>
{/if}
