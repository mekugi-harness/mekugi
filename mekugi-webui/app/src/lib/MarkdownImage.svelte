<script lang="ts">
  import { Skeleton } from "./ui/skeleton";
  import ImageViewer from "./ImageViewer.svelte";
  import type { MarkdownImages } from "./markdown";
  import { streams } from "./stream.svelte";

  let {
    imageStream,
    source,
    label,
    itemId,
    onclose,
    linked = false,
  }: {
    imageStream?: () => MarkdownImages;
    source: string;
    label: string;
    itemId?: string;
    onclose?: () => void;
    linked?: boolean;
  } = $props();
  const remote = $derived(/^https?:\/\//i.test(source));
  let url = $state<string>();
  let failed = $state(false);

  $effect(() => {
    const controller = new AbortController();
    let objectURL: string | undefined;
    url = undefined;
    failed = false;
    void (imageStream?.() ?? streams.current)
      .markdownImage(source, itemId, controller.signal)
      .then((blob) => {
        if (!controller.signal.aborted) url = objectURL = URL.createObjectURL(blob);
      })
      .catch(() => {
        if (!controller.signal.aborted) failed = true;
      });
    return () => {
      controller.abort();
      if (objectURL) URL.revokeObjectURL(objectURL);
    };
  });
</script>

{#snippet preview()}
  {#if url && !failed}
    <img
      src={url}
      alt={label}
      class="my-2 block max-h-[70dvh] max-w-full rounded-card object-contain"
      onerror={() => (failed = true)}
    />
  {:else if failed}
    <span role="status" class="text-muted">Image unavailable · {label}</span>
  {:else}
    <Skeleton aria-label={label} class="h-32 w-64 max-w-full" />
  {/if}
{/snippet}

{#if linked}
  {@render preview()}
{:else if remote}
  <a href={source} target="_blank" rel="noopener noreferrer">{@render preview()}</a>
{:else if !url || failed}
  {@render preview()}
{:else if onclose}
  <ImageViewer {url} {label} {onclose} />
{:else}
  <ImageViewer {url} {label}>{@render preview()}</ImageViewer>
{/if}
