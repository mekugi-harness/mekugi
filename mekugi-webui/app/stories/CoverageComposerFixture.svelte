<script lang="ts">
  import { onMount, untrack } from "svelte";
  import type { InitialInput } from "../src/lib/attachments";
  import ThreadDocks from "../src/lib/ThreadDocks.svelte";
  import type { VoiceControls } from "../src/lib/dictation.svelte";
  import Composer from "../src/lib/Composer.svelte";
  import { Machine } from "../src/lib/hub.svelte";
  import { GEMINI_WEB, type Status } from "../src/lib/protocol";
  import { semantic } from "../src/lib/semantic.svelte";
  import { Stream, streams } from "../src/lib/stream.svelte";
  import { geminiCatalog, models } from "./models";

  let {
    draft,
    draftError,
    onSteer,
    onSettingsUpdate,
    speech,
    status,
    mode = "ready",
    attachedFile = false,
    waiting = false,
    quiet = false,
    hookRunning = false,
    sleeping = false,
    connecting = false,
    fullAccess = false,
    gemini = false,
    pendingCatalog,
  }: {
    draft: string;
    draftError?: string;
    onSteer?: (params: unknown) => void;
    onSettingsUpdate?: (params: unknown) => void;
    speech?: VoiceControls;
    status?: Status;
    mode?: "ready" | "working" | "offline" | "delegate" | "one-off" | "hook-review";
    attachedFile?: boolean;
    waiting?: boolean;
    quiet?: boolean;
    hookRunning?: boolean;
    sleeping?: boolean;
    connecting?: boolean;
    fullAccess?: boolean;
    gemini?: boolean;
    pendingCatalog?: "cached" | "cold";
  } = $props();
  const machine = new Machine(
    "Studio laptop",
    "https://studio.example.invalid",
    "fixture",
    "composer",
  );
  class DraftStream extends Stream {
    override get machine() {
      return machine;
    }
    override get threadId() {
      return "preview";
    }
    override get attached() {
      return true;
    }
  }
  const stream = new DraftStream();
  if (untrack(() => pendingCatalog === "cached")) {
    machine.gemini = { saved: geminiCatalog.gemini.accounts, catalog: geminiCatalog };
  }
  stream.session = {
    thread: "preview",
    workspace: "/work/mekugi",
    model: untrack(() => (pendingCatalog ? "2" : models[0].id)),
    effort: "medium",
    ...untrack(() =>
      gemini
        ? {
            modelProvider: GEMINI_WEB,
            permissionProfile: ":workspace",
            approvalPolicy: "on-request" as const,
            remoteWriteGuard: true,
          }
        : fullAccess
          ? { permissionProfile: ":danger-full-access", approvalPolicy: "never" as const }
          : {},
    ),
  };
  stream.family = { root: "preview", threads: ["preview", "check"] };
  stream.roster = {
    total: 2,
    agents: [
      {
        name: "/root",
        label: "main",
        state: "idle",
        context: 48000,
        window: 128000,
        activity: "Reading src/main.ts",
      },
      { name: "/root/check", label: "check", role: "Reviewer", state: "working" },
    ],
  };

  let initial = $state<InitialInput>();
  let composer = $state<ReturnType<typeof Composer>>();
  const queue = ["First follow-up", "Second follow-up"].map((text, i) => ({
    id: String(i),
    kind: "message",
    clientUserMessageId: "client-" + i,
    responsesapiClientMetadata: null,
    input: [{ type: "text", text, text_elements: [] }],
  }));
  const responses = {
    "hooks/list": { data: [] },
    "model/list": { data: models, nextCursor: null },
    "permissionProfile/list": {
      data: untrack(() =>
        gemini
          ? [
              { id: ":workspace", label: "Workspace", description: null, allowed: true },
              { id: ":danger-full-access", label: "Full access", description: null, allowed: true },
            ]
          : fullAccess
            ? [
                {
                  id: ":danger-full-access",
                  label: "Full access",
                  description: null,
                  allowed: true,
                },
              ]
            : [],
      ),
      nextCursor: null,
    },
    "skills/list": {
      data: [
        {
          cwd: "/work/mekugi",
          errors: [],
          skills: [
            {
              name: "commit",
              description: "Review and record focused changes",
              path: "/work/mekugi/skills/commit/SKILL.md",
              scope: "repo",
              enabled: true,
              pluginId: null,
            },
          ],
        },
      ],
    },
    "thread/files/search": { paths: ["docs/reconnect.md", "notes/reconnect-tests.md"] },
    "thread/presets/list": { presets: {} },

    "thread/awayMode": {
      state: { familyId: "preview", rootThreadId: "preview", enabled: false, revision: 1 },
    },
  };
  let messages = queue;
  const request: typeof machine.request = async <T>(
    method: Parameters<typeof machine.request>[0],
    params?: unknown,
  ) => {
    if (pendingCatalog && method === "model/list") return new Promise<T>(() => {});
    if (mode === "hook-review" && method === "hooks/list") return new Promise<T>(() => {});
    if (method === "turn/steer" && onSteer) {
      onSteer(params);
      return { turnId: "turn-1" } as T;
    }
    if (method === "thread/settings/update") {
      onSettingsUpdate?.(params);
      const patch = params as {
        permissions?: string;
        approvalPolicy?: "untrusted" | "on-request" | "never";
        remoteWriteGuard?: boolean;
      };
      if (stream.session) {
        stream.session = {
          ...stream.session,
          ...(patch.permissions !== undefined ? { permissionProfile: patch.permissions } : {}),
          ...(patch.approvalPolicy !== undefined ? { approvalPolicy: patch.approvalPolicy } : {}),
          ...(patch.remoteWriteGuard !== undefined
            ? { remoteWriteGuard: patch.remoteWriteGuard }
            : {}),
        };
      }
      return { remoteWriteGuard: stream.session?.remoteWriteGuard ?? null } as T;
    }
    if (method === "thread/queue/list")
      return { data: waiting ? messages : [], nextCursor: null } as T;
    if (method === "thread/queue/take") {
      const id = (params as { queuedSubmissionIds: string[] }).queuedSubmissionIds[0];
      const data = messages.filter((item) => item.id === id);
      messages = messages.filter((item) => item.id !== id);
      return { data } as T;
    }
    if (method in responses) return responses[method as keyof typeof responses] as T;
    throw new Error("Interactive preview: this action does not run on an execution machine.");
  };
  machine.request = request;
  let shown = $state(false);
  $effect.pre(() => {
    stream.status = status ?? {};
    stream.turnStartedAt = 1000;
    stream.lastActivityAt = quiet ? 2000 : 60000;
    machine.wakeups = sleeping ? { preview: Math.floor(Date.now() / 1000) + 300 } : {};
    machine.connection = connecting ? "connecting" : mode === "offline" ? "lost" : "open";
    stream.activeTurnId = mode === "working" ? "turn-1" : undefined;
    stream.main = {
      order: hookRunning ? [1, 2] : [],
      entries: hookRunning
        ? {
            1: { seq: 1, position: 1, turnId: "turn-1", kind: "final", text: "Done." },
            2: { seq: 2, position: 2, turnId: "turn-1", kind: "hook", running: true },
          }
        : {},
      questions: [],
    };
  });
  onMount(() => {
    const previous = streams.current;
    streams.current = stream;
    semantic.connect("preview", machine);
    void semantic.reviewHooks(true);
    shown = true;
    return () => {
      semantic.release("preview", machine);
      streams.current = previous;
    };
  });
  $effect.pre(() => {
    if (!shown) return;
    const editor = untrack(() => semantic.editor(machine, "preview"));
    const item = {
      id: "fixture-file",
      file: new File(["Reconnecting keeps the last known threads."], "reconnect.md", {
        type: "text/markdown",
      }),
      placeholder: "[reconnect.md]",
    };
    editor.text = draft + (attachedFile ? " " + item.placeholder : "");
    editor.items = attachedFile ? [item] : [];
    initial = draftError
      ? {
          started: { thread: { id: "preview" } } as InitialInput["started"],
          text: editor.text,
          items: editor.items,
          attachments: [],
          draftError,
        }
      : undefined;
  });
</script>

<div class="flex min-h-[34rem] flex-col justify-end bg-surface">
  {#if shown}
    {#key JSON.stringify([draft, attachedFile])}
      {#if waiting}<ThreadDocks onedit={(source, id) => composer?.editMessage(source, id)} />{/if}
      <Composer
        bind:this={composer}
        {machine}
        {speech}
        now={sleeping ? Date.now() : 61000}
        thread="preview"
        input={{ stoppable: mode === "working" }}
        agent={mode === "delegate" ? "/root/check" : "/root"}
        role={mode === "delegate" ? "Reviewer" : undefined}
        {initial}
        oninitial={() => (initial = undefined)}
        oneOffOpen={false}
        inOneOff={mode === "one-off"}
        ononeoff={async () => undefined}
        onarchive={async () => undefined}
        unavailable={mode === "offline"
          ? "Reconnect to send messages on Studio laptop."
          : undefined}
      />
    {/key}
  {/if}
</div>
