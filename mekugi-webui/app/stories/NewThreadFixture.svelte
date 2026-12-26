<script lang="ts">
  import { untrack } from "svelte";
  import { view } from "../src/lib/view.svelte";
  import NewThread from "../src/lib/NewThread.svelte";
  import { AcpMachineState, acp } from "../src/lib/acp.svelte";
  import { Machine, hub } from "../src/lib/hub.svelte";
  import type { Model, ProfileSummary } from "../src/lib/protocol";
  import { TransportError } from "../src/lib/transport";
  import { models } from "./models";

  const fixtureProfiles: ProfileSummary[] = [
    { id: null, providerId: "openai", baseUrl: null, isDefault: true },
    {
      id: "birch",
      providerId: "birch",
      baseUrl: "https://birch.example/v1",
      isDefault: false,
    },
    {
      id: "juniper",
      providerId: "juniper",
      baseUrl: "https://juniper.example/v1",
      isDefault: false,
    },
    {
      id: "juniper-quick",
      providerId: "juniper",
      baseUrl: "https://juniper.example/v1",
      isDefault: false,
    },
  ];
  const profileModels: Record<string, Model[]> = {
    "juniper-quick": [
      {
        ...models[0],
        id: "sprout-quick",
        model: "sprout-quick",
        displayName: "Sprout Quick Edition",
        isDefault: true,
      },
    ],
  };

  let {
    state,
    draft,
    profile,
    workspace,
    geminiProvider = false,
    startGemini = false,
    height = "100dvh",
  }: {
    state: "ready" | "loading" | "failed" | "offline";
    draft: string;
    profile?: string;
    workspace: string;
    geminiProvider?: boolean;
    startGemini?: boolean;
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
    machine.draft = { text: draft, items: [], profile };
    machine.connection = state === "offline" ? "lost" : "open";
    machine.request = async <T>(
      method: Parameters<typeof machine.request>[0],
      params?: unknown,
    ) => {
      if (method === "profile/list") return { data: fixtureProfiles } as T;
      if (method === "model/list") {
        if (state === "loading") return new Promise<T>(() => {});
        if (state === "failed")
          throw new TransportError("Could not read the model catalog.", "refused");
        const { profile: selected } = params as { profile?: string };
        return { data: (selected && profileModels[selected]) || models } as T;
      }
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
    const previous = untrack(() => ({ acpAgent: view.acpAgent, newAcp: view.newAcp }));
    if (startGemini) Object.assign(view, { acpAgent: "gemini", newAcp: true });
    if (geminiProvider || startGemini) {
      const acpState = new AcpMachineState(target);
      acpState.connection = "open";
      acpState.agents = [{ id: "gemini", label: "Gemini", kind: "gemini", ready: true }];
      acpState.agentAuthDetails.set("gemini", { defaultAccountId: "ada@example.org" });
      acpState.agentConfigHints.set("gemini", {
        models: {
          currentModelId: "2",
          availableModels: [
            { modelId: "1", name: "Gemini 3 Flash", description: "Fast everyday reasoning" },
            { modelId: "2", name: "Gemini 3 Pro", description: "Deep coding and analysis" },
          ],
        },
      });
      acpState.ensureCatalog = async () => {};
      acp.machines.set(target.id, acpState);
    }
    return () => {
      Object.assign(view, previous);
      acp.machines.delete(target.id);
      hub.machines = [];
    };
  });
</script>

<div class="flex" style:height>
  {#key target}
    <NewThread machine={target} onopened={() => {}} />
  {/key}
</div>
