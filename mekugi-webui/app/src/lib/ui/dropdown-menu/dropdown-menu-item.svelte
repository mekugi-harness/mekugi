<script lang="ts">
  import { DropdownMenu as DropdownMenuPrimitive } from "bits-ui";
  import { cn } from "$lib/utils.js";

  let {
    ref = $bindable(null),
    class: className,
    inset,
    variant = "default",
    ...restProps
  }: DropdownMenuPrimitive.ItemProps & {
    inset?: boolean;
    variant?: "default" | "destructive";
  } = $props();
</script>

<DropdownMenuPrimitive.Item
  bind:ref
  data-slot="dropdown-menu-item"
  data-inset={inset}
  data-variant={variant}
  class={cn(
    "relative flex min-h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1 text-left text-sm text-popover-foreground transition-colors outline-hidden select-none data-highlighted:bg-ui-accent data-highlighted:text-accent-foreground data-disabled:pointer-events-none data-disabled:opacity-50 data-[variant=destructive]:text-destructive data-[variant=destructive]:data-highlighted:bg-destructive/10 data-inset:pl-7 [&_svg:not([class*='size-'])]:size-4 [&_svg]:opacity-80 max-sm:min-h-11",
    className,
  )}
  {...restProps}
/>
