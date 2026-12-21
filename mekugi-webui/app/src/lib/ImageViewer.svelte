<script lang="ts">
  import type { Snippet } from "svelte";
  import * as Dialog from "./ui/dialog";
  let {
    url,
    label,
    children,
    onclose,
  }: { url: string; label: string; children?: Snippet; onclose?: () => void } = $props();
  let open = $state(false);
  $effect(() => {
    if (!children) open = true;
  });
  let scale = $state(1);
  let x = $state(0);
  let y = $state(0);

  function reset() {
    scale = 1;
    x = y = 0;
  }

  function gestures(frame: HTMLElement) {
    const points = new Map<number, PointerEvent>();
    function move(dx: number, dy: number) {
      const limitX = (frame.clientWidth * (scale - 1)) / 2;
      const limitY = (frame.clientHeight * (scale - 1)) / 2;
      x = Math.max(-limitX, Math.min(limitX, x + dx));
      y = Math.max(-limitY, Math.min(limitY, y + dy));
    }
    function zoom(factor: number, at?: { clientX: number; clientY: number }) {
      const box = frame.getBoundingClientRect();
      const next = Math.min(12, Math.max(1, scale * factor));
      const change = 1 - next / scale;
      const px = at ? at.clientX - box.left - box.width / 2 : 0;
      const py = at ? at.clientY - box.top - box.height / 2 : 0;
      scale = next;
      move((px - x) * change, (py - y) * change);
    }
    const listeners = new AbortController();
    const { signal } = listeners;
    frame.addEventListener(
      "wheel",
      (event) => {
        event.preventDefault();
        const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? frame.clientHeight : 1;
        zoom(Math.exp(-event.deltaY * unit * (event.ctrlKey ? 0.01 : 0.002)), event);
      },
      { passive: false, signal },
    );
    frame.addEventListener(
      "pointerdown",
      (event) => {
        if (event.button !== 0 || points.size === 2) return;
        frame.setPointerCapture(event.pointerId);
        points.set(event.pointerId, event);
      },
      { signal },
    );
    frame.addEventListener(
      "pointermove",
      (event) => {
        const prev = points.get(event.pointerId);
        if (!prev) return;
        points.set(event.pointerId, event);
        const other = [...points.values()].find((p) => p.pointerId !== event.pointerId);
        if (other) {
          const distance = (p: PointerEvent) =>
            Math.hypot(p.clientX - other.clientX, p.clientY - other.clientY);
          const before = distance(prev);
          if (before) zoom(distance(event) / before, other);
        } else move(event.clientX - prev.clientX, event.clientY - prev.clientY);
      },
      { signal },
    );
    frame.addEventListener("lostpointercapture", (event) => points.delete(event.pointerId), {
      signal,
    });
    frame.addEventListener("dblclick", reset, { signal });
    frame.closest('[role="dialog"]')?.addEventListener(
      "keydown",
      (event) => {
        if (!(event instanceof KeyboardEvent) || event.metaKey || event.ctrlKey || event.altKey)
          return;
        switch (event.key) {
          case "ArrowLeft":
            move(40, 0);
            break;
          case "ArrowRight":
            move(-40, 0);
            break;
          case "ArrowUp":
            move(0, 40);
            break;
          case "ArrowDown":
            move(0, -40);
            break;
          case "+":
          case "=":
            zoom(1.25);
            break;
          case "-":
            zoom(0.8);
            break;
          case "0":
            reset();
            break;
          default:
            return;
        }
        event.preventDefault();
      },
      { signal },
    );
    const observer = new ResizeObserver(() => move(0, 0));
    observer.observe(frame);
    return {
      destroy() {
        observer.disconnect();
        listeners.abort();
        reset();
      },
    };
  }
</script>

<Dialog.Root
  bind:open
  onOpenChangeComplete={(value) => {
    if (!value) onclose?.();
  }}
>
  {#if children}
    <Dialog.Trigger
      class="block max-w-full cursor-zoom-in rounded-control focus-visible:ring-2 focus-visible:ring-ring"
      aria-label={`Open ${label}`}
      title={label}
    >
      {@render children()}
    </Dialog.Trigger>
  {/if}
  <Dialog.Content
    aria-describedby={undefined}
    class="w-fit min-w-[min(16rem,96vw)] max-w-[96vw] bg-surface p-1 pt-11 max-sm:top-1/2 max-sm:bottom-auto max-sm:left-1/2 max-sm:w-fit max-sm:max-w-[96vw] max-sm:-translate-x-1/2 max-sm:-translate-y-1/2 max-sm:rounded-xl max-sm:pb-1"
  >
    <Dialog.Title class="absolute top-3 right-12 left-4 truncate text-body">{label}</Dialog.Title>
    <div
      use:gestures
      class={[
        "mx-auto w-fit touch-none overflow-hidden rounded-control select-none",
        scale > 1 && "cursor-grab active:cursor-grabbing",
      ]}
    >
      <img
        draggable="false"
        style:transform={`translate(${x}px, ${y}px) scale(${scale})`}
        src={url}
        alt={label}
        class="mx-auto max-h-[calc(90dvh-3rem)] max-w-[calc(96vw-0.5rem)] rounded-control object-contain"
      />
    </div>
  </Dialog.Content>
</Dialog.Root>
