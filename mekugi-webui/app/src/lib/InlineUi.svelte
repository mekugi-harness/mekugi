<script module lang="ts">
  import type { UiElement } from "@codex-protocol/v2/UiElement";
  import type { UiSpec } from "@codex-protocol/v2/UiSpec";
  import type { Spec } from "@json-render/core";
  import {
    ActionProvider,
    Renderer,
    StateProvider,
    type ComponentRegistry,
  } from "@json-render/svelte";
  import UiElementView from "./UiElementView.svelte";
  import UiBarChart from "./UiBarChart.svelte";
  import UiFlowDiagram from "./UiFlowDiagram.svelte";
  import UiLineChart from "./UiLineChart.svelte";
  import { flowDiagramProps, lineChartProps } from "./transcript-visual";

  // Only these validated components may render transcript data.
  const coreRegistry = {
    Card: UiElementView,
    Stack: UiElementView,
    Collapsible: UiElementView,
    Checklist: UiElementView,
    CheckItem: UiElementView,
    Text: UiElementView,
    Badge: UiElementView,
    Callout: UiElementView,
    KeyValue: UiElementView,
    Table: UiElementView,
  } satisfies ComponentRegistry & Record<UiElement["type"], unknown>;
  const registry = {
    ...coreRegistry,
    BarChart: UiBarChart,
    FlowDiagram: UiFlowDiagram,
    LineChart: UiLineChart,
  };
  const extensions = {
    BarChart: chartProps,
    FlowDiagram: flowDiagramProps,
    LineChart: lineChartProps,
  };

  type ResponseElement = NonNullable<UiSpec["elements"][string]>;
  function isCore(node: ResponseElement): node is UiElement {
    return typeof node.type === "string" && Object.hasOwn(coreRegistry, node.type);
  }

  // json-render also supports dynamic expressions, actions, repeats and
  // visibility. Admit only literal data and the edges of this read-only spec.
  function literal(value: unknown, depth = 0): boolean {
    if (value == null || typeof value !== "object") return true;
    if (depth > 32) return false;
    return Object.entries(value).every(
      ([key, child]) => !key.startsWith("$") && key !== "__proto__" && literal(child, depth + 1),
    );
  }

  // The generated union describes a valid server response. A malformed row
  // from an older peer must not break unrelated siblings or the raw edit.
  const text = (value: unknown) => typeof value === "string";
  const strings = (value: unknown) => Array.isArray(value) && value.every(text);
  function chartProps(props: unknown): boolean {
    if (!props || typeof props !== "object" || !literal(props)) return false;
    const { title, rows } = props as { title?: unknown; rows?: unknown };
    return (
      text(title) &&
      Array.isArray(rows) &&
      rows.length > 0 &&
      rows.length <= 12 &&
      rows.every(
        (row) =>
          text(row?.label) && Number.isFinite(row?.value) && row.value >= 0 && row.value <= 1e12,
      )
    );
  }
  function readable({ type, props }: UiElement): boolean {
    if (!props || typeof props !== "object" || Array.isArray(props) || !literal(props))
      return false;
    if ("tone" in props && props.tone != null && !text(props.tone)) return false;
    switch (type) {
      case "Card":
        return (
          text(props.title) &&
          (props.status == null || text(props.status)) &&
          (props.subtitle == null || text(props.subtitle)) &&
          (props.badge == null || text(props.badge))
        );
      case "Stack":
        return props.gap == null || Number.isInteger(props.gap);
      case "CheckItem":
        return (
          text(props.label) &&
          ["pending", "active", "blocked", "done"].includes(props.status) &&
          (props.detail == null || text(props.detail)) &&
          (props.index == null || Number.isInteger(props.index))
        );
      case "Collapsible":
        return (
          text(props.label) && (props.defaultOpen == null || typeof props.defaultOpen === "boolean")
        );
      case "Badge":
        return text(props.label);
      case "Callout":
        return text(props.body) && (props.title == null || text(props.title));
      case "Text":
        return text(props.body);
      case "KeyValue":
        return (
          Array.isArray(props.rows) && props.rows.every((row) => text(row?.key) && text(row?.value))
        );
      case "Table":
        return strings(props.columns) && Array.isArray(props.rows) && props.rows.every(strings);
      default:
        return true;
    }
  }

  function renderSpec(spec: UiSpec, fallback: string): Spec | null {
    if (spec.version !== 1 || !spec.elements || !text(spec.root) || !spec.root) return null;
    const elements: Spec["elements"] = {};
    const path = new Set<string>();
    let visits = 0;

    // Each occurrence gets its own key. Svelte keys siblings by ID, but two
    // slots can legitimately reference the same server element.
    function visit(id: string): string {
      const key = String(++visits);
      const node = text(id) && Object.hasOwn(spec.elements, id) ? spec.elements[id] : undefined;
      if (
        id === spec.root &&
        node &&
        Object.hasOwn(extensions, node.type) &&
        (node.children == null || (Array.isArray(node.children) && node.children.length === 0)) &&
        extensions[node.type as keyof typeof extensions](node.props)
      ) {
        elements[key] = { type: node.type, props: node.props };
        return key;
      }
      if (
        !node ||
        !isCore(node) ||
        !readable(node) ||
        path.has(id) ||
        path.size >= 32 ||
        (node.children != null && !Array.isArray(node.children))
      ) {
        const title = (node?.props as { title?: unknown } | undefined)?.title;
        const body =
          fallback ||
          (typeof title === "string" && title) ||
          (typeof node?.type === "string" ? `Unsupported: ${node.type}` : "Unsupported content");
        elements[key] = { type: "Text", props: { body, muted: true } };
        return key;
      }
      path.add(id);
      const children: string[] = [];
      for (const child of node.children ?? []) {
        if (visits >= 256) {
          visits++;
          break;
        }
        children.push(visit(child));
      }
      path.delete(id);
      elements[key] = { type: node.type, props: node.props, children };
      return key;
    }
    const root = visit(spec.root);
    return visits > 256 ? null : { root, elements };
  }
</script>

<script lang="ts">
  let { spec }: { spec: UiSpec } = $props();
  const fallback = $derived(typeof spec.fallbackText === "string" ? spec.fallbackText : "");
  const tree = $derived(renderSpec(spec, fallback));
</script>

<div class="col-span-full my-2 min-w-0 wrap-anywhere text-base text-ink">
  {#if tree}
    <StateProvider>
      <ActionProvider>
        <Renderer spec={tree} {registry} />
      </ActionProvider>
    </StateProvider>
  {:else}
    <span class="text-muted">{fallback || "Unsupported content"}</span>
  {/if}
</div>
