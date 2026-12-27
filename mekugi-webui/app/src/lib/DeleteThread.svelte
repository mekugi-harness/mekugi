<script lang="ts" module>
  import { hub, type Machine } from "./hub.svelte";
  export type DeleteTarget = {
    owner: Machine;
    threadId: string;
    title: string;
    agentId?: string;
    agentKind?: "agy" | "gemini" | "acp";
  };
</script>

<script lang="ts">
  import { acp } from "./acp.svelte";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import Dialog from "./ui/Dialog.svelte";

  let { target, onclose }: { target: DeleteTarget; onclose: () => void } = $props();
  const closeOnly = $derived(target.agentKind === "agy" || target.agentKind === "acp");
  let pending = $state(false);
  let error = $state<string>();

  async function confirmDelete() {
    if (pending) return;
    pending = true;
    const { owner, threadId, agentId } = target;
    const state = acp.forMachine(owner.id);
    error = agentId
      ? state
        ? await state.closeSession(agentId, threadId)
        : "Machine disconnected."
      : await hub.deleteThread(owner, threadId);
    pending = false;
    if (!error) onclose();
  }
</script>

<Dialog
  title={closeOnly ? "Close this thread?" : "Delete this thread?"}
  onclose={() => {
    if (!pending) onclose();
  }}
>
  <p class="mb-2 font-medium wrap-anywhere">{target.title}</p>
  <p>
    {#if closeOnly}
      This closes the agent session without deleting its saved history.
    {:else}
      {target.agentId
        ? "This permanently deletes this conversation."
        : "This permanently deletes this thread and any spawned child threads or subagents."}
      This cannot be undone.
    {/if}
  </p>
  {#if error}<Alert class="mt-2">{error}</Alert>{/if}
  <div class="mt-4 flex justify-end gap-2">
    <Button variant="quiet" data-initial-focus disabled={pending} onclick={onclose}>Cancel</Button>
    <Button variant={closeOnly ? "primary" : "danger"} disabled={pending} onclick={confirmDelete}
      >{closeOnly ? (pending ? "Closing…" : "Close") : pending ? "Deleting…" : "Delete"}</Button
    >
  </div>
</Dialog>
