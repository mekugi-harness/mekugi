<script lang="ts">
  import type { Snippet } from "svelte";
  import ChartNoAxesColumn from "@lucide/svelte/icons/chart-no-axes-column";
  import { since, stateLabel, worked } from "./agents";
  import { atLeast, cost, duration, progressText, tokens, tps } from "./format";
  import { preferences } from "./preferences.svelte";
  import type { Agent, Counts, Roster } from "./protocol";
  import ContextCard from "./ui/ai/ContextCard.svelte";
  import Dot, { type Tone } from "./ui/Dot.svelte";
  import { Skeleton } from "./ui/skeleton";
  import { emptyBox } from "./ui/styles";
  import Tag from "./ui/Tag.svelte";
  import { Progress } from "./ui/progress";
  import { streams } from "./stream.svelte";
  import Wait from "./Wait.svelte";

  // The agents of the session, as a tree under Main. Selecting one shows its
  // own activity; now is the recorded clock, for timers. The saved review's
  // edit lines, by agent and net, are newer than the roster's when present.
  let {
    roster,
    lines: edited,
    net,
    loading = false,
    selected,
    now,
    onselect,
  }: {
    roster: Roster;
    lines?: Record<string, Counts>;
    net?: Counts | null;
    loading?: boolean;
    selected: string;
    now: number;
    onselect: (name: string) => void;
  } = $props();

  const agents = $derived(roster.agents);
  const labels = $derived(new Map(agents.map((agent) => [agent.name, agent.label])));
  const known = (c?: Counts | null): c is Counts => !!c && c.Added >= 0 && c.Removed >= 0;
  const changes = (agent: Agent) =>
    (agent.thread ? edited?.[agent.thread] : undefined) ?? {
      Added: agent.added ?? 0,
      Removed: agent.removed ?? 0,
    };
  const whole = $derived(
    known(net) ? net : { Added: roster.added ?? 0, Removed: roster.removed ?? 0 },
  );
  const lines = (n: number) => `${n} ${n === 1 ? "line" : "lines"}`;
  const unit = (n: number, word: string) => (n === 1 ? word : `${word}s`);
  const plural = (n: number, word: string) => `${n} ${unit(n, word)}`;
  // Count active waits separately from model work, completed work and failures.
  const tallies = $derived(
    (["working", "waiting", "done", "error"] as const)
      .map((state) => ({ state, n: agents.filter((a) => a.state === state).length }))
      .filter(({ n }) => n)
      .map(({ state, n }) => ({
        state,
        n,
        text: state === "error" ? plural(n, "error") : `${n} ${state}`,
      })),
  );
  // A tally that covers every agent says the total itself.
  const single = $derived(tallies.length === 1 && tallies[0].n === agents.length);

  // Session totals; usage that is partly unknown is a lower bound.
  const totals = $derived.by(() => {
    let input = 0,
      output = 0,
      usd = 0,
      tokensKnown = false,
      costKnown = false,
      usagePartial = false,
      costPartial = false;
    for (const a of agents) {
      if (a.inputTokens != null) {
        input += a.inputTokens;
        output += a.outputTokens ?? 0;
        tokensKnown = true;
      }
      if (a.cost != null) {
        usd += a.cost;
        costKnown = true;
      }
      usagePartial ||= !!a.usagePartial;
      costPartial ||= !!a.costPartial || (a.roundtrips != null && a.cost == null);
    }
    return {
      input: tokensKnown ? atLeast(tokens(input), usagePartial) : undefined,
      output: tokensKnown ? atLeast(tokens(output), usagePartial) : undefined,
      cost: costKnown ? atLeast(cost(usd), costPartial) : undefined,
    };
  });

  // Nested agents show their own name under their parent.
  const name = (agent: Agent) =>
    agent.depth ? agent.label.slice(agent.label.lastIndexOf("/") + 1) : agent.label;

  const dots: Record<Agent["state"], Tone> = {
    working: "running",
    waiting: "hollow",
    done: "done",
    error: "alert",
    idle: "hollow",
    paused: "hollow",
  };
  const tallyInk: Record<string, string> = { working: "text-working-ink", error: "text-negative" };
  const stateInk: Record<string, string> = { working: "text-ink", error: "text-negative" };
  const sub = "pl-4 text-small leading-[18px]";
  const contextPct = (agent: Agent) =>
    agent.context != null && agent.window
      ? Math.min(100, Math.round((agent.context / agent.window) * 100))
      : undefined;
</script>

<!-- A value with its unit in muted ink: 33.72M in, 7 turns. -->
{#snippet metric(value: string, unit: string, title?: string)}
  <span class="whitespace-nowrap" {title}
    ><span class="text-ink">{value}</span> <span class="text-muted">{unit}</span></span
  >
{/snippet}
{#snippet changed(added = 0, removed = 0, title?: string)}
  <span class="whitespace-nowrap" {title}
    ><span class="text-positive"><span class="mr-0.5">+</span>{added}</span>
    <span class="text-negative"><span class="mr-0.5">−</span>{removed}</span></span
  >
{/snippet}

<div class="mt-3.5 mb-0.5 flex min-w-0 items-center gap-2">
  <h2 class="shrink-0 font-semibold">Agents</h2>
  {#if !loading}
    <span
      class="flex min-w-3 flex-1 items-center gap-x-2 overflow-x-auto text-small text-muted tabular-nums"
    >
      {#if single}<span class={["whitespace-nowrap", tallyInk[tallies[0].state]]}
          >{tallies[0].text}</span
        >{:else}{agents.length}{#each tallies as tally (tally.state)}<span
            class="whitespace-nowrap {tallyInk[tally.state] ?? ''}">{tally.text}</span
          >{/each}{/if}
    </span>
  {/if}
  {#if whole.Added || whole.Removed || totals.input || totals.cost}
    <div
      class="ml-auto flex min-w-0 items-center gap-x-2 overflow-x-auto rounded-control bg-raised/75 px-2 py-1 text-small whitespace-nowrap tabular-nums"
    >
      {#if whole.Added || whole.Removed}{@render changed(
          whole.Added,
          whole.Removed,
          `Net lines changed in the workspace (${lines(whole.Added)} added, ${lines(whole.Removed)} removed)`,
        )}{/if}
      {#if totals.input}{@render metric(totals.input, "in", "Input tokens")}{@render metric(
          totals.output!,
          "out",
          "Output tokens",
        )}{/if}
      {#if totals.cost}<span class="text-ink" title="Cost">{totals.cost}</span>{/if}
    </div>
  {/if}
</div>

{#if loading}
  <div class="mt-3.5 grid gap-3.5" aria-busy="true" aria-label="Loading agents">
    {#each [64, 48] as width, i (i)}<Skeleton
        class="h-[18px] bg-active"
        style="width: {width}%"
      />{/each}
  </div>
{:else if agents.length}
  <ul class="-mx-2.5 mt-2">
    {#each agents as agent (agent.name)}
      {@const time = worked(agent, now)}
      {@const waiting =
        agent.wait &&
        progressText(agent.wait, (name) => labels.get(name) ?? streams.current.label(name))}
      {@const replied = since(agent.lastResponse, now)}
      {@const edits = changes(agent)}
      {@const color = streams.current.roleColor(agent.role)}
      {@const pct = contextPct(agent)}
      {@const used =
        agent.context != null
          ? `${agent.contextEstimated ? "~" : ""}${tokens(agent.context)}`
          : undefined}
      {@const rows =
        preferences.telemetry === "minimal"
          ? []
          : [
              agent.inputTokens != null && {
                label: "Input",
                value: atLeast(tokens(agent.inputTokens), agent.usagePartial),
              },
              agent.inputTokens != null && {
                label: "Output",
                value: atLeast(tokens(agent.outputTokens ?? 0), agent.usagePartial),
              },
              agent.cost != null && {
                label: "Cost",
                value: atLeast(cost(agent.cost), agent.costPartial),
              },
              agent.tps != null && { label: "Throughput", value: tps(agent.tps) },
              agent.turns && { label: "Turns", value: String(agent.turns) },
              preferences.telemetry === "detailed" &&
                agent.roundtrips && {
                  label: "Round trips",
                  value: atLeast(String(agent.roundtrips), agent.roundtripsPartial),
                },
              preferences.telemetry === "detailed" &&
                agent.items?.length && { label: "Items", value: agent.items.join(", ") },
              agent.skills?.length && { label: "Skills", value: agent.skills.join(", ") },
            ].filter((row): row is { label: string; value: string } => Boolean(row))}
      {@const cardClass = [
        "relative grid w-full min-w-0 grid-cols-1 gap-1 rounded-card px-2.5 py-2 text-left transition-colors pointer-coarse:py-[11px]",
        agent.name === selected ? "bg-accent-tint" : !agent.nonAttachable && "hover:bg-raised/80",
      ]}
      {#snippet card(trigger?: Snippet)}
        <span class="flex min-w-0 items-center gap-2">
          <button
            type="button"
            class="flex min-w-0 flex-1 items-center gap-2 text-left after:absolute after:inset-0 after:rounded-card focus-visible:outline-none disabled:cursor-default"
            disabled={agent.nonAttachable}
            title={agent.nonAttachable ? "Interactive view unavailable" : undefined}
            aria-current={agent.name === selected ? "true" : undefined}
            onclick={() => onselect(agent.name)}
          >
            <Dot tone={dots[agent.state]} size={8} {color} />
            <span
              class={["min-w-0 truncate font-semibold", color && "text-role"]}
              style:--role={color}>{name(agent)}</span
            >
            {#if (edits.Added || edits.Removed) && preferences.telemetry !== "minimal"}
              <span class="shrink-0 text-small tabular-nums"
                >{@render changed(edits.Added, edits.Removed, "Lines this agent changed")}</span
              >
            {/if}
            {#if agent.role}<Tag {color}>{agent.role}</Tag>{/if}
            {#if time !== undefined}<span
                class="ml-auto pl-2 font-mono text-small whitespace-nowrap text-muted tabular-nums"
                title="Time spent working">{duration(time)}</span
              >{/if}
          </button>
          {#if pct === undefined}{@render trigger?.()}{/if}
        </span>
        <span class="{sub} truncate {stateInk[agent.state] ?? 'text-muted'}" title={waiting}>
          {#if agent.state === "waiting" && agent.wait && waiting}
            <Wait
              text={agent.wait.label || agent.wait.body || ""}
              targets={agent.wait.waits ?? []}
              timeout={agent.wait.waitTimeout}
              reason={agent.wait.waitReason}
              owner={agent.name}
              plain
            />
          {:else if agent.state === "working" && agent.activity}
            <span class="sr-only">Working:</span>
            <span class="font-medium text-working-ink">{agent.activity}</span>
          {:else}
            {stateLabel[agent.state]}{#if replied && agent.state !== "working"}<span
                class="ml-2 text-muted">replied {replied}</span
              >{/if}
          {/if}
        </span>
        {#if pct !== undefined}{@render trigger?.()}{/if}
      {/snippet}
      <!-- A nested agent hangs from a guide under its parent. -->
      <li
        class={agent.depth ? "border-l border-rule pl-1.5" : undefined}
        style:margin-left={agent.depth ? `${agent.depth * 16 - 6}px` : undefined}
      >
        {#if used || rows.length}
          <ContextCard
            usedLabel={used}
            limitLabel={agent.window ? tokens(agent.window) : undefined}
            label={`Context breakdown for ${name(agent)}`}
            selected={agent.name === selected}
            {rows}
            class={cardClass.filter(Boolean).join(" ")}
            triggerClass={pct !== undefined
              ? "ml-4 block h-4 pointer-coarse:h-11"
              : "inline-flex size-6 shrink-0 items-center justify-center hover:bg-raised pointer-coarse:size-11"}
            children={card}
          >
            {#snippet indicator()}
              {#if pct !== undefined}
                <Progress
                  class={[
                    "h-[4px] bg-active",
                    pct >= 90
                      ? "[&_[data-slot=progress-indicator]]:bg-negative"
                      : pct >= 70
                        ? "[&_[data-slot=progress-indicator]]:bg-working"
                        : "[&_[data-slot=progress-indicator]]:bg-accent",
                  ]}
                  value={Math.max(0, Math.min(agent.context!, agent.window!))}
                  max={agent.window}
                  aria-hidden="true"
                />
              {:else}
                <ChartNoAxesColumn size={14} aria-hidden="true" />
              {/if}
            {/snippet}
          </ContextCard>
        {:else}
          <div class={cardClass} data-selected={agent.name === selected ? "true" : undefined}>
            {@render card()}
          </div>
        {/if}
      </li>
    {/each}
  </ul>
{:else}
  <p class="{emptyBox} mt-2.5">No agents have started yet.</p>
{/if}
