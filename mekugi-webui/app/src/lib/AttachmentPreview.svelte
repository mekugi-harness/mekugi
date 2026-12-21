<script lang="ts">
  import ImageViewer from "./ImageViewer.svelte";
  import type { AttachmentPathTarget } from "./attachments";
  let { file, path, target }: { file?: File; path?: string; target?: AttachmentPathTarget } =
    $props();
  let url = $state<string>();
  let failed = $state(false);

  $effect(() => {
    const controller = new AbortController();
    let preview: string | undefined;
    url = undefined;
    failed = false;

    if (file) {
      url = preview = URL.createObjectURL(file);
    } else if (path && target) {
      void target.machine
        .resource<Blob>(
          "attachment-image",
          { thread: target.thread, body: { path, workspace: target.workspace } },
          { signal: controller.signal },
        )
        .then((result) => {
          if (controller.signal.aborted) return;
          url = preview = URL.createObjectURL(result);
        })
        .catch(() => {
          if (controller.signal.aborted) return;
          failed = true;
        });
    }
    return () => {
      controller.abort();
      if (preview) URL.revokeObjectURL(preview);
    };
  });
</script>

{#if failed}
  <span
    class="flex size-16 shrink-0 items-center justify-center text-center text-small leading-tight"
    role="status">Preview unavailable</span
  >
{:else if url}
  <ImageViewer {url} label={file?.name ?? path ?? "Image"}>
    <img
      src={url}
      alt={`Preview of ${file?.name ?? path}`}
      width="64"
      height="64"
      class="size-16 rounded-control object-cover"
      onerror={() => {
        failed = true;
      }}
    />
  </ImageViewer>
{:else if file || (target && path)}
  <span
    class="flex size-16 shrink-0 items-center justify-center text-center text-small leading-tight"
    role="status"
    aria-label="Loading preview"
  ></span>
{/if}
