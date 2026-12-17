<script lang="ts" module>
  export type TerminalFrameData = { columns: number; rows: readonly string[] };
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
    void document.fonts.load(size + 'px "JetBrains Mono Variable"').then(() => {
      if (disposed) return;
      terminal = new Terminal({
        cols: columns,
        rows: rows.length,
        fontSize: size,
        fontFamily: '"JetBrains Mono Variable", monospace',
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
  <div class="min-w-max p-3" bind:this={host} aria-hidden="true" inert></div>
  {#if renderedText !== undefined}
    <pre class="sr-only" aria-label="Terminal frame output">{renderedText}</pre>
  {/if}
</div>

<style>
  .overflow-auto {
    background: #111318;
  }
  .terminal-light {
    background: #fafafa;
  }
</style>
