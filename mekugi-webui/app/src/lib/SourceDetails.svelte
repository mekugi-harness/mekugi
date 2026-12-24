<script lang="ts">
  import ImageViewer from "./ImageViewer.svelte";
  import ResponseCopy from "./ResponseCopy.svelte";
  import { SvelteSet } from "svelte/reactivity";
  import type { FunctionCallOutputBody } from "@codex-protocol/FunctionCallOutputBody";
  import type { SourceAcquisitionResult } from "@codex-protocol/SourceAcquisitionResult";
  import type { SourceReceipt } from "@codex-protocol/v2/SourceReceipt";
  import { uploadLimit } from "./attachments";

  type Source = SourceReceipt | SourceAcquisitionResult;
  let { sources, output }: { sources: Source[]; output?: FunctionCallOutputBody } = $props();
  const failedImages = new SvelteSet<Source>();

  // Encode a referenced output just once per inspection. Indices never leave
  // this event, even when two receipts share a reference or a file ID.
  const details = $derived.by(() => {
    const encoded = new Map<number | null, Uint8Array>();
    const encoder = new TextEncoder();
    const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
    const unavailable = { note: "Attachment content unavailable." };
    return sources.map((source): { text?: string; image?: string; note?: string } => {
      const content = source.content;
      if (source.diagnostic != null || ("success" in source && !source.success))
        return { note: source.diagnostic || unavailable.note };
      if (!content) return unavailable;
      if (content.type === "preview") {
        if (typeof content.text !== "string" || !Number.isInteger(content.bytes))
          return unavailable;
        const size = encoder.encode(content.text).length;
        if (size > content.bytes || (!size && content.bytes)) return unavailable;
        return {
          text: content.text,
          note: !size
            ? "Empty attachment (0 bytes)."
            : size < content.bytes
              ? `Preview · ${size} of ${content.bytes} bytes`
              : undefined,
        };
      }
      const part = Array.isArray(output) && content.part != null ? output[content.part] : undefined;
      if (content.type === "image") {
        if (part?.type !== "input_image" || !("image_url" in part)) return unavailable;
        const image = part.image_url;
        const header = /^data:(image\/(?:png|jpeg|gif|webp));base64,/.exec(image);
        if (
          !header ||
          image.length <= header[0].length ||
          image.length - header[0].length > 4 * Math.ceil(uploadLimit / 3)
        )
          return unavailable;
        return { image, note: [header[1], part.detail].filter(Boolean).join(" · ") };
      }
      const text =
        content.part === null && typeof output === "string"
          ? output
          : part?.type === "input_text"
            ? part.text
            : undefined;
      if (text == null) return unavailable;
      let bytes = encoded.get(content.part);
      if (!bytes) {
        bytes = encoder.encode(text);
        encoded.set(content.part, bytes);
      }
      const { start, end } = content;
      if (
        !Number.isInteger(start) ||
        !Number.isInteger(end) ||
        start < 0 ||
        end < start ||
        end > bytes.length
      )
        return unavailable;
      if (start === end) return { note: "Empty attachment (0 bytes)." };
      try {
        return { text: decoder.decode(bytes.subarray(start, end)) };
      } catch {
        return unavailable;
      }
    });
  });
</script>

<ul class="grid gap-3">
  {#each sources as source, index (source)}
    {@const detail = details[index]}
    <li class="min-w-0">
      <code class="wrap-anywhere">{source.reference}</code>
      {#if detail.note}
        <p class="text-muted">{detail.note}</p>
      {/if}
      {#if detail.text}
        <div class="relative">
          <div class="pointer-events-none sticky top-0 z-10 flex h-0 justify-end">
            <div class="pointer-events-auto flex items-center gap-1 rounded-control bg-surface/90">
              <ResponseCopy text={detail.text} variant="code" />
            </div>
          </div>
          <pre
            class="min-h-7 overflow-auto pr-9 text-code max-sm:min-h-11 max-sm:pr-12 pointer-coarse:min-h-11 pointer-coarse:pr-12">{detail.text}</pre>
        </div>
      {:else if failedImages.has(source)}
        <p class="text-muted">Image unavailable.</p>
      {:else if detail.image}
        <ImageViewer url={detail.image} label={source.reference}>
          <img
            src={detail.image}
            alt={source.reference}
            loading="lazy"
            class="max-h-96 max-w-full object-contain"
            onerror={() => failedImages.add(source)}
          /></ImageViewer
        >
      {/if}
    </li>
  {:else}
    <li class="text-muted">Attachment content unavailable.</li>
  {/each}
</ul>
