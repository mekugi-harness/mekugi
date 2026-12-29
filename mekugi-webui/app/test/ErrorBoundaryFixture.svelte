<script lang="ts">
  import DraftField from "../src/lib/DraftField.svelte";
  import ProcessCommand from "../src/lib/ProcessCommand.svelte";
  import ErrorBoundary from "../src/lib/ui/ErrorBoundary.svelte";
  import EffectBoom from "./EffectBoom.svelte";

  let {
    boom = false,
    resetKey = "thread-1",
    placeholder = "Message main…",
    command = "echo hello world",
  }: {
    boom?: boolean;
    resetKey?: string;
    placeholder?: string;
    command?: string;
  } = $props();

  let draft = $state("");
  let items = $state([]);
</script>

<div class="grid gap-3">
  <ErrorBoundary label="Transcript" {resetKey}>
    <EffectBoom {boom} />
  </ErrorBoundary>
  <ErrorBoundary label="Thread docks" {resetKey}>
    <ProcessCommand {command} />
  </ErrorBoundary>
  <ErrorBoundary label="Composer" {resetKey}>
    <DraftField
      id="boundary-draft"
      label="Message main"
      class="min-h-11"
      bind:value={draft}
      bind:items
      disabled={false}
      {placeholder}
      onkeydown={() => {}}
    />
  </ErrorBoundary>
</div>
