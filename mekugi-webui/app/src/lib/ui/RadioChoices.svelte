<script lang="ts" module>
  export const segments =
    "flex w-full min-w-0 gap-0.5 rounded-[0.5625rem] bg-(--mk-hover) p-[0.17rem]";
  export const segment =
    "flex h-auto min-h-8 min-w-0 flex-1 flex-wrap items-center justify-center gap-1.5 rounded-md border-0 bg-transparent px-1 py-0.5 text-body font-normal whitespace-normal text-muted shadow-none hover:bg-transparent hover:text-ink aria-checked:bg-surface aria-checked:text-ink aria-checked:font-medium data-[state=on]:bg-surface data-[state=on]:text-ink data-[state=on]:font-medium dark:aria-checked:bg-[color-mix(in_srgb,var(--mk-strong)_11%,var(--mk-hover))] dark:data-[state=on]:bg-[color-mix(in_srgb,var(--mk-strong)_11%,var(--mk-hover))] max-md:min-h-11 pointer-coarse:min-h-11";
</script>

<script lang="ts" generics="T extends string">
  import { RadioGroup } from "bits-ui";
  import type { Snippet } from "svelte";
  import Check from "@lucide/svelte/icons/check";

  let {
    label,
    value,
    options,
    onchange,
    disabled = false,
    rows = false,
    children,
  }: {
    label: string;
    value: string;
    options: readonly T[];
    onchange: (next: T) => void;
    disabled?: boolean;
    rows?: boolean;
    children: Snippet<[T]>;
  } = $props();

  const row =
    "flex min-h-8 min-w-0 items-center justify-between gap-2 rounded-control px-2.5 text-left text-body text-(--mk-ink) hover:bg-[color-mix(in_srgb,var(--mk-strong)_4%,var(--mk-menu))] aria-checked:bg-[color-mix(in_srgb,var(--mk-strong)_8%,var(--mk-menu))] aria-checked:font-medium aria-checked:text-ink disabled:opacity-60 max-sm:min-h-11 pointer-coarse:min-h-11";
</script>

<RadioGroup.Root
  aria-label={label}
  orientation={rows ? "vertical" : "horizontal"}
  class={rows ? "grid min-w-0 grid-cols-1" : segments}
  {disabled}
  bind:value={() => value, (next) => onchange(next as T)}
>
  {#each options as option (option)}
    <RadioGroup.Item value={option} class={rows ? row : segment}>
      {@render children(option)}
      {#if rows && value === option}
        <Check aria-hidden="true" size={15} strokeWidth={1.65} class="shrink-0" />
      {/if}
    </RadioGroup.Item>
  {/each}
</RadioGroup.Root>
