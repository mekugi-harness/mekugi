<script lang="ts">
  import AssistantMarkdown from "../src/lib/AssistantMarkdown.svelte";
  import Button from "../src/lib/ui/Button.svelte";
  import * as Message from "../src/lib/ui/message";
  import Tag from "../src/lib/ui/Tag.svelte";
  import type { AnswerFrame } from "./mortgage";

  let { frames }: { frames: AnswerFrame[] } = $props();
  let position = $state(0);
  const index = $derived(position < frames.length ? position : 0);
  const current = $derived(frames[index]);
  const last = $derived(index === frames.length - 1);
</script>

<main class="mx-auto grid max-w-3xl grid-cols-1 gap-4 p-4 sm:p-7">
  <header class="flex items-center justify-between gap-3">
    <div class="flex min-w-0 items-center gap-2" aria-live="polite" aria-atomic="true">
      {#if frames.length > 1}
        <Tag>{index + 1} / {frames.length}</Tag>
      {/if}
      <h1 class="font-medium text-muted">{current.label}</h1>
    </div>
    {#if frames.length > 1}
      <Button
        variant="quiet"
        icon={last ? "restart" : "forward"}
        onclick={() => (position = last ? 0 : index + 1)}
      >
        {last ? "Restart" : "Next"}
      </Button>
    {/if}
  </header>
  <Message.Root>
    <Message.Content class="document text-base leading-[1.5625]">
      <AssistantMarkdown
        itemId={current.itemId}
        text={current.text}
        ui={current.ui}
        streaming={current.streaming}
        codeHeaders={!current.streaming}
      />
    </Message.Content>
  </Message.Root>
</main>
