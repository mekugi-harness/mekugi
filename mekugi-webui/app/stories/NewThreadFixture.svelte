<script lang="ts">
  import { untrack } from "svelte";
  import { view } from "../src/lib/view.svelte";
  import type { InitialInput } from "../src/lib/attachments";
  import ThreadView from "../src/lib/ThreadView.svelte";
  import { provideSettings } from "../src/lib/settings-context";
  import NewThread from "../src/lib/NewThread.svelte";
  import { Machine, hub } from "../src/lib/hub.svelte";
  import type { Model, ProfileSummary } from "../src/lib/protocol";
  import { TransportError } from "../src/lib/transport";
  import { geminiCatalog, models } from "./models";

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
    onrequest,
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
    onrequest?: (method: string, params: unknown) => void;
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
    if (geminiProvider || startGemini)
      machine.gemini = { saved: geminiCatalog.gemini.accounts, catalog: geminiCatalog };
    machine.request = async <T>(
      method: Parameters<typeof machine.request>[0],
      params?: unknown,
    ) => {
      onrequest?.(method, params);
      if (method === "profile/list") return { data: fixtureProfiles } as T;
      if (method === "model/list") {
        const { modelProvider, geminiAccountId, threadId } = params as {
          modelProvider?: string;
          geminiAccountId?: string;
          threadId?: string;
        };
        if (modelProvider === "gemini-web" || (startGemini && threadId)) {
          if (geminiAccountId)
            return {
              ...geminiCatalog,
              gemini: { ...geminiCatalog.gemini, selectedId: geminiAccountId },
              data: [
                {
                  ...geminiCatalog.data[0],
                  id: "92",
                  model: "92",
                  displayName: "Backup model",
                  isDefault: true,
                },
              ],
            } as T;
          return geminiCatalog as T;
        }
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
        if (method === "thread/start" && startGemini) {
          const modelProvider = "gemini-web";
          return {
            modelProvider,
            thread: {
              id: "main",
              cwd: workspace,
              modelProvider,
              status: { type: "idle" },
              turns: [],
              capabilities: {
                fork: false,
                sideThread: false,
                revert: false,
                rollback: false,
                reset: true,
              },
            },
            model: geminiCatalog.data[1].id,
          } as T;
        }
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
    const previous = untrack(() => ({ ...view }));
    Object.assign(view, {
      machine: target.id,
      newThread: true,
      provider: startGemini ? "gemini-web" : undefined,
      acpAgent: undefined,
      newAcp: false,
    });
    return () => {
      Object.assign(view, previous);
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
