<script lang="ts">
  import type { Snippet } from "svelte";
  import Alert from "./Alert.svelte";
  import Button from "./Button.svelte";

  // Isolates rendering and $effect failures inside a surface so sibling panels
  // and effects continue flushing cleanly.
  let {
    label,
    resetKey,
    class: extra = "",
    onerror,
    children,
  }: {
    label: string;
    resetKey?: unknown;
    class?: string;
    onerror?: (error: unknown, reset: () => void) => void;
    children: Snippet;
  } = $props();

  let activeReset: (() => void) | undefined;
  let initialized = false;
  let lastResetKey: unknown;

  function report(error: unknown, reset: () => void) {
    activeReset = reset;
    console.error(`[mekugi-webui] ${label} error:`, error);
    onerror?.(error, reset);
  }

  $effect(() => {
    const next = resetKey;
    if (!initialized) {
      initialized = true;
      lastResetKey = next;
      return;
    }
    if (Object.is(next, lastResetKey)) return;
    lastResetKey = next;
    const reset = activeReset;
    activeReset = undefined;
    reset?.();
  });

  function message(error: unknown): string {
    if (error instanceof Error && error.message) return error.message;
    return typeof error === "string" && error ? error : "Unexpected rendering error.";
  }
</script>

<svelte:boundary onerror={report}>
  {@render children()}
  {#snippet failed(error, reset)}
    <div class={["flex flex-col items-start gap-2 p-3", extra]}>
      <Alert>{label} hit an error: {message(error)}</Alert>
      <Button
        variant="quiet"
        size="sm"
        onclick={() => {
          activeReset = undefined;
          reset();
        }}>Retry</Button
      >
    </div>
  {/snippet}
</svelte:boundary>
