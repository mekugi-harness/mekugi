<script lang="ts">
  import ArrowDown from "@lucide/svelte/icons/arrow-down";
  import ArrowUp from "@lucide/svelte/icons/arrow-up";
  import ArrowUpDown from "@lucide/svelte/icons/arrow-up-down";
  import type { TableSort } from "../../figure-actions";

  let {
    columns,
    sort,
    onsort,
    class: cell,
  }: {
    columns: string[];
    sort?: TableSort;
    onsort?: (column: number) => void;
    class: string;
  } = $props();
</script>

<tr>
  {#each columns as col, i (i)}
    {@const direction = sort?.column === i ? sort.direction : null}
    <th
      scope="col"
      aria-sort={!onsort
        ? undefined
        : !direction
          ? "none"
          : direction === "asc"
            ? "ascending"
            : "descending"}
      class={cell}
    >
      {#if onsort}
        {@const Icon =
          direction === "asc" ? ArrowUp : direction === "desc" ? ArrowDown : ArrowUpDown}
        <button
          type="button"
          class="group/sort inline-flex items-center gap-1 text-left transition-colors hover:text-accent-ink focus-visible:text-accent-ink"
          onclick={() => onsort?.(i)}
        >
          {col}
          <Icon
            aria-hidden="true"
            size={12}
            class={direction
              ? "text-accent-ink"
              : "opacity-0 group-hover/sort:opacity-70 group-focus-visible/sort:opacity-70"}
          />
        </button>
      {:else}
        {col}
      {/if}
    </th>
  {/each}
</tr>
