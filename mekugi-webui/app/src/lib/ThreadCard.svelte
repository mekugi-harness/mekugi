<script lang="ts">
  import Bell from "@lucide/svelte/icons/bell";
  import Folder from "@lucide/svelte/icons/folder";
  import Laptop from "@lucide/svelte/icons/laptop";
  import LoaderCircle from "@lucide/svelte/icons/loader-circle";
  import { basename, date, statusText } from "./format";
  import { activity, threadName, updateAge } from "./listings";
  import Path from "./Path.svelte";
  import type { Listed } from "./protocol";

  let {
    thread,
    project,
    machine,
    href,
    current,
    now,
    onnavigate,
  }: {
    thread: Listed;
    project?: string;
    machine: string;
    href?: string;
    current: boolean;
    now: number;
    onnavigate: () => void;
  } = $props();

  const name = $derived(threadName(thread));
  const mark = $derived.by(() => {
    const label = basename(thread.workspace ?? "");
    if (!label) return;
    let hash = 0;
    for (const char of label) hash = (Math.imul(hash, 37) + char.charCodeAt(0)) >>> 0;
    return { initials: Array.from(label.toUpperCase()).slice(0, 2).join(""), tone: hash % 3 };
  });
  const updated = $derived(thread.updated ? `Updated ${date(thread.updated)}` : undefined);
  const description = $derived(
    [
      name,
      thread.workspace || "No workspace",
      machine,
      updated,
      href ? statusText(thread.status) : "Offline",
    ]
      .filter(Boolean)
      .join("\n"),
  );
</script>

<a
  class="navigation-row navigation-thread"
  {href}
  aria-current={current ? "page" : undefined}
  aria-disabled={!href || undefined}
  aria-label={description}
  title={description}
  onclick={href ? onnavigate : undefined}
>
  <span class="metadata">
    {#if mark}
      <span class="monogram" data-tone={mark.tone} aria-hidden="true">{mark.initials}</span>
    {:else}
      <Folder aria-hidden="true" />
    {/if}
    <Path path={project || "No workspace"} title={thread.workspace} />
    {#if thread.updated}
      <span class="ml-auto shrink-0 tabular-nums" title={updated}
        >{updateAge(thread.updated, now)}</span
      >
    {/if}
  </span>
  <span class="thread-title block truncate">{name}</span>
  <span class="metadata">
    <Laptop aria-hidden="true" />
    <span class="truncate">{machine}</span>
    {#if href && activity(thread) === "attention"}
      <Bell
        aria-hidden="true"
        class={thread.status.alert ? "ml-auto text-negative" : "ml-auto text-working-ink"}
      />
    {:else if href && thread.status.running}
      <LoaderCircle aria-hidden="true" class="ml-auto text-positive motion-safe:animate-spin" />
    {/if}
  </span>
</a>

<style>
  .navigation-thread {
    display: block;
    padding: 0.5625rem 0.625rem;
    border-radius: 0.5625rem;
    text-decoration: none;
    color: var(--mk-ink);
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

  [aria-current] .thread-title {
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
