<script lang="ts">
  import ArrowUpRight from "@lucide/svelte/icons/arrow-up-right";
  import type { FollowUpActions } from "./protocol";
  import { errorText } from "./transport";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import { followUpChip } from "./ui/styles";

  let {
    group,
    onsend,
  }: {
    group: FollowUpActions;
    onsend?: (query: string) => Promise<string | undefined>;
  } = $props();

  let preview = $state<string>();
  let sending = $state(false);
  let error = $state<string>();

  async function send(query: string) {
    if (!onsend || sending) return;
    sending = true;
    error = undefined;
    try {
      error = await onsend(query);
    } catch (failure) {
      error = errorText(failure, true);
    } finally {
      sending = false;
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
      <button
        type="button"
        class={followUpChip}
        disabled={!onsend || sending}
        aria-expanded={direct ? undefined : !!onsend && preview === query}
        onclick={() => {
          error = undefined;
          if (direct) void send(query);
          else preview = preview === query ? undefined : query;
        }}
      >
        <span class="wrap-anywhere whitespace-pre-wrap">{label}</span>
        {#if onsend}<ArrowUpRight size={15} class="shrink-0 text-muted" />{/if}
      </button>
    {/each}
  </div>
  {#if onsend && preview}
    {@const query = preview}
    <div class="flex items-center gap-3 rounded-xl bg-raised p-3 max-sm:flex-col max-sm:items-end">
      <p class="min-w-0 flex-1 wrap-anywhere whitespace-pre-wrap max-sm:w-full">{query}</p>
      <Button variant="primary" icon="send" disabled={sending} onclick={() => send(query)}
        >Send</Button
      >
    </div>
  {/if}
  {#if error}<Alert>{error}</Alert>{/if}
</div>
