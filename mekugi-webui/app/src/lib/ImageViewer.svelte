<script lang="ts">
  import type { Snippet } from "svelte";
  import * as Dialog from "./ui/dialog";
  let { url, label, children }: { url: string; label: string; children: Snippet } = $props();
</script>

<Dialog.Root>
  <Dialog.Trigger
    class="block max-w-full cursor-zoom-in rounded-control focus-visible:ring-2 focus-visible:ring-ring"
    aria-label={`Open ${label}`}
    title={label}
  >
    {@render children()}
  </Dialog.Trigger>
  <Dialog.Content
    aria-describedby={undefined}
    class="w-fit min-w-[min(16rem,96vw)] max-w-[96vw] bg-surface p-1 pt-11 max-sm:top-1/2 max-sm:bottom-auto max-sm:left-1/2 max-sm:w-fit max-sm:max-w-[96vw] max-sm:-translate-x-1/2 max-sm:-translate-y-1/2 max-sm:rounded-xl max-sm:pb-1"
  >
    <Dialog.Title class="absolute top-3 right-12 left-4 truncate text-body">{label}</Dialog.Title>
    <img
      src={url}
      alt={label}
      class="mx-auto max-h-[calc(90dvh-3rem)] max-w-[calc(96vw-0.5rem)] rounded-control object-contain"
    />
  </Dialog.Content>
</Dialog.Root>
