<script lang="ts">
  import NewThread from "../src/lib/NewThread.svelte";
  import { Machine, hub } from "../src/lib/hub.svelte";
  import { models } from "./models";

  let {
    state,
    draft,
    workspace,
    height = "100dvh",
  }: {
    state: "ready" | "loading" | "failed" | "offline";
    draft: string;
    workspace: string;
    height?: string;
  } = $props();

  const target = $derived.by(() => {
    const machine = new Machine("Studio laptop", "https://example.invalid", "fixture", "preview");
    machine.sessions = workspace
      ? [
          { id: "tree", workspace: workspace + "/.worktrees/local/tickets", status: {} },
          { id: "recent", workspace, status: {} },
        ]
      : [];
    machine.draft = { text: draft, items: [] };
    machine.connection = state === "offline" ? "lost" : "open";
    return machine;
  });

  $effect.pre(() => {
    hub.machines = [target];
    return () => {
      hub.machines = [];
    };
  });

  const startOptions: typeof hub.startOptions = async () => {
    if (state === "loading") return new Promise(() => {});
    if (state === "failed") return { error: "Could not read the model catalog." };
    return { models, defaultModel: models[0].id };
  };
</script>

<div class="flex" style:height>
  {#key target}
    <NewThread machine={target} {startOptions} onopened={() => {}} />
  {/key}
</div>
