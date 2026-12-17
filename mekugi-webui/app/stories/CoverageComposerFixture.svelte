<script lang="ts">
  import { onMount } from "svelte";
  import Composer from "../src/lib/Composer.svelte";
  import { Machine } from "../src/lib/hub.svelte";
  import { semantic } from "../src/lib/semantic.svelte";
  import { Stream, streams } from "../src/lib/stream.svelte";
  import { models } from "./models";

  let {
    draft,
    mode = "ready",
    attachedFile = false,
  }: {
    draft: string;
    mode?: "ready" | "working" | "offline" | "delegate" | "one-off" | "hook-review";
    attachedFile?: boolean;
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
  stream.session = {
    thread: "preview",
    workspace: "/work/mekugi",
    model: models[0].id,
    effort: "medium",
  };
  stream.family = { root: "preview", threads: ["preview", "check"] };
  stream.roster = {
    total: 2,
    agents: [
      { name: "/root", label: "main", state: "idle" },
      { name: "/root/check", label: "check", role: "Reviewer", state: "working" },
    ],
  };

  const responses = {
    "hooks/list": { data: [] },
    "model/list": { data: models, nextCursor: null },
    "permissionProfile/list": { data: [], nextCursor: null },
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
    "thread/queue/list": { data: [], nextCursor: null },
    "thread/awayMode": {
      state: { familyId: "preview", rootThreadId: "preview", enabled: false, revision: 1 },
    },
  };
  const request: typeof machine.request = async <T>(
    method: Parameters<typeof machine.request>[0],
  ) => {
    if (mode === "hook-review" && method === "hooks/list") return new Promise<T>(() => {});
    if (method in responses) return responses[method as keyof typeof responses] as T;
    throw new Error("Interactive preview: this action does not run on an execution machine.");
  };
  machine.request = request;
  let shown = $state(false);
  $effect.pre(() => {
    machine.connection = mode === "offline" ? "lost" : "open";
    stream.activeTurnId = mode === "working" ? "turn-1" : undefined;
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
    const editor = semantic.editor(machine, "preview");
    const item = {
      id: "fixture-file",
      file: new File(["Reconnecting keeps the last known threads."], "reconnect.md", {
        type: "text/markdown",
      }),
      placeholder: "[reconnect.md]",
    };
    editor.text = draft + (attachedFile ? " " + item.placeholder : "");
    editor.items = attachedFile ? [item] : [];
  });
</script>

<div class="flex min-h-[34rem] items-end bg-surface">
  {#if shown}
    {#key JSON.stringify([draft, attachedFile])}
      <Composer
        {machine}
        thread="preview"
        input={{ stoppable: mode === "working" }}
        agent={mode === "delegate" ? "/root/check" : "/root"}
        role={mode === "delegate" ? "Reviewer" : undefined}
        oninitial={() => {}}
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
