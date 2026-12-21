<script lang="ts">
  import { hub } from "./hub.svelte";
  import { compose, view } from "./view.svelte";
  import * as DropdownMenu from "./ui/dropdown-menu";
  import Icon from "./ui/Icon.svelte";
  import { buttonVariants } from "./ui/button";

  let { railClass, onnavigate }: { railClass?: string; onnavigate?: () => void } = $props();
</script>

<DropdownMenu.Root>
  <DropdownMenu.Trigger
    class={railClass ?? buttonVariants({ size: "lg", shape: "text" })}
    aria-label="New thread"
  >
    <Icon name={railClass ? "compose" : "plus"} />
    <span>New thread</span>
    <Icon name="chevron" size={14} />
  </DropdownMenu.Trigger>
  <DropdownMenu.Content
    align="start"
    collisionPadding={8}
    loop
    aria-label="Choose an execution machine"
  >
    <DropdownMenu.Group>
      {#each hub.machines as target (target.id)}
        <DropdownMenu.Item
          disabled={target.connection !== "open"}
          onSelect={() => {
            const workspace = view.workspace;
            compose(target.id, true);
            if (workspace && target.sessions?.some((s) => s.workspace === workspace))
              view.workspace = workspace;
            onnavigate?.();
          }}
        >
          <span class="truncate">{target.label}</span>
          {#if hub.ambiguous(target)}<span class="truncate text-muted">{target.endpoint}</span>{/if}
          {#if target.connection !== "open"}<span class="text-muted">{target.state.text}</span>{/if}
        </DropdownMenu.Item>
      {/each}
    </DropdownMenu.Group>
  </DropdownMenu.Content>
</DropdownMenu.Root>
