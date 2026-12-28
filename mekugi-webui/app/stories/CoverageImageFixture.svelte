<script lang="ts">
  import { onMount } from "svelte";
  import { Stream, streams } from "../src/lib/stream.svelte";
  import Markdown from "../src/lib/Markdown.svelte";
  import UserImage from "../src/lib/UserImage.svelte";

  let {
    state: imageState,
    markdown,
    small = false,
  }: {
    state: "ready" | "loading" | "missing" | "invalid";
    small?: boolean;
    markdown?: string;
  } = $props();
  const stream = new Stream();
  let mounted = $state(false);
  const preview = document.createElement("canvas");
  preview.width = 96;
  preview.height = 64;
  const draw = preview.getContext("2d");
  if (!draw) throw new Error("Fixture image could not be drawn.");
  draw.fillStyle = "#b3d5ef";
  draw.fillRect(0, 0, preview.width, preview.height);
  draw.fillStyle = "#315a83";
  draw.fillRect(8, 8, 80, 12);
  draw.fillRect(8, 27, 51, 8);
  draw.fillRect(8, 42, 64, 8);
  const data = Uint8Array.from(atob(preview.toDataURL("image/png").split(",")[1]), (byte) =>
    byte.charCodeAt(0),
  );
  const png = new Blob([data], { type: "image/png" });

  stream.image = async () => {
    if (imageState === "loading") return new Promise(() => {});
    if (imageState === "missing") throw new Error("This attached image was not retained.");
    if (imageState === "invalid") return new Blob(["invalid image fixture"], { type: "image/png" });
    return png;
  };
  stream.markdownImage = async (path) => {
    if (path.endsWith("demo.webm"))
      return (await fetch(new URL("./demo.webm", import.meta.url))).blob();
    if (path.endsWith("missing.mp4")) throw new Error("Unavailable");
    if (path.endsWith("missing.png")) throw new Error("Unavailable");
    return png;
  };
  onMount(() => {
    const previous = streams.current;
    streams.current = stream;
    mounted = true;
    return () => {
      streams.current = previous;
    };
  });
</script>

<div class="p-4">
  {#if mounted}
    {#if markdown}
      <Markdown text={markdown} itemId="screenshot-reply" />
    {:else}
      {#key imageState}<UserImage
          entry={{ itemId: "image-fixture" }}
          image="synthetic-fixture.png"
          index={0}
          label="Attached image preview"
          {small}
        />{/key}
    {/if}
  {/if}
</div>
