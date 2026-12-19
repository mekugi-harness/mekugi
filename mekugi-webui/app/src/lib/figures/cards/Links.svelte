<script lang="ts">
  import type { Source } from "../shared/model";
  let { links }: { links: Source[] } = $props();
  let open = $state(false);
</script>

{#snippet source(link: Source)}
  <a
    class="inline-flex min-h-11 min-w-11 items-center text-accent underline underline-offset-4 focus-visible:outline-2 sm:min-h-8"
    href={link.url}
    target="_blank"
    rel="noopener noreferrer">{link.label}</a
  >
{/snippet}
{#if links.length}
  <div class="flex flex-wrap items-start gap-x-3">
    {@render source(links[0])}
    {#if links.length > 1}
      <div>
        <button
          type="button"
          aria-expanded={open}
          onclick={() => (open = !open)}
          class="min-h-11 min-w-11 cursor-pointer content-center text-accent focus-visible:outline-2 sm:min-h-8"
          aria-label="{open ? 'Hide' : 'Show'} {links.length - 1} more sources"
          >+{links.length - 1}</button
        >
        {#if open}
          {#each links.slice(1) as link, i (i)}
            <div>{@render source(link)}</div>
          {/each}
        {/if}
      </div>
    {/if}
  </div>
{/if}
