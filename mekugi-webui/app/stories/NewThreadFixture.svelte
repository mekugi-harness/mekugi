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
    machine.request = async <T>(
      method: Parameters<typeof machine.request>[0],
      params?: unknown,
    ) => {
      if (
        method === "thread/presets/list" &&
        (params as { cwd?: string }).cwd === (workspace || undefined)
      )
        return { presets: { 2: { label: "Review changes", input: "Review the changes." } } } as T;
      if (
        method === "skills/list" &&
        (params as { cwds?: string[] }).cwds?.[0] === (workspace || undefined)
      )
        return {
          data: [
            {
              skills: [
                { name: "review", enabled: true, path: workspace + "/review/SKILL.md" },
                {
                  name: "authoring-skill",
                  enabled: true,
                  path: workspace + "/authoring-skill/SKILL.md",
                  description:
                    "Author, create, update, review, or rename agent skills from any project, including registration and public projection.",
                },
              ],
            },
          ],
        } as T;
      if (
        method === "thread/files/search" &&
        (params as { threadId: string }).threadId === "recent"
      )
        return { paths: ["src/index.ts"] } as T;
      throw new Error("Unexpected request");
    };
    machine.resource = async <T>() => ({ mime: null }) as T;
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
