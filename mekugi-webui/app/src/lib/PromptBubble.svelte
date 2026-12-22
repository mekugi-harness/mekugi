<script lang="ts">
  import type { DeliveryState, Entry, MessageDelivery } from "./protocol";
  import UserImage from "./UserImage.svelte";
  import Markdown from "./Markdown.svelte";
  import Icon, { type IconName } from "./ui/Icon.svelte";
  import * as Bubble from "./ui/bubble";
  import * as Message from "./ui/message";

  const deliveryLabels: Record<DeliveryState, string> = {
    sending: "Sending",
    sent: "Sent",
    delivered: "Delivered",
    read: "Read",
    failed: "Failed",
  };

  const deliveryIcons: Record<DeliveryState, IconName> = {
    sending: "clock",
    sent: "check",
    delivered: "checkDouble",
    read: "checkDouble",
    failed: "alertCircle",
  };

  let { entry, delivery }: { entry: Entry; delivery?: MessageDelivery } = $props();
</script>

<Message.Root align="end">
  <Message.Content class="w-auto max-w-full gap-1">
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
    {#if delivery}
      <div
        class={[
          "flex items-center justify-end gap-1 text-tiny leading-none select-none",
          delivery.state === "read"
            ? "text-accent-ink"
            : delivery.state === "failed"
              ? "text-negative"
              : "text-muted",
        ]}
        role="status"
        aria-label={delivery.state === "failed" && delivery.error
          ? `${deliveryLabels[delivery.state]}: ${delivery.error}`
          : undefined}
        title={delivery.state === "failed" ? delivery.error : undefined}
        data-delivery-state={delivery.state}
      >
        <span
          class={delivery.state === "sending"
            ? "animate-pulse motion-reduce:animate-none"
            : undefined}
        >
          <Icon name={deliveryIcons[delivery.state]} size={12} />
        </span>
        <span>{deliveryLabels[delivery.state]}</span>
      </div>
    {/if}
  </Message.Content>
</Message.Root>
