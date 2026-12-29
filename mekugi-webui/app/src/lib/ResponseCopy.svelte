<script lang="ts">
  import { onDestroy } from "svelte";
  import Icon from "./ui/Icon.svelte";
  import { inlineRowAction, rowAction } from "./ui/styles";

  let {
    text,
    variant,
    label: actionLabel,
    copied: copiedMessage,
    resolveText,
  }: {
    text: string;
    variant: "inline" | "inline-end" | "code";
    label?: string;
    copied?: string;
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
        : (actionLabel ?? (variant === "code" ? "Copy code" : "Copy response")),
  );
</script>

{#snippet status()}
  <span
    role="status"
    class={feedback === "failed"
      ? variant === "inline-end"
        ? "ml-1.5 text-small text-negative"
        : "text-small text-negative"
      : "sr-only"}
  >
    {feedback === "copied"
      ? (copiedMessage ?? (variant === "code" ? "Code copied." : "Response copied."))
      : feedback === "failed"
        ? "Could not copy. Select the text and copy it manually, or allow clipboard access and retry."
        : ""}
  </span>
{/snippet}

<button
  type="button"
  class={[
    variant === "inline-end" ? inlineRowAction : rowAction,
    feedback === "failed" ? "text-negative" : "text-muted",
  ]}
  aria-label={label}
  title={label}
  onclick={copy}
>
  <Icon name={icon} size={15} />
</button>
{@render status()}
