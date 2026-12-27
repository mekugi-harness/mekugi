<script lang="ts">
  import { onMount } from "svelte";
  import Sidebar from "../src/lib/Sidebar.svelte";
  import type { SidebarUsageState } from "../src/lib/usage";
  import { provideSettings } from "../src/lib/Settings.svelte";
  import { AcpMachineState, acp, acpThreadStateId } from "../src/lib/acp.svelte";
  import { hub, Machine, threadStateId } from "../src/lib/hub.svelte";
  import type { Listed } from "../src/lib/protocol";
  import { view } from "../src/lib/view.svelte";

  let {
    actions = false,
    machine,
    extraMachines = [],
    threads,
    selected,
    wakeups = {},
    status,
    workspaceList = false,
    pinnedIds = [],
    unreadIds = [],
    usage,
    geminiThreads = [],
  }: {
    actions?: boolean;
    machine: string;
    extraMachines?: string[];
    threads: Listed[];
    selected: string;
    wakeups?: Record<string, number>;
    status: "ready" | "offline" | "loading" | "failed" | "unconfigured";
    workspaceList?: boolean;
    pinnedIds?: string[];
    unreadIds?: string[];
    usage?: SidebarUsageState;
    geminiThreads?: Listed[];
  } = $props();

  let container: HTMLDivElement;
  onMount(() => {
    if (actions)
      container
        .querySelector<HTMLButtonElement>('button[aria-label^="Thread actions for "]')
        ?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  });

  const noop = () => {};
  provideSettings(noop);
  $effect.pre(() => {
    // Seed the list projection only. Never start the connector.
    const target = new Machine(machine, "https://example.invalid", "fixture", "preview");
    target.connection = status === "offline" ? "lost" : "open";
    target.refreshing = status === "loading";
    target.listError = status === "failed";
    target.sessions = threads;
    target.wakeups = wakeups;
    const others = extraMachines.map((label, i) => {
      const extra = new Machine(label, `https://example-${i + 2}.invalid`, "fixture", `extra-${i}`);
      extra.connection = "open";
      extra.sessions = [
        {
          id: "selected",
          title: "Review release",
          workspace: "/projects/release",
          status: {},
          updated: Date.now(),
        },
      ];
      return extra;
    });
    hub.machines = status === "unconfigured" ? [] : [target, ...others];
    if (geminiThreads.length > 0 && status !== "unconfigured") {
      const acpState = new AcpMachineState(target);
      acpState.connection = "open";
      acpState.agents = [
        {
          id: "gemini",
          label: "Gemini",
          kind: "gemini",
          ready: true,
          agentCapabilities: { sessionCapabilities: { close: {}, setTitle: {} } },
        },
      ];
      acpState.rows = geminiThreads.map((t) => ({
        key: `${target.id}\0gemini\0${t.id}`,
        stateId: acpThreadStateId("gemini", t.id),
        owner: target,
        agentId: "gemini",
        agentLabel: "Gemini",
        agentKind: "gemini",
        sessionId: t.id,
        thread: t,
      }));
      acp.machines.set(target.id, acpState);
    }
    hub.threadStates.clear();
    for (const id of new Set([...pinnedIds, ...unreadIds])) {
      hub.threadStates.set(threadStateId(target.id, id), {
        machineId: target.id,
        threadId: id,
        ...(pinnedIds.includes(id) ? { pinned: true } : {}),
        ...(unreadIds.includes(id) ? { unread: true } : {}),
      });
    }
    view.machine = workspaceList && others.length ? undefined : target.id;
    view.allMachines = !workspaceList && others.length > 0;
    view.session = workspaceList ? undefined : selected;
    return () => {
      acp.machines.delete(target.id);
      hub.machines = [];
      hub.threadStates.clear();
      view.allMachines = undefined;
      view.machine = view.session = undefined;
    };
  });
</script>

<div bind:this={container} style="width: min(17rem, 100%); height: 100dvh;">
  <Sidebar
    onhide={noop}
    onmachines={noop}
    onswitcher={noop}
    onnotifications={noop}
    onnavigate={noop}
    {usage}
  />
</div>
