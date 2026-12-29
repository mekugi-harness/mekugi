<script lang="ts">
  import type { FeatureUseCounts } from "@codex-protocol/v2/FeatureUseCounts";
  import { getAbortSignal } from "svelte";
  import type { Machine } from "./hub.svelte";
  import type { ThreadListResponse } from "./protocol";
  import { caret } from "./ui/styles";

  let { machine, thread }: { machine: Machine; thread: string } = $props();

  // Native u64 counts are numbers on JSON-RPC, not JavaScript bigint values.
  type Metric = Exclude<keyof FeatureUseCounts, "invocations">;
  type Counts = Record<Metric, number> & { invocations?: Record<string, number> };
  type Row = [label: string, ...keys: (Metric | { invocation: string })[]];
  const groups: { title: string; rows: Row[] }[] = [
    {
      title: "Compaction",
      rows: [
        ["Total", "compactions"],
        ["Self-initiated", "selfCompactions"],
        ["With preload", "compactionPreloads"],
        ["Reload failures", "reloadSourceFailures"],
        ["Self completed", "selfCompactionsCompleted"],
        ["Self failed", "selfCompactionFailures"],
      ],
    },
    {
      title: "Spawns",
      rows: [
        ["Total", "spawns"],
        ["Followups", "followups"],
        ["With preload", "spawnPreloads"],
        ["Preload rejected", "preloadRejections"],
      ],
    },
    {
      title: "Delegate finals",
      rows: [
        ["Completed", "finals"],
        ["With edit ranges", "completionChanges"],
      ],
    },
    {
      title: "Messages",
      rows: [
        ["Sent", "messages"],
        ["With BTW", "sideQuestions"],
        ["BTW rejected", "sideQuestionRejections"],
        ["BTW failed", "sideQuestionFailures"],
      ],
    },
    {
      title: "Waits",
      rows: [
        ["Registered", "waits"],
        ["All mode", "allWaits"],
        ["Progress enabled", "progressWaits"],
        ["Progress delivered", "progressYields"],
      ],
    },
    {
      title: "Source-bearing sends",
      rows: [
        ["Total", "assignmentSources", "messageSources"],
        ["Spawns", "spawnSources"],
        ["Followups", "followupSources"],
        ["Messages", "messageSources"],
      ],
    },
    {
      title: "Figures",
      rows: [
        ["Help calls", "figureHelpCalls"],
        ["Help index", "figureHelpIndex"],
        ["Help by type", "figureHelpByType"],
        ["Help unknown", "figureHelpUnknown"],
        ["Calls", "figureCalls"],
        ["Valid", "figureValid"],
        ["Rejected", "figureRejected"],
        ["Retained", "figureRetained"],
        ["Omitted", "figureOmitted"],
        ["Receipts omitted", "figureReceiptsOmitted"],
        ["Reports", "figureReports"],
      ],
    },
    {
      title: "Async questions",
      rows: [
        ["Requests", "asyncQuestionRequests"],
        ["Questions", "asyncQuestions"],
        ["Text previews", "asyncPreviewTextOptions"],
        ["Figure requests", "asyncPreviewFigureRequests"],
        ["Figure previews", "asyncPreviewFigureOptions"],
        ["Figure rejected", "asyncPreviewFigureRejectedRequests"],
      ],
    },
    {
      title: "Output deduplication",
      rows: [
        ["Saved bytes", "outputDeduplicationBytes"],
        ["Saved tokens (est.)", "outputDeduplicationTokens"],
      ],
    },
  ];

  let open = $state(false);
  let snapshot = $state.raw<{ self: Counts; descendants: Counts[] }>();
  let failure = $state<string>();

  async function read(target: Machine, id: string, signal: AbortSignal) {
    try {
      const { data } = await target.request<ThreadListResponse>(
        "thread/subtree/list",
        { threadId: id },
        { signal },
      );
      const ids = [...new Set([id, ...data.map((entry) => entry.id)])];
      const { threads } = await target.request<{ threads: Partial<Record<string, Counts>> }>(
        "featureUse/read",
        { threads: ids },
        { signal },
      );
      if (signal.aborted) return;
      const self = threads[id];
      if (!self) {
        failure = "native feature measurement is incomplete";
        return;
      }
      const descendants: Counts[] = [];
      for (const child of ids.slice(1)) {
        const row = threads[child];
        if (!row) {
          failure = "native feature measurement is incomplete";
          return;
        }
        descendants.push(row);
      }
      snapshot = { self, descendants };
    } catch (error) {
      if (!signal.aborted) failure = error instanceof Error ? error.message : String(error);
    }
  }

  $effect(() => {
    if (!open) return;
    snapshot = undefined;
    failure = undefined;
    void read(machine, thread, getAbortSignal());
  });

  const visibleGroups = $derived.by(() => {
    if (!snapshot) return groups;
    const keys = [
      ...new Set(
        [snapshot.self, ...snapshot.descendants].flatMap((row) =>
          Object.keys(row.invocations ?? {}),
        ),
      ),
    ];
    // oxlint-disable-next-line unicorn/no-array-sort
    keys.sort();
    const extra = [
      ["helper.", "Shell helpers"],
      ["js.", "JS helpers"],
      ["tool.", "Tools"],
      ["ui.", "UI primitives"],
    ] as const;
    return [
      ...groups,
      ...extra
        .map(([prefix, title]) => ({
          title,
          rows: keys
            .filter((key) => key.startsWith(prefix))
            .map((key): Row => [key.slice(prefix.length), { invocation: key }]),
        }))
        .filter(({ rows }) => rows.length),
    ];
  });

  function count(rows: Counts[], keys: (Metric | { invocation: string })[]) {
    let total = 0;
    for (const row of rows) {
      for (const key of keys) {
        total += (typeof key === "string" ? row[key] : row.invocations?.[key.invocation]) ?? 0;
      }
    }
    return total;
  }
</script>

<details
  class="group/disclosure mt-3 border-t border-rule pt-2 text-small"
  ontoggle={(event) => (open = event.currentTarget.open)}
>
  <summary class="flex min-h-8 items-center gap-2 py-1 font-medium pointer-coarse:min-h-11 {caret}"
    >Features</summary
  >
  {#if open}
    {#if snapshot}
      <p class="mt-1 mb-2 text-muted">
        Counts cover this launch. Self is this thread; Descendants sums its
        {snapshot.descendants.length} agents, including completed ones.
      </p>
      <table class="w-full table-fixed wrap-anywhere leading-6">
        <thead>
          <tr class="text-muted">
            <th class="w-1/2 text-left font-normal" scope="col">Feature</th>
            <th class="w-1/5 pr-2 text-right font-normal" scope="col">Self</th>
            <th class="text-right font-normal" scope="col">Descendants</th>
          </tr>
        </thead>
        {#each visibleGroups as { title, rows } (title)}
          <tbody>
            <tr
              ><th colspan="3" scope="rowgroup" class="border-t border-rule pt-1 text-left"
                >{title}</th
              ></tr
            >
            {#each rows as [label, ...keys] (label)}
              <tr>
                <th class="pl-2 text-left font-normal" scope="row">{label}</th>
                <td class="pr-2 text-right tabular-nums">{count([snapshot.self], keys)}</td>
                <td class="text-right tabular-nums">{count(snapshot.descendants, keys)}</td>
              </tr>
            {/each}
          </tbody>
        {/each}
      </table>
      <p class="mt-2 text-muted">
        Deduplication counts net model-input savings. The token estimate is not provider billing
        data.
      </p>
    {:else if failure}
      <p class="py-1 text-negative" role="status">Could not load features: {failure}</p>
    {:else}
      <p class="py-1 text-muted" role="status">Loading features…</p>
    {/if}
  {/if}
</details>
