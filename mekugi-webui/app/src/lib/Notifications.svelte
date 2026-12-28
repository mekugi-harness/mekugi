<script lang="ts">
  import type { AttentionItem } from "./attention";
  import AttentionToast from "./AttentionToast.svelte";
  import type { UndoItem } from "./undo.svelte";
  import UndoToast from "./UndoToast.svelte";
  import Button from "./ui/Button.svelte";
  import { floating } from "./ui/styles";

  let {
    items,
    undos = [],
    paused = false,
    undoPaused = false,
    error,
    onclear,
    onundo,
    onundopause,
    onundoresume,
  }: {
    items: AttentionItem[];
    undos?: UndoItem[];
    paused?: boolean;
    undoPaused?: boolean;
    error?: string;
    onclear: () => void;
    onundo?: (id: string) => void;
    onundopause?: (id: string) => void;
    onundoresume?: (id: string) => void;
  } = $props();

  const hidden = $derived(paused && !undos.length && !error);
  let stack = $state<HTMLElement>();
  $effect(() => {
    if (!stack || !stack.showPopover) return;
    if (hidden) stack.hidePopover();
    else stack.showPopover();
  });
</script>

<section
  bind:this={stack}
  popover="manual"
  aria-label="Notifications"
  aria-live="polite"
  aria-relevant="additions text"
  class="pointer-events-none fixed inset-auto top-[calc(var(--topbar)+env(safe-area-inset-top)+0.5rem)] right-0 m-0 max-h-[45dvh] w-[min(26rem,100vw)] overflow-y-auto border-0 bg-transparent px-3 pb-4 text-body"
  class:invisible={hidden}
>
  {#if error}
    <div
      role="alert"
      class="pointer-events-auto mt-2 flex items-center gap-2 py-2 pr-2 pl-3 {floating}"
    >
      <span class="flex-1">{error}</span>
      <Button variant="quiet" icon="close" label="Dismiss notification" onclick={onclear} />
    </div>
  {/if}
  {#each undos as item (item.id)}
    <UndoToast
      {item}
      paused={undoPaused}
      onundo={() => onundo?.(item.id)}
      onpause={() => onundopause?.(item.id)}
      onresume={() => onundoresume?.(item.id)}
    />
  {/each}
  {#if !paused}
    {#each items as item (JSON.stringify([item.key, item.requestId]))}
      <AttentionToast {item} {paused} />
    {/each}
  {/if}
</section>
