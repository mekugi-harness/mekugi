<script lang="ts">
  import { onMount } from "svelte";
  import type { Machine } from "./hub.svelte";
  import type { TurnsPage } from "./protocol";
  import RewindConfirm from "./RewindConfirm.svelte";
  import { semantic, type RewindPreview, type RewindSelection } from "./semantic.svelte";
  import { itemToEntry } from "./stream.svelte";
  import { errorText } from "./transport";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import Dialog from "./ui/Dialog.svelte";

  let {
    machine,
    thread,
    busy,
    onclose,
  }: {
    machine: Machine;
    thread: string;
    busy: boolean;
    onclose: () => void;
  } = $props();

  type Target = { turnId: string; itemId: string | null; label: string };
  let targets = $state<Target[]>([]);
  let chosen = $state<Target>();
  let preview = $state<RewindPreview>();
  let nextCursor = $state<string | null>(null);
  let loading = $state(false);
  let pending = $state(false);
  let failure = $state<string>();
  const lifetime = new AbortController();
  let previewRequest: AbortController | undefined;

  onMount(() => {
    void load(null);
    return () => lifetime.abort();
  });

  async function load(cursor: string | null) {
    loading = true;
    failure = undefined;
    try {
      const page = await machine.request<TurnsPage>(
        "thread/turns/list",
        { threadId: thread, sortDirection: "desc", itemsView: "full", limit: 20, cursor },
        { signal: lifetime.signal },
      );
      for (const turn of page.data) {
        if (turn.status === "inProgress") continue;
        let first = true;
        for (const item of turn.items) {
          if (item.type !== "userMessage") continue;
          if (!first && !item.id) continue;
          const itemId = first ? null : item.id;
          first = false;
          const entry = itemToEntry({ ...item, spilledPath: null }, 0, 0, turn.id);
          const label = (entry?.text ?? "").replace(/\s+/g, " ").trim();
          targets.push({
            turnId: turn.id,
            itemId,
            label: label || "User message (no text)",
          });
        }
      }
      nextCursor = page.nextCursor;
    } catch (err) {
      if (!lifetime.signal.aborted) failure = errorText(err, true);
    } finally {
      loading = false;
    }
  }

  async function choose(target: Target) {
    previewRequest = new AbortController();
    const signal = AbortSignal.any([lifetime.signal, previewRequest.signal]);
    chosen = target;
    failure = undefined;
    try {
      const result = await machine.request<RewindPreview>(
        "thread/revert/preview",
        { threadId: thread, beforeTurnId: target.turnId, beforeItemId: target.itemId },
        { signal },
      );
      if (!signal.aborted) preview = result;
    } catch (err) {
      if (!signal.aborted) failure = errorText(err, true);
    }
  }

  async function apply(selection: RewindSelection) {
    if (!chosen || !preview || pending || busy || failure) return;
    pending = true;
    failure = undefined;
    const err = await semantic.revert(machine, thread, chosen.turnId, chosen.itemId, selection);
    pending = false;
    if (err) failure = err;
    else onclose();
  }
</script>

{#if chosen}
  <RewindConfirm
    label={chosen.label}
    {preview}
    {busy}
    {pending}
    {failure}
    onapply={apply}
    oncancel={() => {
      previewRequest?.abort();
      chosen = undefined;
      preview = undefined;
      failure = undefined;
    }}
    {onclose}
  />
{:else}
  <Dialog title="Rewind before a user message" {onclose}>
    <ul class="-mx-1 grid max-h-[min(26rem,50dvh)] gap-1 overflow-y-auto overscroll-contain p-1">
      {#each targets as target (`${target.turnId}:${target.itemId ?? ""}`)}
        <li>
          <Button
            variant="quiet"
            class="h-auto w-full justify-start wrap-anywhere whitespace-normal text-left"
            disabled={busy}
            onclick={() => choose(target)}>{target.label}</Button
          >
        </li>
      {/each}
    </ul>
    {#if loading}
      <p class="text-small text-muted" role="status">Loading user messages…</p>
    {:else if nextCursor}
      <Button variant="quiet" class="mt-2" onclick={() => load(nextCursor)}>Earlier messages</Button
      >
    {:else if !targets.length && !failure}
      <p class="text-small text-muted">No user messages available to rewind.</p>
    {/if}
    {#if busy}<p class="mt-2 text-small text-muted" role="status">
        Wait for the thread to be idle.
      </p>{/if}
    {#if failure}<Alert class="mt-2">{failure}</Alert>{/if}
  </Dialog>
{/if}
