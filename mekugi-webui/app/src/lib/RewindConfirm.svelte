<script lang="ts">
  import type { RewindPreview, RewindSelection } from "./semantic.svelte";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import Dialog from "./ui/Dialog.svelte";

  let {
    label,
    preview,
    busy = false,
    pending = false,
    failure,
    onapply,
    oncancel,
    onclose,
  }: {
    label: string;
    preview?: RewindPreview;
    busy?: boolean;
    pending?: boolean;
    failure?: string;
    onapply: (selection: RewindSelection) => void;
    oncancel: () => void;
    onclose: () => void;
  } = $props();

  const tasks = $derived(preview?.taskFiles);
  const consent = $derived(tasks ? { expectedTaskFiles: tasks } : {});
</script>

<Dialog
  title="Rewind this thread?"
  onclose={() => {
    if (!pending) onclose();
  }}
>
  <p class="wrap-anywhere">{label}</p>
  <p class="mt-2 text-muted">
    This removes the selected message and everything after it from this thread.
  </p>
  {#if failure}
    <Alert class="mt-3 wrap-anywhere">{failure}</Alert>
  {:else if preview?.taskReason}
    <Alert class="mt-3 wrap-anywhere">{preview.taskReason}</Alert>
  {:else if tasks}
    <dl class="mt-4 grid grid-cols-[auto_1fr] gap-x-3 gap-y-2">
      {#each tasks.restore as name (name)}
        <dt class="font-medium">Restore</dt>
        <dd class="font-mono wrap-anywhere">{name}</dd>
      {/each}
      {#each tasks.delete as name (name)}
        <dt class="font-medium text-negative">Delete</dt>
        <dd class="font-mono wrap-anywhere text-negative">{name}</dd>
      {/each}
    </dl>
    {#if preview?.changeIds.length}
      <p class="mt-3 text-muted">Both choices restore task files.</p>
    {:else if preview?.reason}
      <p class="mt-3 text-muted">{preview.reason}</p>
    {/if}
  {:else if !preview}
    <div
      role="status"
      aria-label="Checking captured edits"
      class="mt-3 h-5 w-2/3 rounded-control bg-raised motion-safe:animate-pulse"
    ></div>
  {:else if preview.reason}
    <p class="mt-2 text-muted">{preview.reason}</p>
  {/if}
  {#if busy}
    <p class="mt-2 text-muted" role="status">Wait for the thread to be idle.</p>
  {/if}
  <div class="mt-4 flex flex-wrap justify-end gap-2 max-sm:grid max-sm:grid-cols-1">
    <Button variant="quiet" data-initial-focus disabled={pending} onclick={oncancel}>
      {tasks || preview?.taskReason || failure ? "Cancel" : "Back"}
    </Button>
    {#if preview && !failure}
      {#if preview.taskReason}
        <Button
          variant="danger"
          class="h-auto whitespace-normal"
          disabled={busy || pending}
          onclick={() => onapply({ leaveTaskFilesAlone: true })}
        >
          Rewind without changing task files
        </Button>
      {:else}
        <Button variant="quiet" disabled={busy || pending} onclick={() => onapply(consent)}>
          {tasks ? "Keep workspace edits" : "Keep edits"}
        </Button>
        {#if preview.changeIds.length}
          {@const expectedChangeIds = preview.changeIds}
          <Button
            variant="danger"
            disabled={busy || pending}
            onclick={() => onapply({ ...consent, expectedChangeIds })}
          >
            {tasks ? "Revert workspace edits" : "Revert edits"}
          </Button>
        {/if}
      {/if}
    {/if}
  </div>
</Dialog>
