<script lang="ts">
  import Sidebar from "../src/lib/Sidebar.svelte";
  import type { SidebarUsageState } from "../src/lib/usage";
  import { provideSettings } from "../src/lib/Settings.svelte";
  import { hub, Machine, threadStateId, type ThreadCardState } from "../src/lib/hub.svelte";
  import type { Listed } from "../src/lib/protocol";
  import { view } from "../src/lib/view.svelte";

  let {
    machine,
    extraMachines = [],
    threads,
    selected,
    status,
    workspaceList = false,
    pinnedIds = [],
    unreadIds = [],
    usage,
  }: {
    machine: string;
    extraMachines?: string[];
    threads: Listed[];
    selected: string;
    status: "ready" | "offline" | "loading" | "failed" | "unconfigured";
    workspaceList?: boolean;
    pinnedIds?: string[];
    unreadIds?: string[];
    usage?: SidebarUsageState;
  } = $props();

  const noop = () => {};
  provideSettings(noop);
  $effect.pre(() => {
    // Seed the list projection only. Never start the connector.
    const target = new Machine(machine, "https://example.invalid", "fixture", "preview");
    target.connection = status === "offline" ? "lost" : "open";
    target.refreshing = status === "loading";
    target.listError = status === "failed";
    target.sessions = threads;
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
      hub.machines = [];
      hub.threadStates.clear();
      view.allMachines = undefined;
      view.machine = view.session = undefined;
    };
  });
</script>

<div style="width: min(17rem, 100%); height: 100dvh;">
  <Sidebar onhide={noop} onmachines={noop} onswitcher={noop} onnavigate={noop} {usage} />
</div>
