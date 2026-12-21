<script lang="ts">
  import { onMount } from "svelte";
  import { hub, Machine } from "../src/lib/hub.svelte";
  import type { Listed } from "../src/lib/protocol";
  import QuickSwitcher from "../src/lib/QuickSwitcher.svelte";
  import { provideSettings } from "../src/lib/Settings.svelte";
  import Workbench from "../src/lib/Workbench.svelte";
  import { view } from "../src/lib/view.svelte";

  let {
    connection = "open",
    threads = [],
    refreshing = false,
    listError = false,
    workspace,
    allMachines = false,
    switcher = false,
  }: {
    connection?: Machine["connection"];
    threads?: Listed[];
    refreshing?: boolean;
    listError?: boolean;
    workspace?: string;
    allMachines?: boolean;
    switcher?: boolean;
  } = $props();

  const noop = () => {};
  provideSettings(noop);
  const main = new Machine("Studio laptop", "https://studio.example.invalid", "fixture", "studio");
  const other = new Machine(
    "Build workstation",
    "https://build.example.invalid",
    "fixture",
    "build",
  );
  other.connection = "open";
  other.sessions = [{ id: "release", title: "Prepare release", status: { running: true } }];
  let showSwitcher = $state(true);
  let mounted = $state(false);
  main.retry = noop;
  main.refreshThreads = async () => {};

  onMount(() => {
    const previous = {
      machines: hub.machines,
      machine: view.machine,
      session: view.session,
      workspace: view.workspace,
    };
    hub.machines = [main, other];
    view.machine = allMachines ? undefined : main.id;
    view.session = undefined;
    mounted = true;
    return () => {
      hub.machines = previous.machines;
      view.machine = previous.machine;
      view.session = previous.session;
      view.workspace = previous.workspace;
    };
  });

  $effect.pre(() => {
    main.connection = connection;
    main.sessions = threads;
    main.refreshing = refreshing;
    main.listError = listError;
    if (mounted) view.workspace = workspace;
  });
</script>

<div class="h-dvh">
  <Workbench
    machine={allMachines ? undefined : main}
    sidebar={false}
    onsidebar={noop}
    onmachines={noop}
  />
  {#if switcher && showSwitcher}
    <QuickSwitcher onclose={() => (showSwitcher = false)} ontogglesidebar={noop} />
  {/if}
</div>
