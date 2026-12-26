<script lang="ts">
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";

  let { error = $bindable(), focus }: { error?: string; focus: () => void } = $props();
</script>

<div class="flex items-center justify-between gap-2">
  <Alert class="min-w-0 wrap-anywhere">{error}</Alert>
  <Button
    variant="quiet"
    size="sm"
    icon="close"
    label="Dismiss error"
    onclick={() => {
      error = undefined;
      focus();
    }}
  />
</div>
