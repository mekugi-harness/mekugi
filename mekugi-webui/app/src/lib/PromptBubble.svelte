<script lang="ts">
  import type { Entry } from "./protocol";
  import UserImage from "./UserImage.svelte";
  import Markdown from "./Markdown.svelte";
  import * as Bubble from "./ui/bubble";
  import * as Message from "./ui/message";

  let { entry }: { entry: Entry } = $props();
</script>

<Message.Root align="end">
  <Message.Content class="w-auto max-w-full">
    <Bubble.Root align="end" variant="secondary" class="max-w-full">
      <Bubble.Content
        class="rounded-[1.03rem] rounded-br-[0.32rem] border-0 bg-prompt px-3.5 py-2.5 text-base leading-[1.5625] text-ink"
      >
        <Message.Header class="sr-only"
          >You{#if entry.turn}, Turn {entry.turn}{/if}</Message.Header
        >
        {#if entry.images?.length}<div class="mb-3 flex flex-wrap gap-2">
            {#each entry.images as image, index (`${image}:${index}`)}<UserImage
                {entry}
                {image}
                {index}
              />{/each}
          </div>{/if}
        <Markdown text={entry.text ?? ""} spans={entry.spans} itemId={entry.itemId} userMessage />
      </Bubble.Content>
    </Bubble.Root>
  </Message.Content>
</Message.Root>
