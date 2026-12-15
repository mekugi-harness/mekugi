<script module lang="ts">
  import type { UiElement } from "@codex-protocol/v2/UiElement";
  import type { UiTone } from "@codex-protocol/v2/UiTone";
  import type { UiStatus } from "@codex-protocol/v2/UiStatus";
  import type { UIElement } from "@json-render/core";
  import type { Snippet } from "svelte";
  import { Alert } from "./ui/alert";
  import { Badge } from "./ui/badge";
  import * as Table from "./ui/table";
  import * as Trace from "./ui/trace";

  const tones: Record<UiTone, string> = {
    neutral: "text-ink",
    info: "text-accent-ink",
    success: "text-positive",
    warn: "text-warning-ink",
    error: "text-negative",
  };
  const marks: Record<UiStatus, [string, string]> = {
    pending: ["○", "text-muted"],
    active: ["◉", "text-accent-ink"],
    blocked: ["!", "text-warning-ink"],
    done: ["✓", "text-positive"],
  };
</script>

<script lang="ts">
  let { element, children }: { element: UIElement; children?: Snippet } = $props();
  const node = $derived(element as UiElement);
</script>

{#snippet mark(status: UiStatus)}
  {#if Object.hasOwn(marks, status)}
    <span class={["inline-flex w-4 shrink-0 justify-center font-semibold", marks[status][1]]}>
      <span aria-hidden="true">{marks[status][0]}</span><span class="sr-only">{status}</span>
    </span>
  {/if}
{/snippet}
{#if node.type === "Card"}
  {@const p = node.props}
  <div class="flex min-w-0 flex-col gap-2 rounded-card bg-raised px-3.5 py-3">
    <div>
      <div class="flex flex-wrap items-center gap-1.5">
        {#if p.status}{@render mark(p.status)}{/if}
        <strong class={["min-w-0 font-semibold", tones[p.tone ?? "neutral"]]}>{p.title}</strong>
        {#if p.badge}<Badge class="max-w-full truncate">{p.badge}</Badge>{/if}
      </div>
      {#if p.subtitle}<p class="text-muted">{p.subtitle}</p>{/if}
    </div>
    {@render children?.()}
  </div>
{:else if node.type === "Stack"}
  <div
    class={[
      "flex min-w-0",
      node.props.direction === "horizontal" ? "flex-wrap items-center" : "flex-col",
    ]}
    style:gap={Math.min(4, Math.max(0, node.props.gap ?? 1)) * 0.25 + "rem"}
  >
    {@render children?.()}
  </div>
{:else if node.type === "Collapsible"}
  <Trace.Collapsible open={node.props.defaultOpen ?? false}>
    <Trace.CollapsibleTrigger class="min-h-7 max-sm:min-h-11"
      >{node.props.label}</Trace.CollapsibleTrigger
    >
    <Trace.CollapsibleContent>{@render children?.()}</Trace.CollapsibleContent>
  </Trace.Collapsible>
{:else if node.type === "Checklist"}
  <div role="list" class="flex min-w-0 flex-col gap-1">{@render children?.()}</div>
{:else if node.type === "CheckItem"}
  {@const p = node.props}
  <div role="listitem" class="flex min-w-0 items-baseline gap-1.5">
    {@render mark(p.status)}
    {#if p.index != null}<span class="text-muted tabular-nums">{p.index}.</span>{/if}
    <div class="min-w-0">
      {p.label}{#if p.detail}<p class="text-muted">{p.detail}</p>{/if}
    </div>
  </div>
{:else if node.type === "Text"}
  <p
    class={[
      "min-w-0 whitespace-pre-wrap",
      node.props.muted && "text-muted",
      node.props.mono && "font-mono",
    ]}
  >
    {node.props.body}
  </p>
{:else if node.type === "Badge"}
  <Badge class="max-w-full truncate"
    ><span class={tones[node.props.tone ?? "neutral"]}>{node.props.label}</span></Badge
  >
{:else if node.type === "Callout"}
  <Alert
    role="note"
    variant={node.props.tone === "error"
      ? "destructive"
      : node.props.tone === "warn"
        ? "warning"
        : "default"}
  >
    {#if node.props.title}<strong class="font-medium">{node.props.title}</strong>{/if}
    <p class="whitespace-pre-wrap">{node.props.body}</p>
  </Alert>
{:else if node.type === "KeyValue"}
  <dl class="grid min-w-0 grid-cols-[fit-content(45%)_minmax(0,1fr)] gap-x-3 gap-y-1">
    {#each node.props.rows as row, i (i)}
      <dt class="text-muted">{row.key}</dt>
      <dd>{row.value}</dd>
    {/each}
  </dl>
{:else if node.type === "Table"}
  <Table.Root>
    <Table.Header
      ><Table.Row>
        {#each node.props.columns as column, i (i)}<Table.Head scope="col">{column}</Table.Head
          >{/each}
      </Table.Row></Table.Header
    >
    <Table.Body>
      {#each node.props.rows as row, i (i)}
        <Table.Row
          >{#each row as cell, j (j)}<Table.Cell>{cell}</Table.Cell>{/each}</Table.Row
        >
      {/each}
    </Table.Body>
  </Table.Root>
{/if}
