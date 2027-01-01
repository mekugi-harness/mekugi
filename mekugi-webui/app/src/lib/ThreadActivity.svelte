<script lang="ts">
  import type { AcpStreamAdapter } from "./acp-stream.svelte";
  import type { Stream } from "./stream.svelte";
  import type { Machine } from "./hub.svelte";
  import MoonStar from "@lucide/svelte/icons/moon-star";
  import { statusText, wakeTime } from "./format";

  function liveDuration(ms: number): string {
    const seconds = Math.floor(Math.max(0, ms + 250) / 1000);
    if (seconds < 60) return `${seconds}s`;
    const minutes = Math.floor(seconds / 60);
    if (minutes < 60) return `${minutes}m ${String(seconds % 60).padStart(2, "0")}s`;
    return `${Math.floor(minutes / 60)}h ${String(minutes % 60).padStart(2, "0")}m`;
  }
  import { Spinner } from "./ui/spinner";
  import Dot from "./ui/Dot.svelte";
  let {
    stream,
    machine,
    now,
    asking,
    wakeAt,
  }: {
    wakeAt?: number;
    stream: Stream | AcpStreamAdapter;
    machine: Machine;
    now: number;
    asking: boolean;
  } = $props();

  const agent = $derived(
    stream.roster.agents.find((a) => a.thread === stream.threadId) ?? stream.byName.get("/root"),
  );
  const connecting = $derived(
    machine.connection === "connecting" ||
      machine.connection === "reconnecting" ||
      (machine.connection === "open" && stream.hydrating),
  );
  let connectingSince = $state<number>();
  $effect(() => {
    void machine;
    void stream;
    connectingSince = connecting ? Date.now() : undefined;
  });
  const offline = $derived(machine.connection !== "open");
  const waiting = $derived(
    asking || agent?.state === "waiting" || stream.status.text?.startsWith("Waiting"),
  );
  const running = $derived(!!stream.activeTurnId || !!stream.status.running);
  const waitingOnReminder = $derived(!!stream.status.activeFlags?.includes("waitingOnReminder"));
  const sleeping = $derived(
    wakeAt != null &&
      !offline &&
      !stream.error &&
      !connecting &&
      !stream.status.alert &&
      !stream.retryNotice &&
      !waiting &&
      (!running || waitingOnReminder),
  );
  const started = $derived(stream.turnStartedAt ?? agent?.workSince);
  const elapsed = $derived(started != null ? Math.max(0, now - started) : undefined);
  const quiet = $derived(stream.lastActivityAt != null ? now - stream.lastActivityAt : 0);
  const failed = $derived((offline && !connecting) || stream.status.alert || !!stream.error);
  const label = $derived.by(() => {
    if (offline) return machine.state.text;
    if (stream.error) return "Thread unavailable";
    if (connecting) return "Connecting to thread…";
    if (stream.status.alert) return statusText(stream.status);
    if (stream.retryNotice) return stream.retryNotice;
    if (waiting)
      return stream.status.text?.startsWith("Waiting") ? stream.status.text : "Waiting for input";
    if (sleeping && wakeAt != null) {
      return wakeAt * 1000 > now ? `Sleeping until ${wakeTime(wakeAt * 1000)}` : "Wake-up due";
    }
    if (!running) return;
    const entries = stream.transcriptEntries;
    // Hooks can finish out of order, so the last row alone isn't decisive.
    if (stream.activeTurnId) {
      for (let i = entries.length - 1; i >= 0; i--) {
        const entry = entries[i];
        if (entry.turnId !== stream.activeTurnId) break;
        if (entry.kind === "hook" && entry.running) return "Hook running";
      }
    }
    if (agent?.activity) return agent.activity;
    const latest = entries.at(-1);
    if (latest?.turnId === stream.activeTurnId && latest?.running) {
      if (latest.kind === "reasoning") return "Thinking";
      if (latest.kind === "commentary" || latest.kind === "final") return "Writing";
      if (latest.values?.[0]?.verb) return latest.values[0].verb;
    }
    return "Working";
  });
</script>

{#if label}
  <div class="mb-2 flex min-w-0 items-center gap-2 text-small text-muted" data-thread-activity>
    {#if sleeping}
      <MoonStar class="size-3.5 shrink-0 text-working-ink" aria-hidden="true" />
    {:else if connecting || (!failed && !waiting && !stream.retryNotice)}
      <Spinner
        class="size-3.5 shrink-0 text-working-ink motion-reduce:animate-none"
        aria-hidden="true"
      />
    {:else}
      <Dot tone={failed ? "alert" : "warn"} />
    {/if}
    <span role="status" class={["min-w-0 truncate", failed && "text-negative"]} title={label}
      >{label}</span
    >
    {#if connecting && connectingSince != null}
      <span class="shrink-0 tabular-nums">{liveDuration(Math.max(0, now - connectingSince))}</span>
    {:else if running && !sleeping && !offline && !failed}
      {#if elapsed != null}<span class="shrink-0 tabular-nums">{liveDuration(elapsed)}</span>{/if}
      {#if quiet >= 30000 && !waiting && !stream.retryNotice}
        <span class="ml-auto shrink-0 tabular-nums">No update for {liveDuration(quiet)}</span>
      {/if}
    {/if}
  </div>
{/if}
