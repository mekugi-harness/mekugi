<script lang="ts">
  import { panFigure } from "../pan";
  import type { TableSort } from "../../figure-actions";
  import type { Cell, Model, State } from "./model";
  import TableHeader from "../shared/TableHeader.svelte";
  import Icon, { type IconName } from "../../ui/Icon.svelte";
  import type { Source } from "../shared/model";
  let {
    model,
    rows,
    sort,
    onsort,
    preview,
  }: {
    model: Model;
    preview: boolean;
    rows?: Cell[][];
    sort?: TableSort;
    onsort?: (column: number) => void;
  } = $props();
  const icons: Record<State, IconName> = {
    failed: "close",
    blocked: "alertCircle",
    running: "activity",
    pending: "clock",
    cancelled: "stop",
    unknown: "info",
    skipped: "forward",
    passed: "check",
  };
  let available = $state(0);
  let tableWidth = $state(0);
</script>

{#snippet result(state: State)}
  <span
    class="inline-flex items-center gap-1 whitespace-nowrap leading-5 font-medium"
    class:text-positive={state === "passed"}
    class:text-negative={state === "failed"}
    class:text-warning-ink={state === "blocked"}
    class:text-accent-ink={state === "running"}
  >
    <Icon name={icons[state]} size={14} />{state}
  </span>
{/snippet}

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

{#if model.type === "table"}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard scrolling only when the table overflows.) -->
  <section
    aria-label={model.title}
    use:panFigure
    class="overflow-x-auto"
    bind:clientWidth={available}
    tabindex={tableWidth > available ? 0 : undefined}
  >
    <table
      bind:offsetWidth={tableWidth}
      aria-label={model.title}
      class="w-full border-collapse text-left tabular-nums"
    >
      <thead>
        <TableHeader
          columns={model.columns}
          {sort}
          {onsort}
          class="min-w-24 py-1 pr-3 font-semibold"
        />
      </thead>
      <tbody>
        {#each rows ?? model.rows as row, i (i)}
          <tr class="border-t border-border">
            {#each row as cell, j (j)}
              <td class="py-1 pr-3">
                {#if cell === null || typeof cell !== "object"}{String(cell)}
                {:else if cell.kind === "status"}<span class="inline-flex items-center gap-2"
                    >{@render result(cell.state)}{#if cell.label}<span>{cell.label}</span
                      >{/if}</span
                  >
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
    <span class="confirmation inline-flex flex-wrap items-center gap-x-2 gap-y-1">
      {@render result(first.state)}
      <span>{first.label}</span>{#if first.detail}
        <span class="text-muted">{first.detail}</span>{/if}
    </span>
  {/if}
  {#if model.meta.length || summary}
    <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
      {#if model.meta.length}<span class="text-muted">{model.meta.join(" · ")}</span>{/if}
      {#if summary}
        <div class="ml-auto flex flex-wrap items-center gap-x-3 tabular-nums">
          {#if model.aggregate !== "passed"}{@render result(model.aggregate)}{/if}
          <span
            class="inline-flex items-center gap-1 rounded-full bg-ui-muted px-2 py-0.5"
            class:text-positive={model.aggregate === "passed"}
            >{#if model.aggregate === "passed"}<Icon name="check" size={14} />{/if}{model.counts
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
          class="flex items-start gap-3 py-1.5"
          class:border-t={summary && i > 0}
          class:border-border={summary}
        >
          {#if !summary}{@render result(item.state)}{/if}
          <div class="min-w-0 flex-1 leading-5">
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
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.25rem 0.75rem;
    border: 0;
    padding: 0;
    background: transparent;
  }
  :global(figure):has(> .confirmation) > :global(figcaption) {
    margin: 0;
  }
</style>
