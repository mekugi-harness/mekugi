<script lang="ts">
  import type { Agent, ThreadItem } from "../src/lib/protocol";
  import ClientComparison from "./ClientComparison.svelte";
  import CoverageDetailsFixture from "./CoverageDetailsFixture.svelte";
  import CoverageRosterFixture from "./CoverageRosterFixture.svelte";
  import TerminalFrame from "./TerminalFrame.svelte";
  import catalog from "./terminal/catalog.json";

  let { state }: { state: "roster" | "file" } = $props();
  const roster: Agent[] = [
    { name: "/root", label: "main", thread: "thr-main", state: "working" },
    { name: "/root/worker", label: "worker", thread: "thr-worker", depth: 1, state: "working" },
  ];
  const edits: ThreadItem = {
    type: "fileChange",
    id: "edits",
    status: "completed",
    changes: [
      { path: "added.go", kind: { type: "add" }, diff: "new\n" },
      {
        path: "parser.go",
        kind: { type: "update", move_path: null },
        diff: "@@ -1 +1 @@\n-before\n+after",
      },
      { path: "old.go", kind: { type: "delete" }, diff: "old\n" },
    ],
  };
  const initial = $derived(
    state === "roster" ? "native-parity-agent-diff-stats" : "native-parity-file-change-details",
  );
  const frame = $derived(
    catalog.find((group) => group.id === "session")?.frames.find((entry) => entry.id === initial),
  );
</script>

{#if frame}
  <ClientComparison
    label="Session review · same retained facts"
    title={state === "roster" ? "Agent edit totals" : "File change receipt"}
    terminalHint={"Rendered frame · " + frame.columns + " × " + frame.rows.length + " cells"}
    wideTerminal
  >
    {#snippet web()}
      <div class="rounded-lg border border-border p-3">
        {#if state === "roster"}
          <CoverageRosterFixture
            roster={{ agents: roster, total: roster.length }}
            selected="/root/worker"
            now={0}
            onselect={() => {}}
            net={{ Added: 2, Removed: 3 }}
            lines={{ "thr-main": { Added: 2, Removed: 1 }, "thr-worker": { Added: 0, Removed: 2 } }}
          />
        {:else}
          <CoverageDetailsFixture item={edits} />
        {/if}
      </div>
    {/snippet}
    {#snippet terminal()}
      <TerminalFrame frame={{ columns: frame.columns, rows: frame.rows }} theme="dark" />
    {/snippet}
  </ClientComparison>
{:else}
  <p role="alert">The terminal fixture is unavailable.</p>
{/if}
