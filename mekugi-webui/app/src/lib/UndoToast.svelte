<script lang="ts">
  import Archive from "@lucide/svelte/icons/archive";
  import Trash2 from "@lucide/svelte/icons/trash-2";
  import Undo2 from "@lucide/svelte/icons/undo-2";
  import X from "@lucide/svelte/icons/x";
  import type { UndoItem } from "./undo.svelte";
  import Button from "./ui/Button.svelte";
  import { floating } from "./ui/styles";

  let {
    item,
    paused = false,
    onundo,
    onpause,
    onresume,
  }: {
    item: UndoItem;
    paused?: boolean;
    onundo: () => void;
    onpause?: () => void;
    onresume?: () => void;
  } = $props();

  let hovered = $state(false);
  let focused = $state(false);
  const held = $derived(paused || hovered || focused);
  const Icon = $derived(item.icon === "delete" ? Trash2 : item.icon === "close" ? X : Archive);
  const destructive = $derived(item.icon === "delete");

  $effect(() => {
    if (held) onpause?.();
    else onresume?.();
  });
</script>

<article
  role="status"
  class="pointer-events-auto relative mt-2 overflow-hidden {floating}"
  onpointerenter={() => (hovered = true)}
  onpointerleave={() => (hovered = false)}
  onfocusin={() => (focused = true)}
  onfocusout={(event) => {
    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) focused = false;
  }}
>
  <div class="flex items-center gap-2.5 py-3 pr-2.5 pl-3">
    <Icon
      size="1.125rem"
      class={destructive ? "shrink-0 text-negative" : "shrink-0 text-accent"}
      aria-hidden="true"
    />
    <div class="min-w-0 flex-1 wrap-anywhere">
      <span class="font-semibold">{item.label}</span>{#if item.machine}<span class="text-muted">
          · {item.machine}</span
        >{/if}
      {#if item.title}
        <span class="block truncate text-muted">{item.title}</span>
      {/if}
    </div>
    <Button class="shrink-0" variant="quiet" shape="icon" label="Undo" tooltip onclick={onundo}>
      <Undo2 size={16} strokeWidth={1.75} aria-hidden="true" />
    </Button>
  </div>
  <div class="undo-track" aria-hidden="true">
    <div
      class={destructive ? "undo-bar undo-bar-destructive" : "undo-bar"}
      class:undo-bar-paused={held}
      style:--undo-duration="{item.durationMs}ms"
    ></div>
  </div>
</article>

<style>
  .undo-track {
    position: absolute;
    inset-inline: 0;
    bottom: 0;
    height: 2.5px;
    background: color-mix(in srgb, var(--border) 60%, transparent);
  }

  .undo-bar {
    width: 100%;
    height: 100%;
    transform-origin: left center;
    background: var(--accent);
    animation: undo-countdown var(--undo-duration, 5000ms) linear forwards;
  }

  .undo-bar-destructive {
    background: var(--negative);
  }

  .undo-bar-paused {
    animation-play-state: paused;
  }

  @keyframes undo-countdown {
    from {
      transform: scaleX(1);
    }
    to {
      transform: scaleX(0);
    }
  }
</style>
