<script lang="ts">
  // Accessible vertical resize handle that doubles as the 1px seam between
  // adjacent panes. Pointer dragging uses pointer capture; keyboard arrows
  // adjust width in steps; double-click or Home/End/0 reset or jump to bounds.
  let {
    label,
    side,
    value,
    min,
    max,
    onresize,
    onreset,
    class: extra = "",
  }: {
    label: string;
    side: "left" | "right";
    value: number;
    min: number;
    max: number;
    onresize: (width: number) => void;
    onreset: () => void;
    class?: string;
  } = $props();

  let dragging = $state(false);
  let startX = 0;
  let startWidth = 0;
  let pointerId: number | null = null;

  function clamp(width: number): number {
    return Math.round(Math.min(max, Math.max(min, width)));
  }

  function clearBodyLock() {
    document.body.style.cursor = "";
    document.body.style.userSelect = "";
  }

  $effect(() => {
    return () => {
      if (dragging) clearBodyLock();
    };
  });

  function onpointerdown(event: PointerEvent) {
    if (event.button !== 0) return;
    event.preventDefault();
    const target = event.currentTarget as HTMLElement;
    pointerId = event.pointerId;
    startX = event.clientX;
    startWidth = value;
    dragging = true;
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
    target.setPointerCapture?.(event.pointerId);
  }

  function onpointermove(event: PointerEvent) {
    if (!dragging || event.pointerId !== pointerId) return;
    const delta = side === "left" ? event.clientX - startX : startX - event.clientX;
    onresize(clamp(startWidth + delta));
  }

  function finishDrag(event: PointerEvent) {
    if (!dragging || event.pointerId !== pointerId) return;
    const target = event.currentTarget as HTMLElement;
    if (target.hasPointerCapture?.(event.pointerId)) {
      target.releasePointerCapture(event.pointerId);
    }
    dragging = false;
    pointerId = null;
    clearBodyLock();
  }

  function onkeydown(event: KeyboardEvent) {
    const step = event.shiftKey ? 48 : 16;
    if (event.key === "ArrowLeft") {
      event.preventDefault();
      onresize(clamp(value + (side === "left" ? -step : step)));
    } else if (event.key === "ArrowRight") {
      event.preventDefault();
      onresize(clamp(value + (side === "left" ? step : -step)));
    } else if (event.key === "Home") {
      event.preventDefault();
      onresize(min);
    } else if (event.key === "End") {
      event.preventDefault();
      onresize(max);
    } else if (event.key === "0" || event.key === "Enter") {
      event.preventDefault();
      onreset();
    }
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
  role="separator"
  aria-orientation="vertical"
  aria-label={label}
  aria-valuenow={Math.round(value)}
  aria-valuemin={Math.round(min)}
  aria-valuemax={Math.round(max)}
  tabindex="0"
  data-dragging={dragging ? "true" : undefined}
  title={label + " (double-click to reset)"}
  class={[
    "pane-resizer relative z-10 w-px flex-none cursor-col-resize bg-rule outline-none select-none touch-none",
    extra,
  ]}
  {onpointerdown}
  {onpointermove}
  onpointerup={finishDrag}
  onpointercancel={finishDrag}
  ondblclick={onreset}
  {onkeydown}
></div>

<style>
  .pane-resizer::before {
    content: "";
    position: absolute;
    inset-block: 0;
    inset-inline: -4px;
  }

  .pane-resizer::after {
    content: "";
    position: absolute;
    inset-block: 0;
    left: 50%;
    width: 3px;
    transform: translateX(-50%);
    background-color: transparent;
    transition: background-color 120ms ease;
    pointer-events: none;
  }

  .pane-resizer:hover::after {
    background-color: color-mix(in srgb, var(--mk-strong) 28%, transparent);
  }

  .pane-resizer:focus-visible::after,
  .pane-resizer[data-dragging="true"]::after {
    background-color: var(--accent);
  }
</style>
