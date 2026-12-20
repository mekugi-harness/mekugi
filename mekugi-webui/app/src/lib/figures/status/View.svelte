<script lang="ts">
  import { glyphs, type Model, type State } from "./model";
  import type { Source } from "../shared/model";
  let { model }: { model: Model } = $props();
  let available = $state(0);
  let tableWidth = $state(0);
</script>

{#snippet result(state: State)}
  <span
    class="inline-flex items-baseline gap-1.5 whitespace-nowrap font-medium"
    class:text-positive={state === "passed"}
    class:text-negative={state === "failed"}
    class:text-warning-ink={state === "blocked"}
    class:text-accent-ink={state === "running"}
  >
    <span aria-hidden="true">{glyphs[state]}</span>{state}
  </span>
{/snippet}

{#snippet link(source: Source)}
  <a
    href={source.url}
    target="_blank"
    rel="noopener noreferrer"
    class="inline-flex min-h-11 min-w-11 items-center text-accent-ink underline underline-offset-4 focus-visible:outline-2 sm:min-h-8"
    >{source.label}</a
  >
{/snippet}

{#if model.type === "table"}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard scrolling only when the table overflows.) -->
  <section
    aria-label={model.title}
    class="overflow-x-auto focus-visible:outline-2"
    bind:clientWidth={available}
    tabindex={tableWidth > available ? 0 : undefined}
  >
    <table
      bind:offsetWidth={tableWidth}
      aria-label={model.title}
      class="w-full border-collapse text-left tabular-nums"
    >
      <thead
        ><tr
          >{#each model.columns as col, i (i)}<th
              scope="col"
              class="min-w-24 py-1 pr-3 font-semibold">{col}</th
            >{/each}</tr
        ></thead
      >
      <tbody>
        {#each model.rows as row, i (i)}
          <tr class="border-t border-border">
            {#each row as cell, j (j)}
              <td class="py-1 pr-3">
                {#if cell === null || typeof cell !== "object"}{String(cell)}
                {:else if cell.kind === "status"}{@render result(cell.state)} {cell.label ?? ""}
                {:else if cell.kind === "link"}{@render link(cell)}
                {:else if cell.kind === "badge"}<span
                    class="rounded bg-ui-muted px-1.5 py-0.5 font-medium">{cell.label}</span
                  >
                {:else}
                  <span
                    class:text-positive={cell.interpretation === "favorable"}
                    class:text-negative={cell.interpretation === "unfavorable"}
                  >
                    {cell.display?.trim() || [cell.value, cell.unit].join(" ").trim()}
                    {#if cell.interpretation !== "neutral"}<span class="sr-only">
                        ({cell.interpretation})</span
                      >{/if}
                  </span>
                {/if}
              </td>
            {/each}
          </tr>
        {/each}
      </tbody>
    </table>
  </section>
{:else}
  {@const summary = model.layout === "summary"}
  {#if model.layout === "inline"}
    {@const first = model.items[0]}
    <span class="confirmation"
      >{@render result(first.state)}
      {first.label}{#if first.detail}
        <span class="text-muted">{first.detail}</span>{/if}</span
    >
  {/if}
  {#if model.meta.length || summary}
    <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
      {#if model.meta.length}<span class="text-muted">{model.meta.join(" · ")}</span>{/if}
      {#if summary}
        <div class="ml-auto flex flex-wrap items-center gap-x-3 tabular-nums">
          {#if model.aggregate !== "passed"}{@render result(model.aggregate)}{/if}
          <span
            class="rounded-full bg-ui-muted px-2 py-0.5"
            class:text-positive={model.aggregate === "passed"}
            >{#if model.aggregate === "passed"}<span aria-hidden="true">✓ </span>{/if}{model.counts
              .passed}/{model.counts.total} passed</span
          >
        </div>
      {/if}
    </div>
  {/if}
  {#if model.layout !== "inline"}
    <ul class="mt-1">
      {#each model.items as item, i (i)}
        <li
          class="flex items-baseline gap-3 py-1.5"
          class:border-t={summary}
          class:border-border={summary}
        >
          {#if !summary}{@render result(item.state)}{/if}
          <div class="min-w-0 flex-1">
            {item.label}
            {#if item.detail}<p class="mt-0.5 text-xs text-muted">{item.detail}</p>{/if}
          </div>
          {#if summary}{@render result(item.state)}{/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if model.links.length}
    <div class="flex flex-wrap gap-x-4">
      {#each model.links as source, i (i)}{@render link(source)}{/each}
    </div>
  {/if}
{/if}

<style>
  :global(figure):has(> .confirmation) {
    border: 0;
    padding: 0;
    background: transparent;
  }
  :global(figure):has(> .confirmation) > :global(figcaption) {
    display: inline;
    margin-right: 0.5rem;
  }
</style>
