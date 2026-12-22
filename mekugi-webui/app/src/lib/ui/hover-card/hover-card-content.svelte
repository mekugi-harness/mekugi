<script lang="ts">
  import { LinkPreview as HoverCardPrimitive } from "bits-ui";
  import { cn, type WithoutChildrenOrChild } from "$lib/utils.js";
  import HoverCardPortal from "./hover-card-portal.svelte";
  import type { ComponentProps } from "svelte";

  let {
    ref = $bindable(null),
    class: className,
    side = "bottom",
    sideOffset = 4,
    align = "center",
    portalProps,
    ...restProps
  }: HoverCardPrimitive.ContentProps & {
    portalProps?: WithoutChildrenOrChild<ComponentProps<typeof HoverCardPortal>>;
  } = $props();
</script>

<HoverCardPortal {...portalProps}>
  <HoverCardPrimitive.Content
    bind:ref
    data-slot="hover-card-content"
    {side}
    {sideOffset}
    {align}
    class={cn(
      "surface-popup data-open:animate-in data-closed:animate-out data-closed:fade-out-0 data-open:fade-in-0 data-closed:zoom-out-95 data-open:zoom-in-95 data-[side=bottom]:slide-in-from-top-1 data-[side=left]:slide-in-from-right-1 data-[side=right]:slide-in-from-left-1 data-[side=top]:slide-in-from-bottom-1 text-popover-foreground w-64 rounded-xl p-2.5 text-sm duration-100 z-50 origin-(--bits-link-preview-content-transform-origin) outline-hidden",
      className,
    )}
    {...restProps}
  />
</HoverCardPortal>
