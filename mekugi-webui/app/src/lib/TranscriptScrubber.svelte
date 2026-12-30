<script lang="ts">
  import {
    computeScrubberWindow,
    dragDeltaIndex,
    resolveLandmarkIndexById,
    type ScrubberLandmark,
  } from "./transcript-scrubber";

  let {
    landmarks,
    activeIndex = 0,
    activeTimeVisible = false,
    pinned = true,
    previewIndex,
    resolveSnippet,
    onselect,
    onlatest,
  }: {
    landmarks: readonly ScrubberLandmark[];
    activeIndex?: number;
    activeTimeVisible?: boolean;
    pinned?: boolean;
    previewIndex?: number;
    resolveSnippet?: (landmark: ScrubberLandmark) => string;
    onselect: (landmark: ScrubberLandmark, index: number, options: { instant?: boolean }) => void;
    onlatest?: (options?: { instant?: boolean }) => void;
  } = $props();

  const MAX_VISIBLE = 24;
  const LATEST_ID = "__latest__";

  let hostEl = $state<HTMLElement>();
  let trackEl = $state<HTMLElement>();
  let scrubbing = $state(false);
  let hoverIndex = $state<number | undefined>();
  let focused = $state(false);
  let anchorTop = $state<number | undefined>();
  let dragStartY = 0;
  let dragStartIndex = 0;
  let dragStartId: string | undefined;
  let scrubTargetId: string | undefined;

  const latestIndex = $derived(landmarks.length);
  const totalSlots = $derived(landmarks.length + 1);
  const clampedActive = $derived(
    landmarks.length ? Math.max(0, Math.min(landmarks.length - 1, activeIndex)) : 0,
  );
  const displayIndex = $derived(
    previewIndex !== undefined
      ? Math.max(0, Math.min(latestIndex, previewIndex))
      : (hoverIndex ?? clampedActive),
  );
  const totalTurns = $derived(landmarks.reduce((max, item) => Math.max(max, item.turnIndex), 0));
  const isLatestActive = $derived(displayIndex === latestIndex);
  const activeLandmark = $derived(isLatestActive ? undefined : landmarks[displayIndex]);
  const latestTimestamp = $derived(landmarks.at(-1)?.at);
  const showReadout = $derived(
    (isLatestActive || !!activeLandmark) &&
      (previewIndex !== undefined || scrubbing || hoverIndex !== undefined || focused),
  );
  const activeTime = $derived(!showReadout && !activeTimeVisible ? activeLandmark?.at : undefined);
  const activeSnippet = $derived(
    showReadout && !isLatestActive && activeLandmark
      ? resolveSnippet?.(activeLandmark) || activeLandmark.snippet
      : "",
  );

  // Keep the visible tick window anchored to the active/preview landmark so
  // hovering near the edges of a long thread does not shift ticks under the pointer.
  const windowCenter = $derived(
    previewIndex !== undefined
      ? Math.max(0, Math.min(landmarks.length - 1, previewIndex))
      : clampedActive,
  );
  const win = $derived(computeScrubberWindow(landmarks.length, windowCenter, MAX_VISIBLE));
  const visibleTicks = $derived(
    landmarks.slice(win.start, win.end).map((landmark, offset) => {
      const index = win.start + offset;
      const prev = index > 0 ? landmarks[index - 1] : undefined;
      const turnBreak = offset > 0 && landmark.role === "user" && prev?.role === "answer";
      return { landmark, index, turnBreak };
    }),
  );

  $effect(() => {
    if (!showReadout && !activeTime) return;
    void displayIndex;
    void win.start;
    void landmarks.length;
    const host = hostEl;
    if (!host) return;
    const anchor = trackEl?.querySelector<HTMLElement>(`[data-tick-index="${displayIndex}"]`);
    if (!anchor) return;
    const hostRect = host.getBoundingClientRect();
    const anchorRect = anchor.getBoundingClientRect();
    anchorTop = anchorRect.top + anchorRect.height / 2 - hostRect.top;
  });

  function selectIndex(index: number, instant = false) {
    if (!landmarks.length) return;
    const clamped = Math.max(0, Math.min(latestIndex, index));
    if (clamped === latestIndex) {
      if (onlatest) {
        onlatest({ instant });
      } else {
        const last = landmarks[landmarks.length - 1];
        if (last) onselect(last, landmarks.length - 1, { instant });
      }
      return;
    }
    const landmark = landmarks[clamped];
    if (landmark) onselect(landmark, clamped, { instant });
  }

  function targetIdForIndex(index: number): string | undefined {
    return index === latestIndex ? LATEST_ID : landmarks[index]?.id;
  }

  function resolveTargetIndex(id: string | undefined, fallback: number): number {
    if (id === LATEST_ID) return latestIndex;
    return resolveLandmarkIndexById(landmarks, id, Math.min(landmarks.length - 1, fallback));
  }

  function visibleIndexFromClientY(clientY: number, target?: EventTarget | null): number {
    const track = trackEl;
    if (!track || !landmarks.length) return 0;
    if (target instanceof HTMLElement) {
      const hit = target.closest<HTMLElement>("[data-tick-index]");
      if (hit && track.contains(hit) && hit.dataset.tickIndex !== undefined) {
        return Number(hit.dataset.tickIndex);
      }
    }
    const rows = track.querySelectorAll<HTMLElement>("[data-tick-index]");
    let best = clampedActive;
    let bestDist = Infinity;
    for (const row of rows) {
      const rect = row.getBoundingClientRect();
      const dist = Math.abs(clientY - (rect.top + rect.height / 2));
      if (dist < bestDist) {
        bestDist = dist;
        best = Number(row.dataset.tickIndex);
      }
    }
    return best;
  }

  function onPointerDown(event: PointerEvent) {
    if (event.button !== 0 && event.pointerType === "mouse") return;
    const track = trackEl;
    if (!track) return;
    scrubbing = true;
    try {
      track.setPointerCapture(event.pointerId);
    } catch {
      // Synthetic pointer events in tests may not have an active browser pointer ID.
    }
    const idx = visibleIndexFromClientY(event.clientY, event.target);
    dragStartY = event.clientY;
    dragStartIndex = idx;
    dragStartId = targetIdForIndex(idx);
    scrubTargetId = dragStartId;
    hoverIndex = idx;
    selectIndex(idx, true);
  }

  function onPointerMove(event: PointerEvent) {
    if (!scrubbing) {
      hoverIndex = visibleIndexFromClientY(event.clientY, event.target);
      return;
    }
    let idx: number;
    if (landmarks.length > MAX_VISIBLE) {
      dragStartIndex = resolveTargetIndex(dragStartId, dragStartIndex);
      idx = dragDeltaIndex(dragStartIndex, dragStartY, event.clientY, totalSlots);
    } else {
      idx = visibleIndexFromClientY(event.clientY);
    }
    const prevHover = hoverIndex;
    hoverIndex = idx;
    scrubTargetId = targetIdForIndex(idx);
    if (idx !== prevHover) {
      selectIndex(idx, true);
    }
  }

  function finishScrub(event: PointerEvent, commitFlash: boolean) {
    if (!scrubbing) return;
    scrubbing = false;
    const track = trackEl;
    if (track?.hasPointerCapture(event.pointerId)) {
      track.releasePointerCapture(event.pointerId);
    }
    const targetId = scrubTargetId;
    scrubTargetId = undefined;
    dragStartId = undefined;
    if (commitFlash) {
      const targetIndex = resolveTargetIndex(targetId, hoverIndex ?? clampedActive);
      hoverIndex = event.pointerType === "mouse" ? targetIndex : undefined;
      selectIndex(targetIndex, false);
    } else if (event.pointerType !== "mouse") {
      hoverIndex = undefined;
    }
  }

  function onWheel(event: WheelEvent) {
    if (!landmarks.length) return;
    event.preventDefault();
    const step = event.deltaY > 0 ? 1 : -1;
    selectIndex(clampedActive + step, false);
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key === "ArrowUp" || event.key === "k") {
      event.preventDefault();
      selectIndex(clampedActive - 1, false);
    } else if (event.key === "ArrowDown" || event.key === "j") {
      event.preventDefault();
      selectIndex(clampedActive + 1, false);
    } else if (event.key === "Home") {
      event.preventDefault();
      selectIndex(0, false);
    } else if (event.key === "End") {
      event.preventDefault();
      selectIndex(latestIndex, false);
    }
  }
</script>

{#if landmarks.length >= 2}
  <aside
    bind:this={hostEl}
    class="scrubber-host pointer-events-auto absolute top-1/2 left-3 z-20 flex -translate-y-1/2 items-center select-none max-sm:hidden"
    class:interacting={scrubbing}
    aria-label="Message and answer navigator"
    onfocusin={() => (focused = true)}
    onfocusout={(event) => {
      if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
        focused = false;
      }
    }}
  >
    <div class="scrubber-rail" onwheel={onWheel}>
      <div
        bind:this={trackEl}
        class="tick-track"
        role="slider"
        tabindex="0"
        aria-label="Scrub messages and answers"
        aria-orientation="vertical"
        aria-valuemin={1}
        aria-valuemax={totalSlots}
        aria-valuenow={displayIndex + 1}
        aria-valuetext={isLatestActive
          ? `Jump to latest, turn ${totalTurns} of ${totalTurns}`
          : activeLandmark
            ? `${activeLandmark.role === "user" ? "Your message" : "Assistant answer"}, turn ${activeLandmark.turnIndex} of ${totalTurns}${activeLandmark.at ? `, ${activeLandmark.at}` : ""}`
            : undefined}
        onpointerdown={onPointerDown}
        onpointermove={onPointerMove}
        onpointerup={(e) => finishScrub(e, true)}
        onpointercancel={(e) => finishScrub(e, false)}
        onpointerleave={() => {
          if (!scrubbing) hoverIndex = undefined;
        }}
        onkeydown={onKeyDown}
      >
        <div class="tick-list" class:fade-top={win.hasAbove} class:fade-bottom={win.hasBelow}>
          {#each visibleTicks as tick (tick.landmark.id)}
            {@const isActive = tick.index === displayIndex && !isLatestActive}
            {@const isNear = !isLatestActive && Math.abs(tick.index - displayIndex) === 1}
            <div
              class="tick-row"
              class:is-user={tick.landmark.role === "user"}
              class:is-answer={tick.landmark.role === "answer"}
              class:turn-break={tick.turnBreak}
              class:active={isActive}
              class:near={isNear}
              data-tick-index={tick.index}
              data-tick-role={tick.landmark.role}
            ></div>
          {/each}
        </div>

        <div
          class="tick-row is-latest"
          class:is-unpinned={!pinned}
          class:active={isLatestActive}
          data-tick-index={latestIndex}
          data-tick-role="latest"
          title="Jump to latest"
        ></div>
      </div>
    </div>

    {#if activeTime}
      <span
        class="active-time tabular-nums"
        style:top={anchorTop !== undefined ? "0px" : "50%"}
        style:transform={anchorTop !== undefined
          ? `translateY(${anchorTop}px) translateY(-50%)`
          : "translateY(-50%)"}
        aria-hidden="true"
      >
        {activeTime}
      </span>
    {/if}

    {#if showReadout && (isLatestActive || activeLandmark)}
      <div
        class="scrubber-readout"
        style:top={anchorTop !== undefined ? "0px" : "50%"}
        style:transform={anchorTop !== undefined
          ? `translateY(${anchorTop}px) translateY(-50%)`
          : "translateY(-50%)"}
        role="status"
        aria-live="polite"
      >
        {#if isLatestActive}
          <div class="readout-head">
            <span class="readout-role is-latest">
              <span class="role-dot" aria-hidden="true"></span>
              Latest
            </span>
            <span class="readout-meta tabular-nums">
              {#if latestTimestamp}
                <span class="readout-time">{latestTimestamp}</span>
              {/if}
              <span class="readout-turn">Turn {totalTurns}/{totalTurns}</span>
            </span>
          </div>
          <p class="readout-snippet">Jump to the latest message</p>
        {:else if activeLandmark}
          <div class="readout-head">
            <span
              class="readout-role"
              class:is-user={activeLandmark.role === "user"}
              class:is-answer={activeLandmark.role === "answer"}
            >
              <span class="role-dot" aria-hidden="true"></span>
              {activeLandmark.role === "user" ? "You" : "Answer"}
            </span>
            <span class="readout-meta tabular-nums">
              {#if activeLandmark.at}
                <span class="readout-time">{activeLandmark.at}</span>
              {/if}
              <span class="readout-turn">Turn {activeLandmark.turnIndex}/{totalTurns}</span>
            </span>
          </div>
          <p class="readout-snippet">{activeSnippet}</p>
        {/if}
      </div>
    {/if}
  </aside>
{/if}

<style>
  .scrubber-rail {
    width: 32px;
    display: flex;
    flex-direction: column;
    align-items: center;
  }

  .tick-track {
    width: 100%;
    padding: 4px 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    touch-action: none;
    cursor: ns-resize;
    outline: none;
    border-radius: 10px;
    transition: background-color 140ms ease;
  }

  .tick-track:focus-visible {
    background: color-mix(in srgb, var(--active) 55%, transparent);
  }

  .tick-list {
    width: 100%;
    display: flex;
    flex-direction: column;
    align-items: center;
  }

  .tick-list.fade-top {
    mask-image: linear-gradient(to bottom, transparent 0%, black 14%, black 100%);
  }

  .tick-list.fade-bottom {
    mask-image: linear-gradient(to top, transparent 0%, black 14%, black 100%);
  }

  .tick-list.fade-top.fade-bottom {
    mask-image: linear-gradient(to bottom, transparent 0%, black 14%, black 86%, transparent 100%);
  }

  .tick-row {
    width: 100%;
    height: 15px;
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }

  .tick-row.turn-break {
    margin-top: 6px;
  }

  .tick-row::after {
    content: "";
    display: block;
    border-radius: 999px;
    transition:
      width 140ms ease,
      height 140ms ease,
      background-color 140ms ease,
      opacity 140ms ease;
  }

  .tick-row.is-user::after {
    width: 12px;
    height: 2.5px;
    background: var(--primary);
    opacity: 0.85;
  }

  .tick-row.is-answer::after {
    width: 19px;
    height: 2.5px;
    background: color-mix(in srgb, var(--text) 40%, transparent);
    opacity: 0.82;
  }

  .tick-row.near::after,
  .tick-row:hover::after {
    opacity: 1;
  }

  .tick-row.active::after {
    width: 26px;
    height: 3.5px;
    background: var(--working);
    opacity: 1;
  }

  .tick-row.is-latest {
    height: 18px;
    margin-top: 6px;
  }

  .tick-row.is-latest::after {
    width: 14px;
    height: 2.5px;
    background: var(--muted);
    opacity: 0.35;
  }

  .tick-row.is-latest.is-unpinned::after {
    opacity: 0.62;
  }

  .tick-row.is-latest:hover::after,
  .tick-row.is-latest.active::after {
    width: 22px;
    height: 3px;
    background: var(--muted);
    opacity: 0.95;
  }

  .active-time {
    position: absolute;
    left: calc(100% + 6px);
    transform: translateY(-50%);
    font-family: var(--font-mono);
    font-size: 10px;
    line-height: 1;
    color: var(--muted);
    opacity: 0.72;
    white-space: nowrap;
    pointer-events: none;
    will-change: transform;
    transition: transform 90ms ease-out;
  }

  .scrubber-readout {
    position: absolute;
    left: calc(100% + 10px);
    transform: translateY(-50%);
    width: 236px;
    padding: 8px 11px;
    border-radius: 12px;
    background: color-mix(in srgb, var(--popover) 94%, transparent);
    backdrop-filter: blur(18px);
    -webkit-backdrop-filter: blur(18px);
    pointer-events: none;
    will-change: transform;
    transition: transform 90ms ease-out;
  }

  .readout-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-bottom: 3px;
  }

  .readout-role {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
  }

  .readout-role.is-user {
    color: var(--primary);
  }

  .readout-role.is-answer {
    color: var(--live-ink);
  }

  .readout-role.is-latest {
    color: var(--muted);
  }

  .role-dot {
    width: 6px;
    height: 6px;
    border-radius: 999px;
    background: currentColor;
  }

  .readout-meta {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-family: var(--font-mono);
    font-size: 11px;
  }

  .readout-time {
    color: var(--muted);
    font-weight: 500;
  }

  .readout-turn {
    color: var(--working-ink);
    font-weight: 600;
  }

  .readout-snippet {
    font-size: 12px;
    line-height: 1.4;
    color: var(--text);
    display: -webkit-box;
    line-clamp: 2;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
</style>
