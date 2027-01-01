<script lang="ts">
  import { diffRows, diffWords, diffTokens, workspacePath } from "./diff";
  import { diffSyntax, type SyntaxToken } from "./highlight";
  import { preferences } from "./preferences.svelte";
  import type { ReviewFile } from "./protocol";

  // One captured or previewed file change: what kind of change it is, then
  // its unified diff with line numbers on the sides that exist, without hunk headers.
  let {
    file,
    workspace,
    wrap,
    flush = false,
  }: {
    file: ReviewFile;
    workspace: string;
    wrap?: boolean;
    flush?: boolean;
  } = $props();

  const wrapped = $derived(wrap ?? preferences.diffWrap);
  const source = $derived(file.Diff ?? "");
  const beforePath = $derived(file.BeforePath ?? file.Path ?? "");
  const afterPath = $derived(file.AfterPath ?? file.Path ?? "");
  const rows = $derived(diffRows(source));
  const words = $derived(diffWords(rows));
  let syntax = $state.raw(new Map<number, SyntaxToken[]>());
  $effect(() => {
    const current = rows;
    let active = true;
    syntax = new Map();
    void diffSyntax(current, beforePath, afterPath).then((result) => {
      if (active) syntax = result;
    });
    return () => {
      active = false;
    };
  });
  const hasOld = $derived(rows.some((row) => row.old != null));
  const hasNew = $derived(rows.some((row) => row.new != null));
  const oldDigits = $derived(
    hasOld ? String(rows.reduce((n, row) => Math.max(n, row.old ?? 0), 0)).length : 0,
  );
  const newDigits = $derived(
    hasNew ? String(rows.reduce((n, row) => Math.max(n, row.new ?? 0), 0)).length : 0,
  );
  const path = (p: string) => workspacePath(p, workspace);
  const notes = $derived.by(() => {
    const out: string[] = [];
    if (file.Incomplete) out.push(file.Incomplete);
    if (file.Binary) out.push("Binary content changed.");
    if (!file.BeforePath && file.AfterPath) out.push("Created.");
    else if (file.BeforePath && !file.AfterPath) out.push("Deleted.");
    else if (file.BeforePath && file.BeforePath !== file.AfterPath)
      out.push(`Moved from ${path(file.BeforePath)}.`);
    return out;
  });
  const tints: Record<string, string> = {
    add: "bg-[color-mix(in_srgb,var(--positive)_13%,transparent)]",
    remove: "bg-[color-mix(in_srgb,var(--negative)_13%,transparent)]",
  };
  const signs: Record<string, string> = {
    add: "text-[color:color-mix(in_srgb,var(--positive)_80%,var(--text))]",
    remove: "text-[color:color-mix(in_srgb,var(--negative)_80%,var(--text))]",
  };
  const number =
    "flex-none pr-1.5 text-right text-[color:color-mix(in_srgb,var(--muted)_90%,var(--text))] tabular-nums select-none";
</script>

<div class={[!flush && "mt-1.5"]}>
  {#if notes.length}
    <div class={[flush ? "px-2.5 py-1" : "mb-1"]}>
      {#each notes as note, i (i)}<p class="text-small text-muted">{note}</p>{/each}
    </div>
  {/if}
  {#if rows.length}
    <div class={["bg-composer font-mono text-code", !flush && "overflow-hidden rounded-card"]}>
      <div class={[!wrapped && "overflow-x-auto overscroll-x-contain"]}>
        <div class={["py-1", !wrapped && "min-w-max"]}>
          {#each rows as row, i (i)}
            {#if row.kind === "hunk"}
              <!-- Line numbers place each hunk; a rule marks the lines between. -->
              <div class="mx-2 my-1 border-t border-dashed border-rule first:hidden"></div>
            {:else if row.kind === "note"}
              <div class={["px-2 text-muted italic", wrapped && "wrap-anywhere"]}>{row.text}</div>
            {:else}
              <div class="flex {tints[row.kind] ?? ''}" data-diff-row={row.kind}>
                {#if hasOld}
                  <span
                    class={[number, !hasNew && "border-r border-rule/80"]}
                    style:width="{oldDigits + 1.25}ch">{row.old ?? ""}</span
                  >
                {/if}
                {#if hasNew}
                  <span class="{number} border-r border-rule/80" style:width="{newDigits + 1.25}ch"
                    >{row.new ?? ""}</span
                  >
                {/if}
                <span class="w-[1.5ch] flex-none text-center select-none {signs[row.kind] ?? ''}"
                  >{row.kind === "add" ? "+" : row.kind === "remove" ? "−" : ""}</span
                >
                <span
                  class={[
                    wrapped
                      ? "min-w-0 flex-1 pr-2 whitespace-pre-wrap wrap-anywhere"
                      : "pr-2 whitespace-pre",
                  ]}
                  >{#each diffTokens(row.text, syntax.get(i), words.get(i)) as token, j (j)}<span
                      style={token.style}
                      class:diff-word={token.changed}>{token.text}</span
                    >{/each}</span
                >
              </div>
            {/if}
          {/each}
        </div>
      </div>
    </div>
  {/if}
</div>

<style>
  /* Tinted rows need stronger ink than the themes' white/black code surfaces.
     Keep each syntax hue while giving comments and changed words enough contrast. */
  [style*="--shiki-light"] {
    color: color-mix(in srgb, var(--shiki-light) 60%, var(--text));
  }
  :global([data-theme="dark"]) [style*="--shiki-dark"] {
    color: color-mix(in srgb, var(--shiki-dark) 45%, var(--text));
  }
  .diff-word {
    background: color-mix(in srgb, var(--negative) 16%, transparent);
    border-radius: 2px;
  }
  [data-diff-row="add"] .diff-word {
    background: color-mix(in srgb, var(--positive) 16%, transparent);
  }
</style>
