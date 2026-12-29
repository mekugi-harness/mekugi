<script lang="ts">
  import ArrowUpRight from "@lucide/svelte/icons/arrow-up-right";
  import ChevronDown from "@lucide/svelte/icons/chevron-down";
  import LoaderCircle from "@lucide/svelte/icons/loader-circle";
  import type { FollowUpActions } from "./protocol";
  import { errorText } from "./transport";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import { followUpChip } from "./ui/styles";

  let {
    group,
    onsend,
    onedit,
  }: {
    group: FollowUpActions;
    onedit: (query: string) => void;
    onsend?: (query: string) => Promise<string | undefined>;
  } = $props();

  let preview = $state<string>();
  let sendingAction = $state<{ label: string; query: string }>();
  let error = $state<string>();
  let failedLabel = $state<string>();

  const sending = $derived(sendingAction !== undefined);
  const previewAction = $derived(
    preview ? group.actions.find((action) => action.query === preview) : undefined,
  );

  function edit(query: string) {
    preview = undefined;
    error = undefined;
    failedLabel = undefined;
    onedit(query);
  }

  async function send(label: string, query: string) {
    if (!onsend || sending) return;
    sendingAction = { label, query };
    error = undefined;
    failedLabel = undefined;
    try {
      const failure = await onsend(query);
      if (failure) {
        error = failure;
        failedLabel = label;
      }
    } catch (failure) {
      error = errorText(failure, true);
      failedLabel = label;
    } finally {
      sendingAction = undefined;
    }
  }
</script>

<div class="col-span-full mt-2 grid min-w-0 gap-2.5">
  {#if group.message}
    <p class="text-base wrap-anywhere">{group.message}</p>
  {/if}
  <div role="group" aria-label="Follow-up actions" class="flex flex-wrap gap-2">
    {#each group.actions as { label, query }}
      {@const direct = label === query}
      {@const expanded = !direct && !!onsend && preview === query}
      {@const activeSending = sendingAction?.query === query}
      <button
        type="button"
        class={followUpChip}
        disabled={!onsend || sending}
        aria-expanded={direct ? undefined : expanded}
        aria-busy={activeSending || undefined}
        title={onsend
          ? direct
            ? "Send reply (Shift-click to edit)"
            : expanded
              ? "Hide reply preview"
              : "Preview reply before sending (Shift-click to edit)"
          : undefined}
        onclick={(event) => {
          if (event.shiftKey) return edit(query);
          error = undefined;
          failedLabel = undefined;
          if (direct) void send(label, query);
          else preview = preview === query ? undefined : query;
        }}
      >
        <span class="wrap-anywhere whitespace-pre-wrap">{label}</span>
        {#if onsend}
          {#if activeSending && direct}
            <LoaderCircle size={15} class="shrink-0 animate-spin text-muted" />
          {:else if direct}
            <ArrowUpRight size={15} class="shrink-0 text-muted" />
          {:else}
            <ChevronDown
              size={15}
              class={["shrink-0 text-muted transition-transform", expanded && "rotate-180"]}
            />
          {/if}
        {/if}
      </button>
    {/each}
  </div>
  {#if onsend && preview}
    {@const query = preview}
    {@const label = previewAction?.label ?? query}
    <div class="flex items-center gap-3 rounded-xl bg-raised p-3 max-sm:flex-col max-sm:items-end">
      <p class="min-w-0 flex-1 wrap-anywhere whitespace-pre-wrap max-sm:w-full">{query}</p>
      <div class="flex shrink-0 items-center gap-2">
        <Button variant="quiet" disabled={sending} onclick={() => edit(query)}>Edit</Button>
        <Button variant="primary" icon="send" disabled={sending} onclick={() => send(label, query)}
          >{sendingAction?.query === query ? "Sending…" : "Send"}</Button
        >
      </div>
    </div>
  {/if}
  {#if error}
    <Alert>{failedLabel ? `${failedLabel}: ${error}` : error}</Alert>
  {/if}
</div>
