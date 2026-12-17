<script lang="ts">
  import type { Snippet } from "svelte";
  import type { HTMLButtonAttributes } from "svelte/elements";
  import * as Popover from "../popover";
  import { Separator } from "../separator";

  type TriggerButton = Pick<
    HTMLButtonAttributes,
    | "onclick"
    | "onkeydown"
    | "disabled"
    | "type"
    | "aria-haspopup"
    | "aria-expanded"
    | "aria-controls"
  >;

  let {
    usedLabel,
    limitLabel,
    rows,
    label,
    class: className,
    selected,
    triggerClass,
    children,
    indicator,
  }: {
    usedLabel?: string;
    limitLabel?: string;
    rows: { label: string; value: string }[];
    label: string;
    class: string;
    selected: boolean;
    triggerClass: string;
    children: Snippet<[Snippet]>;
    indicator: Snippet;
  } = $props();
</script>

<Popover.Root>
  <Popover.Trigger openOnHover openDelay={150}>
    {#snippet child({ props })}
      {@const {
        onclick,
        onkeydown,
        disabled,
        type,
        "aria-haspopup": hasPopup,
        "aria-expanded": expanded,
        "aria-controls": controls,
        ...hoverAnchor
      } = props as typeof props & TriggerButton}
      <!-- Track hover over the whole card without intercepting agent selection. -->
      <div {...hoverAnchor} class={className} data-selected={selected ? "true" : undefined}>
        {#snippet trigger()}
          <button
            {type}
            {disabled}
            {onclick}
            {onkeydown}
            aria-label={label}
            aria-haspopup={hasPopup}
            aria-expanded={expanded}
            aria-controls={controls}
            class={[
              "relative z-10 rounded-control text-muted focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent",
              triggerClass,
            ]}
          >
            {@render indicator()}
          </button>
        {/snippet}
        {@render children(trigger)}
      </div>
    {/snippet}
  </Popover.Trigger>
  <Popover.Content
    data-ai-element="context"
    aria-label={label}
    align="end"
    sideOffset={0}
    collisionPadding={8}
    class="flex w-60 max-w-[calc(100vw-1rem)] flex-col gap-2.5 rounded-float border-0 bg-surface p-3 text-small tabular-nums shadow-float ring-1 ring-border/70"
  >
    {#if usedLabel}
      <div class="flex flex-wrap items-center justify-between gap-x-2">
        <span class="font-medium text-ink">Context window</span>
        <span class="font-mono text-tiny text-muted"
          >{usedLabel}{limitLabel ? ` / ${limitLabel}` : ""}</span
        >
      </div>
    {/if}
    {#if rows.length}
      {#if usedLabel}<Separator class="bg-rule" />{/if}
      <dl class="grid gap-1">
        {#each rows as row (row.label)}
          <div class="flex items-baseline justify-between gap-x-3">
            <dt class="text-muted">{row.label}</dt>
            <dd class="min-w-0 text-right font-mono wrap-anywhere text-ink">{row.value}</dd>
          </div>
        {/each}
      </dl>
    {/if}
  </Popover.Content>
</Popover.Root>
