<script lang="ts">
  import type { Snippet } from "svelte";
  import Button from "./ui/Button.svelte";
  import Icon from "./ui/Icon.svelte";
  import * as PopoverPrimitive from "./ui/popover";

  let {
    title,
    children,
  }: {
    title: string;
    children: Snippet<[() => void, boolean]>;
  } = $props();

  // The metrics stay mounted after the first open, including while hidden.
  const label = "Session details";
  let open = $state(false);
  let mounted = $state(false);
</script>

<PopoverPrimitive.Root
  bind:open
  onOpenChange={(next) => {
    if (next) mounted = true;
  }}
>
  <h1 class="min-w-0 max-sm:shrink-0" aria-label={title}>
    <PopoverPrimitive.Trigger>
      {#snippet child({ props })}
        <Button variant="quiet" {...props} {label} {title} class="max-w-full">
          <span class="truncate text-[0.94rem] font-[540] max-sm:hidden">{title}</span>
          <span class="text-muted max-sm:hidden"><Icon name="chevron" /></span>
          <span class="text-muted sm:hidden"><Icon name="inspector" size={18} /></span>
        </Button>
      {/snippet}
    </PopoverPrimitive.Trigger>
  </h1>
  {#if mounted}
    <PopoverPrimitive.Content
      forceMount
      align="start"
      sideOffset={6}
      collisionPadding={12}
      aria-label={label}
      style={open ? undefined : "display: none"}
      class="max-h-[min(calc(100dvh-var(--topbar)-24px),var(--bits-popover-content-available-height))] w-[min(22.5rem,calc(100vw-24px))] overflow-y-auto p-0"
    >
      {@render children(() => (open = false), open)}
    </PopoverPrimitive.Content>
  {/if}
</PopoverPrimitive.Root>
