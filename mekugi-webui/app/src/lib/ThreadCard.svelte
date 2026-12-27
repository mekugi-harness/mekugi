<script module lang="ts">
  import { fromStore, readable } from "svelte/store";

  // Only sleeping cards subscribe. Keep list ages on the sidebar's minute clock.
  const clock = fromStore(
    readable(0, (set) => {
      const tick = () => set(Math.floor(Date.now() / 1000));
      tick();
      const timer = setInterval(tick, 1000);
      return () => clearInterval(timer);
    }),
  );
</script>

<script lang="ts">
  import AgyMark from "./AgyMark.svelte";
  import Archive from "@lucide/svelte/icons/archive";
  import Bell from "@lucide/svelte/icons/bell";
  import EllipsisVertical from "@lucide/svelte/icons/ellipsis-vertical";
  import Folder from "@lucide/svelte/icons/folder";
  import Laptop from "@lucide/svelte/icons/laptop";
  import LoaderCircle from "@lucide/svelte/icons/loader-circle";
  import MoonStar from "@lucide/svelte/icons/moon-star";
  import Pin from "@lucide/svelte/icons/pin";
  import PinOff from "@lucide/svelte/icons/pin-off";
  import Trash2 from "@lucide/svelte/icons/trash-2";
  import { basename, date, duration, statusText } from "./format";
  import { activity, threadName, updateAge } from "./listings";
  import Mark from "./Mark.svelte";
  import Path from "./Path.svelte";
  import type { Listed } from "./protocol";
  import * as DropdownMenu from "./ui/dropdown-menu";

  let {
    thread,
    project,
    machine,
    backend,
    href,
    current,
    now,
    wakeAt,
    pinned = false,
    unread = false,
    onnavigate,
    onpin,
    onarchive,
    ondelete,
  }: {
    thread: Listed;
    project?: string;
    machine: string;
    backend?: { kind: "mekugi" | "agy" | "gemini" | "acp"; label?: string };
    href?: string;
    current: boolean;
    now: number;
    wakeAt?: number;
    pinned?: boolean;
    unread?: boolean;
    onnavigate: () => void;
    onpin?: () => void;
    onarchive?: () => void;
    ondelete?: () => void;
  } = $props();

  const hasActions = $derived(!!(onpin || onarchive || ondelete));
  const name = $derived(threadName(thread));
  const mark = $derived.by(() => {
    const label = basename(thread.workspace ?? "");
    if (!label) return;
    let hash = 0;
    for (const char of label) hash = (Math.imul(hash, 37) + char.charCodeAt(0)) >>> 0;
    return { initials: Array.from(label.toUpperCase()).slice(0, 2).join(""), tone: hash % 3 };
  });
  const updated = $derived(thread.updated ? `Updated ${date(thread.updated)}` : undefined);
  const sleeping = $derived(href && activity(thread) === "idle" ? wakeAt : undefined);
  const remaining = $derived(sleeping == null ? 0 : sleeping - clock.current);
  const countdown = $derived(
    remaining <= 0 ? "Due" : remaining < 60 ? `${remaining}s` : duration(remaining * 1000),
  );
  const description = $derived(
    [
      name,
      thread.workspace || "No workspace",
      backend && backend.kind !== "mekugi" ? backend.label || backend.kind : undefined,
      machine,
      updated,
      pinned ? "Pinned" : undefined,
      unread ? "Unread" : undefined,
      sleeping != null
        ? `Sleeping · Wake-up ${remaining > 0 ? "in " + countdown : "due"}`
        : href
          ? statusText(thread.status)
          : "Offline",
    ]
      .filter(Boolean)
      .join("\n"),
  );
</script>

<div
  class="navigation-row navigation-thread group relative"
  aria-disabled={!href || undefined}
  data-current={current || undefined}
  data-pinned={pinned || undefined}
  data-unread={unread || undefined}
>
  <a
    class="thread-link block"
    {href}
    aria-current={current ? "page" : undefined}
    aria-disabled={!href || undefined}
    aria-label={description}
    title={description}
    onclick={href
      ? (event) => {
          if (!event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey) onnavigate();
        }
      : undefined}
  >
    <span class="metadata" class:pr-6={hasActions} class:touch-actions={hasActions}>
      {#if mark}
        <span class="monogram" data-tone={mark.tone} aria-hidden="true">{mark.initials}</span>
      {:else}
        <Folder aria-hidden="true" />
      {/if}
      <Path path={project || "No workspace"} title={thread.workspace} />
      {#if pinned}
        <Pin aria-hidden="true" class="ml-auto size-3 shrink-0 text-muted" />
      {/if}
      {#if thread.updated}
        <span class={[pinned ? "shrink-0" : "ml-auto shrink-0", "tabular-nums"]} title={updated}
          >{updateAge(thread.updated, now)}</span
        >
      {/if}
    </span>
    <span class={["thread-title block truncate", unread && "pr-4"]}>{name}</span>
    <span class="metadata">
      {#if backend && backend.kind !== "mekugi"}
        <span
          class="inline-flex shrink-0 items-center text-muted"
          title={backend.label ??
            (backend.kind === "agy" ? "Antigravity" : backend.kind === "gemini" ? "Gemini" : "ACP")}
        >
          <AgyMark size={14} kind={backend.kind} />
        </span>
      {:else if backend?.kind === "mekugi"}
        <span class="inline-flex shrink-0 items-center" title={backend.label ?? "Mekugi"}>
          <Mark size={14} />
        </span>
      {:else}
        <Laptop aria-hidden="true" />
      {/if}
      <span class="truncate">{machine}</span>
      {#if href && activity(thread) === "attention"}
        <Bell
          aria-hidden="true"
          class={thread.status.alert ? "ml-auto text-negative" : "ml-auto text-working-ink"}
        />
      {:else if href && thread.status.running}
        <LoaderCircle aria-hidden="true" class="ml-auto text-positive motion-safe:animate-spin" />
      {:else if sleeping != null}
        <span class="ml-auto inline-flex shrink-0 items-center gap-1 text-working-ink tabular-nums">
          <MoonStar aria-hidden="true" />
          {countdown}
        </span>
      {/if}
    </span>
  </a>
  {#if hasActions}
    <div class="thread-actions">
      <DropdownMenu.Root>
        <DropdownMenu.Trigger>
          {#snippet child({ props })}
            <button
              type="button"
              {...props}
              class="thread-menu-trigger inline-flex size-5 items-center justify-center rounded-sm text-muted transition-colors hover:bg-active hover:text-ink focus-visible:opacity-100 aria-expanded:bg-active aria-expanded:text-ink aria-expanded:opacity-100"
              aria-label="Thread actions for {name}"
              title="More actions"
            >
              <EllipsisVertical size="0.875rem" strokeWidth={1.75} aria-hidden="true" />
            </button>
          {/snippet}
        </DropdownMenu.Trigger>
        <DropdownMenu.Content align="end" sideOffset={4} collisionPadding={8} class="w-40">
          {#if onpin}
            <DropdownMenu.Item class="gap-2" onSelect={onpin}>
              {#if pinned}
                <PinOff size="0.875rem" strokeWidth={1.65} aria-hidden="true" />
                <span>Unpin</span>
              {:else}
                <Pin size="0.875rem" strokeWidth={1.65} aria-hidden="true" />
                <span>Pin</span>
              {/if}
            </DropdownMenu.Item>
          {/if}
          {#if onarchive && href}
            <DropdownMenu.Item class="gap-2" onSelect={onarchive}>
              <Archive size="0.875rem" strokeWidth={1.65} aria-hidden="true" />
              <span>Archive</span>
            </DropdownMenu.Item>
          {/if}
          {#if ondelete && href}
            {#if onpin || onarchive}
              <DropdownMenu.Separator />
            {/if}
            <DropdownMenu.Item
              class="gap-2 text-negative data-[highlighted]:text-negative"
              onSelect={ondelete}
            >
              <Trash2 size="0.875rem" strokeWidth={1.65} aria-hidden="true" />
              <span>Delete</span>
            </DropdownMenu.Item>
          {/if}
        </DropdownMenu.Content>
      </DropdownMenu.Root>
    </div>
  {/if}
  {#if unread}
    <span
      class="unread-dot pointer-events-none absolute top-1/2 size-2 translate-x-1/2 -translate-y-1/2 rounded-full bg-accent"
      role="img"
      aria-label="Unread"
      title="Unread"
    ></span>
  {/if}
</div>

<style>
  .navigation-thread {
    --inset: 0.625rem;
    --icon-center: calc(var(--inset) + 0.4375rem);
    --metadata-center: calc(0.5625rem + 1.0625rem / 2);
    padding: 0.5625rem var(--inset);
    border-radius: 0.5625rem;
    color: var(--mk-ink);
  }

  .navigation-thread[data-current] {
    background-color: var(--mk-current);
  }

  .thread-link {
    text-decoration: none;
    color: var(--mk-ink);
  }

  .thread-actions {
    position: absolute;
    top: calc(var(--metadata-center) - 0.625rem);
    right: calc(var(--icon-center) - 0.625rem);
    display: flex;
    align-items: center;
  }

  .unread-dot {
    right: var(--icon-center);
  }

  @media (hover: none), (width < 40rem) {
    .thread-actions {
      top: 0;
      right: 0;
    }
    .thread-menu-trigger {
      min-width: 44px;
      min-height: 44px;
      position: relative;
    }
    .thread-menu-trigger :global(svg) {
      position: absolute;
      right: var(--inset);
      top: calc(var(--metadata-center) - 0.4375rem);
    }
    .metadata.touch-actions {
      padding-right: 2.5rem;
    }
  }

  .thread-menu-trigger {
    opacity: 0.72;
  }

  .navigation-thread:hover .thread-menu-trigger,
  .navigation-thread:focus-within .thread-menu-trigger {
    opacity: 1;
  }

  .metadata {
    display: flex;
    align-items: center;
    gap: 0.375rem;
    font-size: 0.75rem;
    line-height: 1.0625rem;
    color: var(--mk-meta);
  }

  .metadata :global(svg) {
    width: 0.875rem;
    height: 0.875rem;
    flex: none;
    stroke-width: 1.65;
  }

  .thread-title {
    margin: 0.1875rem 0;
    font-size: 0.9375rem;
    line-height: 1.3125rem;
    font-weight: 450;
  }

  [data-current] .thread-title {
    font-weight: 530;
    color: var(--mk-strong);
  }

  .monogram {
    flex: none;
    display: grid;
    place-items: center;
    width: 1.0625rem;
    height: 1.0625rem;
    border-radius: 0.3125rem;
    font-size: 0.625rem;
    font-weight: 620;
    background: var(--mk-sky-bg);
    color: var(--mk-sky);
    overflow: hidden;
  }

  .monogram[data-tone="1"] {
    background: var(--mk-warm-bg);
    color: var(--mk-warm);
  }

  .monogram[data-tone="2"] {
    background: color-mix(in srgb, var(--mk-focus) 16%, transparent);
    color: var(--mk-focus);
  }
</style>
