<script lang="ts">
  import type { Model } from "./model";
  import type { Source } from "../shared/model";
  import StatusView from "../status/View.svelte";
  let { model, preview }: { model: Model; preview: boolean } = $props();
</script>

{#snippet link(source: Source)}
  {#if preview}
    <span>{source.label}</span>
  {:else}
    <a
      href={source.url}
      target="_blank"
      rel="noopener noreferrer"
      class="inline-flex min-h-11 min-w-11 items-center text-accent-ink underline underline-offset-4 sm:min-h-8"
      >{source.label}</a
    >
  {/if}
{/snippet}

<div class="flex flex-col gap-2">
  <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
    <span
      class="rounded-full bg-ui-muted px-2 py-0.5 font-medium"
      class:text-positive={model.state === "open"}
      class:text-accent-ink={model.state === "merged"}>{model.state}</span
    >
    {@render link(model.primary)}
    {#if model.author}<span class="text-muted">by {model.author}</span>{/if}
  </div>
  {#if model.head || model.base}
    <p class="font-mono text-xs">
      {#if model.head && model.base}{model.head} → {model.base}
      {:else if model.head}Head {model.head}
      {:else}Base {model.base}{/if}
    </p>
  {/if}
  {#if model.changes}
    {@const c = model.changes}
    <div class="flex flex-wrap gap-x-3 tabular-nums">
      <span>Files {c.files}</span><span class="text-positive">+{c.additions}</span><span
        class="text-negative">-{c.deletions}</span
      >
      {#if c.commits !== undefined}<span>Commits {c.commits}</span>{/if}
    </div>
  {/if}
  {#if model.review || model.unresolved !== undefined}
    <div class="flex flex-wrap gap-x-4">
      {#if model.review}<span>Review: {model.review.replace("_", " ")}</span>{/if}
      {#if model.unresolved !== undefined}<span>Unresolved threads: {model.unresolved}</span>{/if}
    </div>
  {/if}
  {#if typeof model.checks === "string"}<p class="text-muted">{model.checks}</p>
  {:else}<StatusView model={model.checks} {preview} />{/if}
  {#if model.commit || model.observed}
    <div class="flex flex-wrap gap-x-3 gap-y-1 border-t border-border pt-2 text-xs text-muted">
      {#if model.commit}<span>Commit <code>{model.commit}</code></span>{/if}
      {#if model.observed}<span>Observed {model.observed}</span>{/if}
    </div>
  {/if}
  {#if model.links.length}<div class="flex flex-wrap gap-x-4">
      {#each model.links as source, i (i)}{@render link(source)}{/each}
    </div>{/if}
</div>
