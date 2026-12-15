<script lang="ts">
  import { onDestroy } from "svelte";
  import Button from "./ui/Button.svelte";
  import Icon from "./ui/Icon.svelte";
  import { articleAction, rowAction } from "./ui/styles";

  // The inline transcript action and the labeled dock action share feedback.
  let {
    text,
    variant = "dock",
    resolveText,
  }: {
    text: string;
    variant?: "dock" | "inline" | "code";
    resolveText?: () => Promise<string>;
  } = $props();
  let feedback = $state<"copied" | "failed">();
  let reset: ReturnType<typeof setTimeout>;
  onDestroy(() => clearTimeout(reset));

  async function copy() {
    clearTimeout(reset);
    try {
      if (resolveText) {
        // Start the write during the gesture; WebKit permits the payload itself
        // to resolve asynchronously through ClipboardItem.
        await navigator.clipboard.write([
          new ClipboardItem({
            "text/plain": resolveText().then((body) => new Blob([body], { type: "text/plain" })),
          }),
        ]);
      } else await navigator.clipboard.writeText(text);
      feedback = "copied";
    } catch {
      feedback = "failed";
    }
    reset = setTimeout(() => (feedback = undefined), feedback === "failed" ? 5000 : 1500);
  }
  const icon = $derived(feedback === "copied" ? "check" : feedback === "failed" ? "close" : "copy");
  const label = $derived(
    feedback === "copied"
      ? "Copied"
      : feedback === "failed"
        ? "Copy failed"
        : variant === "code"
          ? "Copy code"
          : "Copy response",
  );
</script>

{#snippet status()}
  <p role="status" class={feedback === "failed" ? "text-small text-negative" : "sr-only"}>
    {feedback === "copied"
      ? variant === "code"
        ? "Code copied."
        : "Response copied."
      : feedback === "failed"
        ? "Could not copy. Select the text and copy it manually, or allow clipboard access and retry."
        : ""}
  </p>
{/snippet}

{#if variant !== "dock"}
  <button
    type="button"
    class={[
      variant === "inline" ? rowAction : articleAction,
      feedback === "failed" ? "text-negative" : "text-muted",
    ]}
    aria-label={label}
    title={label}
    onclick={copy}
  >
    <Icon name={icon} size={15} />
    {#if variant === "code"}Copy code{/if}
  </button>
  {@render status()}
{:else}
  <div class="mt-1 flex flex-wrap items-center gap-2">
    <Button
      variant={feedback === "failed" ? "quiet-danger" : "quiet"}
      size="sm"
      {icon}
      {label}
      class={feedback
        ? ""
        : "opacity-0 group-hover/entry:opacity-100 focus-visible:opacity-100 touch:opacity-100"}
      onclick={copy}
    />
    {@render status()}
  </div>
{/if}
