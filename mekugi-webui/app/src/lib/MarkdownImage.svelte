<script lang="ts">
  import Dialog from "./ui/Dialog.svelte";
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
  const videoPath = $derived(/\.(mp4|webm)(?:[?#]|$)/i.test(source));
  let video = $state(false);
  let visible = $state(false);
  let url = $state<string>();

  // Preload only near the viewport: the authenticated POST fetches the whole blob.
  function observe(node: HTMLElement) {
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (!entry?.isIntersecting) return;
        visible = true;
        observer.disconnect();
      },
      { rootMargin: "400px" },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }
  let failed = $state(false);

  $effect(() => {
    if (videoPath && !onclose && !visible) return;
    const controller = new AbortController();
    let objectURL: string | undefined;
    url = undefined;
    failed = false;
    void (imageStream?.() ?? streams.current)
      .markdownImage(source, itemId, controller.signal)
      .then((blob) => {
        if (controller.signal.aborted) return;
        video = blob.type.startsWith("video/");
        url = objectURL = URL.createObjectURL(blob);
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
  {#if video && url && !failed}
    <!-- svelte-ignore a11y_media_has_caption (transcript files have no separate caption track) -->
    <video
      src={url}
      controls
      playsinline
      preload="metadata"
      aria-label={label}
      width="960"
      height="540"
      class="my-2 block h-auto max-h-[70dvh] max-w-full rounded-card object-contain"
      onerror={() => (failed = true)}
    ></video>
  {:else if url && !failed}
    <img
      src={url}
      alt={label}
      class="my-2 block max-h-[70dvh] max-w-full rounded-card object-contain"
      onerror={() => (failed = true)}
    />
  {:else if failed}
    <span role="status" class="text-muted"
      >{video || videoPath ? "Video" : "Image"} unavailable · {label}</span
    >
  {:else}
    <Skeleton aria-label={label} class="h-32 w-64 max-w-full" />
  {/if}
{/snippet}

{#if onclose && (video || videoPath)}
  <Dialog title={label.split("/").at(-1) || label} {onclose} wide>
    {@render preview()}
  </Dialog>
{:else if videoPath && !visible}
  <span class="block" {@attach observe}>
    <Skeleton aria-label={label} class="aspect-video w-full max-w-[960px]" />
  </span>
{:else if video && url && !failed}
  {@render preview()}
{:else if linked}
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
