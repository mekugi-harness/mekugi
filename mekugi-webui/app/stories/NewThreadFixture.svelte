<script lang="ts">
  import { untrack } from "svelte";
  import { view } from "../src/lib/view.svelte";
  import type { InitialInput } from "../src/lib/attachments";
  import ThreadView from "../src/lib/ThreadView.svelte";
  import { provideSettings } from "../src/lib/settings-context";
  import NewThread from "../src/lib/NewThread.svelte";
  import { AcpMachineState, acp } from "../src/lib/acp.svelte";
  import { Machine, hub } from "../src/lib/hub.svelte";
  import type { Model, ProfileSummary } from "../src/lib/protocol";
  import { TransportError } from "../src/lib/transport";
  import { models } from "./models";

  provideSettings(() => {});
  let opened = $state(false);
  let initial = $state.raw<InitialInput>();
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
    state: mode,
    draft,
    profile,
    workspace,
    geminiProvider = false,
    startGemini = false,
    onstart,
    onconsume,
    image,
    height = "100dvh",
  }: {
    state: "ready" | "loading" | "failed" | "offline";
    draft: string;
    profile?: string;
    workspace: string;
    geminiProvider?: boolean;
    startGemini?: boolean;
    image?: File;
    onconsume?: () => void;
    onstart?: (params: unknown) => void;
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
    machine.draft = {
      text: draft,
      items: image ? [{ id: "shot", file: image, placeholder: "[Image shot.png]" }] : [],
      profile,
    };
    machine.connection = mode === "offline" ? "lost" : "open";
    machine.request = async <T>(
      method: Parameters<typeof machine.request>[0],
      params?: unknown,
    ) => {
      if (method === "profile/list") return { data: fixtureProfiles } as T;
      if (method === "model/list") {
        if (mode === "loading") return new Promise<T>(() => {});
        if (mode === "failed")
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
      if (onstart) {
        if (method === "thread/start")
          return {
            thread: { id: "main", cwd: workspace, status: { type: "idle" }, turns: [] },
            model: models[0].id,
          } as T;
        if (method === "thread/shellCommand") {
          onstart(params);
          return {} as T;
        }
        if (method === "turn/start") {
          onstart(params);
          return { turn: { id: "first" } } as T;
        }
        return { data: [], nextCursor: null } as T;
      }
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
    {#if opened}
      <div class="flex min-w-0 flex-1 flex-col">
        <ThreadView
          machine={target}
          id="main"
          sidebar
          onsidebar={() => {}}
          {initial}
          oninitial={() => {
            initial = undefined;
            onconsume?.();
          }}
        />
      </div>
    {:else}
      <NewThread
        machine={target}
        onopened={(_, input) => {
          initial = input;
          opened = true;
        }}
      />
    {/if}
  {/key}
</div>
