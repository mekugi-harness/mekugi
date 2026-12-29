<script module lang="ts">
  export type SelectionActions = {
    reference: (text: string, description: string, source: string) => boolean;
    ask?: (text: string) => void;
  };
</script>

<script lang="ts">
  import Button from "./ui/Button.svelte";

  let {
    root,
    description = "message",
    source = "",
    actions,
  }: {
    root: HTMLElement | undefined;
    description?: string;
    source?: string;
    actions: SelectionActions;
  } = $props();

  let selected = $state<{ text: string; left: number; top: number }>();
  // Keep tracking offscreen selections so the action returns on scroll.
  let ownsSelection = $state(false);
  let selecting = false;
  let toolbar = $state<HTMLDivElement>();
  let measureFrame: number | undefined;

  function cancelMeasure() {
    if (measureFrame !== undefined) {
      cancelAnimationFrame(measureFrame);
      measureFrame = undefined;
    }
  }

  function clear() {
    cancelMeasure();
    ownsSelection = false;
    selected = undefined;
  }

  function scheduleMeasure() {
    if (measureFrame !== undefined) return;
    measureFrame = requestAnimationFrame(() => {
      measureFrame = undefined;
      measure();
    });
  }

  function measure() {
    const selection = document.getSelection();
    if (
      !root ||
      selecting ||
      !selection?.rangeCount ||
      selection.isCollapsed ||
      !root.contains(selection.anchorNode) ||
      !root.contains(selection.focusNode) ||
      !selection.focusNode
    ) {
      clear();
      return;
    }
    const text = selection.toString();
    if (!text.trim()) {
      clear();
      return;
    }
    ownsSelection = true;

    const endpoint = document.createRange();
    endpoint.setStart(selection.focusNode, selection.focusOffset);
    const rect = endpoint.getClientRects()[0] ?? selection.getRangeAt(0).getBoundingClientRect();
    const visible = root.getBoundingClientRect();
    if (
      rect.bottom < Math.max(0, visible.top) ||
      rect.top > Math.min(innerHeight, visible.bottom)
    ) {
      selected = undefined;
      return;
    }
    const gap = 8;
    const height = toolbar?.offsetHeight ?? 44;
    const edge = gap + (toolbar?.offsetWidth ?? (actions.ask ? 240 : 104)) / 2;
    const anchor =
      visible.width >= 2 * edge
        ? Math.max(visible.left + edge, Math.min(visible.right - edge, rect.left))
        : rect.left;
    const above = rect.top - height - gap;
    const below = rect.bottom + gap;
    const top =
      above >= Math.max(0, visible.top) + gap || below + height + gap > innerHeight ? above : below;

    // A transformed Details dialog, unlike the dock, contains fixed descendants.
    const parent = toolbar?.offsetParent;
    const bounds = parent?.getBoundingClientRect();
    const x = parent && bounds ? bounds.left + parent.clientLeft : 0;
    const y = parent && bounds ? bounds.top + parent.clientTop : 0;
    selected = {
      text,
      left: Math.max(edge, Math.min(innerWidth - edge, anchor)) - x,
      top: Math.max(gap, Math.min(innerHeight - height - gap, top)) - y,
    };
  }

  $effect(() => {
    if (!root) clear();
    return cancelMeasure;
  });

  $effect(() => {
    if (!root || !ownsSelection) return;
    const listeners = new AbortController();
    const { signal } = listeners;
    document.addEventListener("scroll", scheduleMeasure, { capture: true, passive: true, signal });
    window.addEventListener("resize", scheduleMeasure, { signal });
    const observer = new ResizeObserver(scheduleMeasure);
    observer.observe(root);
    if (toolbar) observer.observe(toolbar);
    return () => {
      listeners.abort();
      observer.disconnect();
    };
  });

  function capture(ask?: SelectionActions["ask"]) {
    if (!selected) return;
    if (ask) ask(selected.text);
    else if (!actions.reference(selected.text, description, source)) return;
    document.getSelection()?.removeAllRanges();
    clear();
  }
</script>

<svelte:document
  onselectionchange={scheduleMeasure}
  onpointerdown={(event) => {
    if (event.button === 0 && !toolbar?.contains(event.target as Node)) {
      selecting = true;
      clear();
    }
  }}
  onpointerup={() => {
    selecting = false;
    scheduleMeasure();
  }}
  onpointercancel={() => {
    selecting = false;
    scheduleMeasure();
  }}
/>

{#if selected}
  <div
    bind:this={toolbar}
    role="group"
    aria-label="Selected text"
    class="fixed z-20 flex w-max max-w-[calc(100vw-1rem)] -translate-x-1/2 flex-wrap gap-1"
    style={`left:${selected.left}px;top:${selected.top}px`}
    onpointerdown={(event) => event.preventDefault()}
  >
    <Button size="sm" icon="attach" variant="secondary" onclick={() => capture()}>Reference</Button>
    {#if actions.ask}
      <Button size="sm" icon="send" variant="secondary" onclick={() => capture(actions.ask)}>
        Ask in /btw
      </Button>
    {/if}
  </div>
{/if}
