<script module lang="ts">
  import type { UiElement } from "@codex-protocol/v2/UiElement";
  import type { UiTone } from "@codex-protocol/v2/UiTone";
  import type { UiStatus } from "@codex-protocol/v2/UiStatus";
  import type { UIElement } from "@json-render/core";
  import Circle from "@lucide/svelte/icons/circle";
  import CircleCheck from "@lucide/svelte/icons/circle-check";
  import CircleDot from "@lucide/svelte/icons/circle-dot";
  import TriangleAlert from "@lucide/svelte/icons/triangle-alert";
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
  const marks: Record<UiStatus, [typeof Circle, string]> = {
    pending: [Circle, "text-muted"],
    active: [CircleDot, "text-accent-ink"],
    blocked: [TriangleAlert, "text-warning-ink"],
    done: [CircleCheck, "text-positive"],
  };
</script>

<script lang="ts">
  let { element, children }: { element: UIElement; children?: Snippet } = $props();
  const node = $derived(element as UiElement);
</script>

{#snippet mark(status: UiStatus)}
  {#if Object.hasOwn(marks, status)}
    {@const [Icon, color] = marks[status]}
    <span class={["inline-flex h-[1.375em] shrink-0 items-center", color]}>
      <Icon class="size-4" aria-hidden="true" /><span class="sr-only">{status}</span>
    </span>
  {/if}
{/snippet}
{#if node.type === "Card"}
  {@const p = node.props}
  <div class="flex min-w-0 flex-col gap-4 rounded-2xl bg-ground p-4">
    <div>
      <div class="flex flex-wrap items-start gap-2">
        {#if p.status}{@render mark(p.status)}{/if}
        <strong class={["min-w-0 flex-1 font-semibold", tones[p.tone ?? "neutral"]]}
          >{p.title}</strong
        >
        {#if p.badge}<Badge size="chrome" variant="secondary" class="max-w-full"
            ><span class="truncate">{p.badge}</span></Badge
          >{/if}
      </div>
      {#if p.subtitle}<p class="mt-1 text-body text-muted">{p.subtitle}</p>{/if}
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
  <Trace.Collapsible
    class="not-first:border-t not-first:border-rule not-first:pt-2"
    open={node.props.defaultOpen ?? false}
  >
    <Trace.CollapsibleTrigger class="min-h-7 text-body max-sm:min-h-11"
      >{node.props.label}</Trace.CollapsibleTrigger
    >
    <Trace.CollapsibleContent>{@render children?.()}</Trace.CollapsibleContent>
  </Trace.Collapsible>
{:else if node.type === "Checklist"}
  <div role="list" class="flex min-w-0 flex-col gap-2">{@render children?.()}</div>
{:else if node.type === "CheckItem"}
  {@const p = node.props}
  <div role="listitem" class="flex min-w-0 items-start gap-2.5">
    {@render mark(p.status)}
    {#if p.index != null}<span class="shrink-0 text-muted tabular-nums">{p.index}.</span>{/if}
    <div class="min-w-0">
      <span class:font-medium={p.status === "active"}>{p.label}</span>{#if p.detail}<p
          class="mt-0.5 text-body text-muted"
        >
          {p.detail}
        </p>{/if}
      {@render children?.()}
    </div>
  </div>
{:else if node.type === "Text"}
  <p
    class={[
      "min-w-0 whitespace-pre-wrap",
      node.props.muted && "text-muted",
      node.props.mono && "font-mono text-code",
    ]}
  >
    {node.props.body}
  </p>
  {@render children?.()}
{:else if node.type === "Badge"}
  <Badge size="chrome" class="max-w-full"
    ><span class={["truncate", tones[node.props.tone ?? "neutral"]]}>{node.props.label}</span
    ></Badge
  >
  {@render children?.()}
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
  {@render children?.()}
{:else if node.type === "KeyValue"}
  <dl
    class="grid min-w-0 grid-cols-[fit-content(45%)_minmax(0,1fr)] gap-x-4 gap-y-2 text-body tabular-nums"
  >
    {#each node.props.rows as row, i (i)}
      <dt class="text-muted">{row.key}</dt>
      <dd>{row.value}</dd>
    {/each}
  </dl>
  {@render children?.()}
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
  {@render children?.()}
{/if}
