<script lang="ts">
  import CircleHelp from "@lucide/svelte/icons/circle-question-mark";
  import ShieldCheck from "@lucide/svelte/icons/shield-check";
  import type { AttentionItem } from "./attention";
  import Button from "./ui/Button.svelte";
  import { floating } from "./ui/styles";

  let { item, paused }: { item: AttentionItem; paused: boolean } = $props();
  let dismissed = $state(false);
  let card = $state<HTMLElement>();

  // Leave the sidebar indicator alone: dismissing a toast is not an answer.
  $effect(() => {
    if (!card || paused) return;
    const node = card;
    let timer: ReturnType<typeof setTimeout>;
    function expire() {
      if (node.matches(":hover, :focus-within")) timer = setTimeout(expire, 15000);
      else dismissed = true;
    }
    // Give each request time on screen, even after a background tab or a
    // long stack kept it out of sight.
    const observer = new IntersectionObserver(([entry]) => {
      clearTimeout(timer);
      if (entry.isIntersecting) timer = setTimeout(expire, 15000);
    });
    observer.observe(node);
    return () => {
      clearTimeout(timer);
      observer.disconnect();
    };
  });
</script>

{#if !dismissed}
  {@const Icon = item.kind === "question" ? CircleHelp : ShieldCheck}
  <article bind:this={card} class="pointer-events-auto mt-2 flex items-start gap-1 p-1 {floating}">
    <a
      class="flex min-w-0 flex-1 gap-2.5 rounded-control px-2 py-2.5 wrap-anywhere hover:bg-hover focus-visible:bg-hover"
      href={item.href}
      onclick={() => (dismissed = true)}
    >
      <Icon size="1.125rem" class="mt-0.5 shrink-0 text-accent" aria-hidden="true" />
      <span class="min-w-0">
        <span class="font-semibold underline underline-offset-2">{item.title}</span>
        <span class="text-muted"> · {item.machine}</span>
        <span class="block">{item.label}{item.detail ? ": " + item.detail : ""}</span>
      </span>
    </a>
    <Button
      variant="quiet"
      icon="close"
      label="Dismiss notification"
      onclick={() => (dismissed = true)}
    />
  </article>
{/if}
