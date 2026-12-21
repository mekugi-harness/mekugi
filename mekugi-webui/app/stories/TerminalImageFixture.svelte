<script lang="ts">
  import TerminalFrame from "./TerminalFrame.svelte";
  import imagePreview from "./terminal/image-preview.json";

  type Mode = "native-hidpi" | "comparison" | "composer";

  let { mode = "native-hidpi" }: { mode?: Mode } = $props();

  const hiDPI = imagePreview.frames.find((entry) => entry.id === "native-hidpi");
  const legacy = imagePreview.frames.find((entry) => entry.id === "legacy-384x160");
  const composer = imagePreview.frames.find((entry) => entry.id === "composer-native");
</script>

<main class="mx-auto max-w-7xl space-y-5 p-5 sm:p-7">
  {#if mode === "comparison" && legacy && hiDPI}
    <header class="space-y-1">
      <p class="text-sm text-muted">
        Terminal renderer · real Kitty APC PNG output vs. legacy 384×160 pipeline
      </p>
      <h1 class="text-xl font-semibold">HiDPI Kitty vs. Legacy Inline Image Preview</h1>
    </header>
    <div class="grid gap-6 xl:grid-cols-2">
      <section class="min-w-0 space-y-2" aria-label="Legacy preview">
        <div class="space-y-0.5">
          <h2 class="text-base font-semibold">{legacy.title}</h2>
          <p class="text-sm text-muted">{legacy.subtitle}</p>
        </div>
        <TerminalFrame frame={legacy} theme="dark" />
      </section>
      <section class="min-w-0 space-y-2" aria-label="HiDPI Kitty preview">
        <div class="space-y-0.5">
          <h2 class="text-base font-semibold">{hiDPI.title}</h2>
          <p class="text-sm text-muted">{hiDPI.subtitle}</p>
        </div>
        <TerminalFrame frame={hiDPI} theme="dark" />
      </section>
    </div>
  {:else if mode === "composer" && composer}
    <header class="space-y-1">
      <p class="text-sm text-muted">Terminal renderer · {composer.subtitle}</p>
      <h1 class="text-xl font-semibold">{composer.title}</h1>
    </header>
    <section class="min-w-0 space-y-2" aria-label="Composer thumbnails">
      <TerminalFrame frame={composer} theme="dark" />
    </section>
  {:else if hiDPI}
    <header class="space-y-1">
      <p class="text-sm text-muted">Terminal renderer · {hiDPI.subtitle}</p>
      <h1 class="text-xl font-semibold">{hiDPI.title}</h1>
    </header>
    <section class="min-w-0 space-y-2" aria-label="HiDPI Kitty preview">
      <TerminalFrame frame={hiDPI} theme="dark" />
    </section>
  {:else}
    <p role="alert">The terminal image preview fixture is unavailable.</p>
  {/if}
</main>
