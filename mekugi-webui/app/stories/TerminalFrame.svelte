<script lang="ts" module>
  export type TerminalImagePlacement = {
    x: number;
    y: number;
    columns: number;
    rows: number;
    dataUrl: string;
    alt?: string;
    pixelWidth?: number;
    pixelHeight?: number;
  };
  export type TerminalFrameData = {
    columns: number;
    rows: readonly string[];
    images?: readonly TerminalImagePlacement[];
  };
</script>

<script lang="ts">
  import { Terminal } from "@xterm/xterm";
  import "@xterm/xterm/css/xterm.css";

  let {
    frame,
    theme,
  }: {
    frame: TerminalFrameData;
    theme: "dark" | "light";
  } = $props();
  let host = $state<HTMLDivElement>();
  let renderedText = $state<string>();
  let panelWidth = $state(0);
  let screenBox = $state<{ left: number; top: number; cellW: number; cellH: number }>();
  const fontSize = $derived(
    panelWidth
      ? Math.max(10, Math.min(14, Math.floor((panelWidth - 24) / (frame.columns * 0.6))))
      : 14,
  );

  $effect(() => {
    const surface = host;
    if (!surface) return;
    const { columns, rows } = frame;
    const light = theme === "light";
    const size = fontSize;
    let disposed = false;
    let terminal: Terminal | undefined;
    renderedText = undefined;
    screenBox = undefined;
    // The Latin webfont omits box drawing and prompt symbols. Load both
    // faces before xterm measures its cells, including in interactive stories.
    const fontFamily = '"JetBrains Mono Variable", "Terminal Symbols", monospace';
    void document.fonts.load(size + "px " + fontFamily, "M─❯").then(() => {
      if (disposed) return;
      terminal = new Terminal({
        cols: columns,
        rows: rows.length,
        fontSize: size,
        fontFamily,
        cursorBlink: false,
        disableStdin: true,
        scrollback: 0,
        theme: light
          ? { background: "#fafafa", foreground: "#24262c" }
          : { background: "#111318", foreground: "#e4e6eb" },
      });
      terminal.open(surface);
      terminal.write(
        rows.map((row, index) => "\x1b[" + (index + 1) + ";1H" + row + "\x1b[0m").join("") +
          "\x1b[?25l",
        () => {
          if (disposed || !terminal) return;
          const screen = terminal.buffer.active;
          renderedText = Array.from({ length: rows.length }, (_, index) =>
            screen.getLine(index)?.translateToString(true),
          ).join("\n");
          const screenEl = surface.querySelector<HTMLElement>(".xterm-screen");
          if (
            frame.images?.length &&
            screenEl &&
            surface.parentElement &&
            columns > 0 &&
            rows.length > 0
          ) {
            const containerRect = surface.parentElement.getBoundingClientRect();
            const screenRect = screenEl.getBoundingClientRect();
            screenBox = {
              left: screenRect.left - containerRect.left,
              top: screenRect.top - containerRect.top,
              cellW: screenRect.width / columns,
              cellH: screenRect.height / rows.length,
            };
          }
        },
      );
    });
    return () => {
      disposed = true;
      terminal?.dispose();
    };
  });
</script>

<div
  class="overflow-auto rounded-lg"
  class:terminal-light={theme === "light"}
  bind:clientWidth={panelWidth}
>
  <div class="relative min-w-max p-3">
    <div bind:this={host} aria-hidden="true" inert></div>
    {#if screenBox && frame.images?.length}
      {#each frame.images as img, i (img.x + "-" + img.y + "-" + i)}
        <img
          src={img.dataUrl}
          alt={img.alt ?? "Terminal inline image"}
          data-terminal-image="true"
          class="pointer-events-none absolute select-none object-contain"
          style:left={screenBox.left + img.x * screenBox.cellW + "px"}
          style:top={screenBox.top + img.y * screenBox.cellH + "px"}
          style:width={img.columns * screenBox.cellW + "px"}
          style:height={img.rows * screenBox.cellH + "px"}
        />
      {/each}
    {/if}
  </div>
  {#if renderedText !== undefined}
    <pre class="sr-only" aria-label="Terminal frame output">{renderedText}</pre>
  {/if}
</div>

<style>
  @font-face {
    font-family: "Terminal Symbols";
    src: url("dejavu-fonts-ttf/ttf/DejaVuSansMono.ttf") format("truetype");
  }

  .overflow-auto {
    background: #111318;
  }
  .terminal-light {
    background: #fafafa;
  }
</style>
