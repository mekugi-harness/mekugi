<script lang="ts">
  import AgyMark from "./AgyMark.svelte";
  import Mark from "./Mark.svelte";
  import { Skeleton } from "./ui/skeleton";

  import type { SidebarUsageState } from "./usage";

  let {
    usage,
    now = Date.now(),
  }: {
    usage?: SidebarUsageState;
    now?: number;
  } = $props();

  const providers = $derived(
    (usage?.providers ?? []).filter((provider) => provider.loading || provider.windows.length > 0),
  );
  const showSkeleton = $derived(Boolean(usage?.loading && !providers.length));
  const visible = $derived(showSkeleton || providers.length > 0);

  const count = $derived(providers.length);
  let index = $state(0);
  let hovered = $state(false);
  let opened = $state(false);
  const expanded = $derived(count > 1 && (hovered || opened));
  const active = $derived(index < count ? index : 0);

  $effect(() => {
    if (count < 2 || expanded) return;
    const timer = setInterval(() => {
      index = (active + 1) % count;
    }, 5000);
    return () => clearInterval(timer);
  });

  function clampPercent(value: number): number {
    if (!Number.isFinite(value)) return 0;
    return Math.min(100, Math.max(0, Math.round(value)));
  }

  function formatResetShort(
    resetsAt: number | null | undefined,
    currentMs: number,
  ): string | undefined {
    if (resetsAt == null || !Number.isFinite(resetsAt)) return undefined;
    const diffSec = Math.max(0, Math.round(resetsAt - currentMs / 1000));
    if (diffSec < 60) return "<1m";
    const mins = Math.floor(diffSec / 60);
    if (mins < 60) return `${mins}m`;
    const hours = Math.floor(mins / 60);
    const remMins = mins % 60;
    if (hours < 24) return remMins ? `${hours}h ${remMins}m` : `${hours}h`;
    const days = Math.floor(hours / 24);
    const remHours = hours % 24;
    return remHours ? `${days}d ${remHours}h` : `${days}d`;
  }

  function tone(left: number): "danger" | "warn" | "normal" {
    if (left <= 5) return "danger";
    if (left <= 20) return "warn";
    return "normal";
  }
</script>

{#if visible}
  <section
    aria-label="Usage limits"
    onpointerenter={(event) => (hovered = event.pointerType === "mouse")}
    onpointerleave={() => (hovered = false)}
    class={[
      "navigation-divider -mx-2 shrink-0 overflow-y-auto overscroll-contain border-t px-2.5 py-2",
      expanded ? "max-h-[55%]" : "max-h-[34%]",
    ]}
  >
    {#if showSkeleton}
      <div
        class="grid gap-1.5 rounded-card bg-raised/70 px-2.5 py-2"
        aria-label="Loading usage limits"
      >
        <div class="flex items-center justify-between gap-2">
          <Skeleton class="h-3.5 w-16" />
          <Skeleton class="size-3.5 rounded-full" />
        </div>
        <div class="flex items-center gap-2">
          <Skeleton class="h-3 w-10" />
          <Skeleton class="h-1.5 flex-1 rounded-full" />
          <Skeleton class="h-3 w-7" />
          <Skeleton class="h-3 w-10" />
        </div>
        <div class="flex items-center gap-2">
          <Skeleton class="h-3 w-10" />
          <Skeleton class="h-1.5 flex-1 rounded-full" />
          <Skeleton class="h-3 w-7" />
          <Skeleton class="h-3 w-10" />
        </div>
      </div>
    {:else}
      <div
        class={[
          "relative grid",
          expanded ? "gap-1.5" : "gap-2 rounded-card bg-raised/70 px-2.5 py-2",
        ]}
      >
        {#each providers as provider, i (provider.id)}
          {@const hasAnyReset = provider.windows.some(
            (w) => w.resetsAt != null && Number.isFinite(w.resetsAt),
          )}
          <div
            class={[
              expanded && "rounded-card bg-raised/70 px-2.5 py-2",
              provider.stale && "opacity-65",
              !expanded && "col-start-1 row-start-1",
              !expanded && i !== active && "invisible",
            ]}
            aria-hidden={!expanded && i !== active}
            aria-label={`${provider.label} usage`}
          >
            <div class="mb-1.5 flex items-center justify-between gap-2">
              <span class="min-w-0 truncate text-small font-medium text-ink">{provider.label}</span>
              <span class="flex shrink-0 items-center gap-1.5">
                {#if provider.stale}
                  <span class="text-[0.6875rem] text-muted">last known</span>
                {/if}
                {#if provider.kind === "codex"}
                  <Mark size={14} />
                {:else}
                  <AgyMark size={14} kind={provider.kind} />
                {/if}
              </span>
            </div>
            {#if provider.loading && !provider.windows.length}
              <div class="grid gap-1.5" aria-label={`Loading ${provider.label} usage`}>
                <div class="flex items-center gap-2">
                  <Skeleton class="h-3 w-10" />
                  <Skeleton class="h-1.5 flex-1 rounded-full" />
                  <Skeleton class="h-3 w-7" />
                </div>
                <div class="flex items-center gap-2">
                  <Skeleton class="h-3 w-10" />
                  <Skeleton class="h-1.5 flex-1 rounded-full" />
                  <Skeleton class="h-3 w-7" />
                </div>
              </div>
            {:else}
              <ul class="grid gap-1">
                {#each provider.windows as win (win.label)}
                  {@const used = clampPercent(win.usedPercent)}
                  {@const left = 100 - used}
                  {@const level = tone(left)}
                  {@const resetText = formatResetShort(win.resetsAt, now)}
                  <li
                    class={[
                      "grid items-center gap-1.5 text-small",
                      hasAnyReset
                        ? "grid-cols-[2.75rem_minmax(0,1fr)_2.125rem_auto]"
                        : "grid-cols-[2.75rem_minmax(0,1fr)_2.125rem]",
                    ]}
                  >
                    <span class="truncate text-muted">{win.label}</span>
                    <span
                      class="relative h-1.5 min-w-0 overflow-hidden rounded-full bg-active"
                      role="progressbar"
                      aria-label={`${provider.label} ${win.label} remaining`}
                      aria-valuenow={left}
                      aria-valuemin={0}
                      aria-valuemax={100}
                    >
                      <span
                        class={[
                          "block h-full rounded-full transition-[width]",
                          level === "danger"
                            ? "bg-negative"
                            : level === "warn"
                              ? "bg-working"
                              : "bg-muted/75",
                        ]}
                        style={`width: ${left}%`}
                      ></span>
                    </span>
                    <span
                      class={[
                        "text-right tabular-nums",
                        level === "danger"
                          ? "font-medium text-negative"
                          : level === "warn"
                            ? "font-medium text-working-ink"
                            : "text-ink",
                      ]}
                    >
                      {left}%
                    </span>
                    {#if hasAnyReset}
                      <span
                        class="min-w-10 text-right text-[0.75rem] whitespace-nowrap text-muted tabular-nums"
                      >
                        {resetText ?? ""}
                      </span>
                    {/if}
                  </li>
                {/each}
              </ul>
            {/if}
          </div>
        {/each}
        {#if count > 1}
          {#if !expanded}
            <div
              class="flex justify-center gap-1"
              role="img"
              aria-label={`Provider ${active + 1} of ${count}`}
            >
              {#each providers as provider, i (provider.id)}
                <span class={["size-1 rounded-full", i === active ? "bg-ink" : "bg-muted/40"]}
                ></span>
              {/each}
            </div>
          {/if}
          <button
            type="button"
            aria-label="Show all usage limits"
            aria-expanded={expanded}
            class="absolute inset-0 rounded-card outline-none focus-visible:bg-active/30"
            onclick={() => (opened = !hovered && !opened)}
            onblur={() => (opened = false)}
            onkeydown={(event) => {
              if (event.key === "Escape") opened = false;
            }}
          ></button>
        {/if}
      </div>
    {/if}
  </section>
{/if}
