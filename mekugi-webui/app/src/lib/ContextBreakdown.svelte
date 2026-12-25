<script lang="ts">
  import { getAbortSignal } from "svelte";
  import { tokens } from "./format";
  import type { Machine } from "./hub.svelte";
  import { errorText } from "./transport";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import Tag from "./ui/Tag.svelte";

  export type ContextBreakdownCategory = {
    id: string;
    label: string;
    tokens: number;
  };

  export type ContextBreakdownItem = {
    name: string;
    path?: string | null;
    tokens: number;
  };

  export type ThreadContextReadResponse = {
    threadId: string;
    model?: string | null;
    reasoningEffort?: string | null;
    usedTokens: number;
    contextWindow?: number | null;
    autoCompactLimit?: number | null;
    usageNoticePercent: number;
    estimated: boolean;
    categories: ContextBreakdownCategory[];
    skills: ContextBreakdownItem[];
    mcpServers: ContextBreakdownItem[];
    sources: ContextBreakdownItem[];
  };

  let {
    machine,
    thread,
    onclose,
  }: {
    machine: Machine;
    thread: string;
    onclose: () => void;
  } = $props();

  let data = $state.raw<ThreadContextReadResponse>();
  let loading = $state(true);
  let error = $state<string>();
  let reloadSeq = $state(0);

  const CATEGORY_CLASSES: Record<string, string> = {
    userMessages: "cb-dot cb-cat-user",
    agentResponses: "cb-dot cb-cat-agent",
    toolActivity: "cb-dot cb-cat-tool",
    runtimeNotices: "cb-dot cb-cat-notice",
    systemInstructions: "cb-dot cb-cat-system",
    systemTools: "cb-dot cb-cat-systools",
    mcpTools: "cb-dot cb-cat-mcp",
    skills: "cb-dot cb-cat-skills",
    freeSpace: "cb-dot cb-free",
  };

  function dotClass(id: string): string {
    return CATEGORY_CLASSES[id] ?? CATEGORY_CLASSES.freeSpace;
  }

  $effect(() => {
    void reloadSeq;
    loading = true;
    error = undefined;
    const signal = getAbortSignal();
    void machine
      .request<ThreadContextReadResponse>("thread/context/read", { threadId: thread }, { signal })
      .then((res) => {
        if (!signal.aborted) {
          data = res;
          loading = false;
        }
      })
      .catch((err) => {
        if (!signal.aborted) {
          error = errorText(err);
          loading = false;
        }
      });
  });

  type GridCell = { id: string; label: string };

  const gridCells = $derived.by<GridCell[]>(() => {
    if (!data) return [];
    const totalCells = 200;
    const cats = data.categories;
    const denom =
      data.contextWindow && data.contextWindow > 0
        ? data.contextWindow
        : cats.reduce((acc, c) => (c.id === "freeSpace" ? acc : acc + Math.max(0, c.tokens)), 0);
    if (denom <= 0) {
      return Array.from({ length: totalCells }, () => ({ id: "freeSpace", label: "Free space" }));
    }
    const counts = Array.from({ length: cats.length }, () => 0);
    const rems = cats.map((c, idx) => {
      if (c.tokens <= 0) return { idx, rem: -1 };
      const exact = (c.tokens * totalCells) / denom;
      let whole = Math.floor(exact);
      if (whole === 0 && c.id !== "freeSpace" && c.tokens > 0) whole = 1;
      counts[idx] = whole;
      return { idx, rem: exact - whole };
    });
    let assigned = counts.reduce((a, b) => a + b, 0);
    while (assigned > totalCells) {
      let best = -1;
      for (let i = 0; i < counts.length; i++) {
        if (counts[i] > 1 && (best === -1 || counts[i] > counts[best])) best = i;
      }
      if (best === -1) break;
      counts[best]--;
      assigned--;
    }
    rems.sort((a, b) => b.rem - a.rem || a.idx - b.idx);
    for (const r of rems) {
      if (assigned >= totalCells) break;
      if (r.rem < 0) continue;
      counts[r.idx]++;
      assigned++;
    }
    const cells: GridCell[] = [];
    for (let i = 0; i < cats.length; i++) {
      for (let k = 0; k < counts[i] && cells.length < totalCells; k++) {
        cells.push({ id: cats[i].id, label: cats[i].label });
      }
    }
    while (cells.length < totalCells) {
      cells.push({ id: "freeSpace", label: "Free space" });
    }
    return cells;
  });

  function share(count: number, total: number): string {
    if (total <= 0) return "";
    return ((count * 100) / total).toFixed(1) + "%";
  }
</script>

<div class="cb-shell flex flex-col gap-4">
  {#if loading && !data}
    <p class="text-sm text-muted">Loading context breakdown…</p>
  {:else if error}
    <Alert>{error}</Alert>
  {:else if data}
    {@const denom =
      data.contextWindow && data.contextWindow > 0 ? data.contextWindow : data.usedTokens}
    {@const compactBuffer =
      data.autoCompactLimit && data.contextWindow && data.contextWindow > data.autoCompactLimit
        ? data.contextWindow - data.autoCompactLimit
        : 0}
    <div class="cb-hero">
      <div
        class="cb-grid rounded-lg border border-rule bg-surface/50"
        aria-label="Context window usage grid"
      >
        {#each gridCells as cell, idx (idx)}
          <span class={dotClass(cell.id)} title={cell.label}></span>
        {/each}
      </div>

      <div class="flex min-w-0 flex-col gap-2.5">
        <div class="flex flex-col gap-1">
          <div class="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-sm">
            <span class="font-semibold text-ink">
              {data.model ?? "Unknown model"}{#if data.reasoningEffort}
                ({data.reasoningEffort}){/if}
            </span>
            <span class="text-muted">·</span>
            <span class="font-mono font-medium text-ink">
              {data.estimated ? "~" : ""}{tokens(data.usedTokens)}{#if data.contextWindow}/{tokens(
                  data.contextWindow,
                )} tokens ({share(data.usedTokens, data.contextWindow)}){:else}
                tokens{/if}
            </span>
            {#if data.estimated}
              <Tag>Estimated</Tag>
            {/if}
          </div>
          <div class="flex flex-wrap gap-x-3 gap-y-0.5 text-xs text-muted">
            {#if data.autoCompactLimit}
              <span>Auto-compact at {tokens(data.autoCompactLimit)} tokens</span>
            {/if}
            <span>Usage notice at {data.usageNoticePercent}%</span>
          </div>
        </div>

        <div class="flex flex-col gap-1.5">
          <h3 class="text-xs font-semibold text-ink">Token usage by category</h3>
          <ul class="flex flex-col gap-1 text-xs">
            {#each data.categories as cat (cat.id)}
              <li class="cb-row flex items-center justify-between gap-3">
                <span class="flex min-w-0 items-center gap-2 text-ink">
                  <span class="shrink-0 {dotClass(cat.id)}"></span>
                  <span class="truncate">{cat.label}</span>
                </span>
                <span class="shrink-0 font-mono text-muted">
                  <span class="text-ink">{tokens(cat.tokens)}</span>
                  {#if denom > 0}
                    <span class="ml-1">({share(cat.tokens, denom)})</span>
                  {/if}
                </span>
              </li>
            {/each}
            {#if compactBuffer > 0}
              <li class="cb-row flex items-center justify-between gap-3 pt-0.5 text-muted">
                <span class="flex min-w-0 items-center gap-2">
                  <span class="cb-dot cb-buffer shrink-0"></span>
                  <span class="truncate">Compact buffer</span>
                </span>
                <span class="shrink-0 font-mono">{tokens(compactBuffer)} (headroom)</span>
              </li>
            {/if}
          </ul>
        </div>
      </div>
    </div>

    {#if data.skills.length > 0}
      <section class="flex flex-col gap-1 border-t border-rule pt-3">
        <h3 class="text-xs font-semibold text-ink">
          Skill files <span class="font-normal text-muted">· /skills</span>
        </h3>
        <ul class="flex flex-col gap-1 text-xs">
          {#each data.skills as item (item.name + (item.path ?? ""))}
            <li class="cb-row flex items-baseline justify-between gap-3">
              <span class="min-w-0 truncate font-mono text-muted">
                <span class="mr-1.5 select-none">└</span><span class="text-ink"
                  >{item.path ?? item.name}</span
                >
              </span>
              <span class="shrink-0 font-mono text-ink">{tokens(item.tokens)} tokens</span>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if data.mcpServers.length > 0}
      <section class="flex flex-col gap-1 border-t border-rule pt-3">
        <h3 class="text-xs font-semibold text-ink">MCP servers</h3>
        <ul class="flex flex-col gap-1 text-xs">
          {#each data.mcpServers as item (item.name)}
            <li class="cb-row flex items-baseline justify-between gap-3">
              <span class="min-w-0 truncate text-muted">
                <span class="mr-1.5 font-mono select-none">└</span><span class="text-ink"
                  >{item.name}</span
                >
              </span>
              <span class="shrink-0 font-mono text-ink">{tokens(item.tokens)} tokens</span>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if data.sources.length > 0}
      <section class="flex flex-col gap-1 border-t border-rule pt-3">
        <h3 class="text-xs font-semibold text-ink">Attached sources</h3>
        <ul class="flex flex-col gap-1 text-xs">
          {#each data.sources as item (item.name + (item.path ?? ""))}
            <li class="cb-row flex items-baseline justify-between gap-3">
              <span class="min-w-0 truncate text-muted">
                <span class="mr-1.5 font-mono select-none">└</span><span class="text-ink"
                  >{item.path ?? item.name}</span
                >
              </span>
              <span class="shrink-0 font-mono text-ink">{tokens(item.tokens)} tokens</span>
            </li>
          {/each}
        </ul>
      </section>
    {/if}
  {/if}

  <div class="flex items-center justify-between gap-2 border-t border-rule pt-3">
    <span class="text-xs text-muted">Related: /skills · /compact · /rewind</span>
    <div class="flex items-center gap-2">
      <Button size="sm" disabled={loading} onclick={() => (reloadSeq += 1)}>
        {loading ? "Refreshing…" : "Refresh"}
      </Button>
      <Button size="sm" onclick={onclose}>Close</Button>
    </div>
  </div>
</div>

<style>
  .cb-shell {
    container-type: inline-size;
    overflow-wrap: normal;
    word-break: normal;
  }

  .cb-hero {
    display: grid;
    gap: 1.25rem;
    grid-template-columns: minmax(0, 1fr);
    align-items: start;
  }

  @container (min-width: 580px) {
    .cb-hero {
      grid-template-columns: auto minmax(0, 1fr);
    }
  }

  .cb-grid {
    display: grid;
    grid-template-columns: repeat(20, 10px);
    gap: 5px;
    width: fit-content;
    padding: 10px;
  }

  .cb-dot {
    display: inline-block;
    width: 10px;
    height: 10px;
    border-radius: 9999px;
  }

  .cb-cat-system {
    background: #8a95a5;
    box-shadow: 0 0 0 1px rgb(138 149 165 / 30%);
  }

  .cb-cat-systools {
    background: #7584e8;
    box-shadow: 0 0 0 1px rgb(117 132 232 / 30%);
  }

  .cb-cat-mcp {
    background: #a07cf2;
    box-shadow: 0 0 0 1px rgb(160 124 242 / 30%);
  }

  .cb-cat-skills {
    background: #2abfa8;
    box-shadow: 0 0 0 1px rgb(42 191 168 / 30%);
  }

  .cb-cat-user {
    background: #38bdf8;
    box-shadow: 0 0 0 1px rgb(56 189 248 / 30%);
  }

  .cb-cat-agent {
    background: #34d399;
    box-shadow: 0 0 0 1px rgb(52 211 153 / 30%);
  }

  .cb-cat-tool {
    background: #f5b82e;
    box-shadow: 0 0 0 1px rgb(245 184 46 / 30%);
  }

  .cb-cat-notice {
    background: #f47285;
    box-shadow: 0 0 0 1px rgb(244 114 133 / 30%);
  }

  .cb-free {
    border-radius: 2px;
    border: 1px solid var(--rule);
    background: transparent;
  }

  .cb-buffer {
    border-radius: 2px;
    border: 1px solid rgb(160 124 242 / 70%);
    background: rgb(160 124 242 / 22%);
  }

  .cb-row {
    overflow-wrap: normal;
    word-break: normal;
  }
</style>
