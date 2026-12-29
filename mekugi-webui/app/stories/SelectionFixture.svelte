<script lang="ts">
  import { onMount } from "svelte";
  import { Machine } from "../src/lib/hub.svelte";
  import { provideSettings } from "../src/lib/settings-context";
  import { semantic } from "../src/lib/semantic.svelte";
  import ThreadView from "../src/lib/ThreadView.svelte";
  import * as Tooltip from "../src/lib/ui/tooltip";

  provideSettings(() => {});
  let { onstart }: { onstart: (params: unknown) => void } = $props();
  let container: HTMLDivElement;
  const machine = new Machine("Laptop", "https://example.invalid", "fixture", "selection");
  machine.connection = "open";
  semantic.editor(machine, "main").text = "Keep this draft";
  const items = [
    {
      id: "why",
      type: "agentMessage",
      text: "The **parallel runner** finishes in seven minutes. [Build plan](build.txt#L1)",
    },
    {
      id: "ask",
      type: "agentMessage",
      delivery: "async",
      text: "Which runner should I use?",
      questions: [
        {
          id: "runner",
          header: "Release",
          question: "Which runner should I use?",
          options: [{ label: "Standard", recommended: true }],
        },
      ],
    },
  ];
  machine.resource = async <T>() => ({ text: "fast runner" }) as T;
  machine.request = async <T>(method: string, params?: unknown) => {
    switch (method) {
      case "thread/resume":
        return {
          thread: {
            id: "main",
            name: "Release build",
            cwd: "/repo",
            status: { type: "idle" },
            turns: [{ id: "turn", status: "completed", items }],
          },
        } as T;
      case "thread/fork":
        return { thread: { id: "side" } } as T;
      case "turn/start":
        onstart(params);
        return { turn: { id: "reply" } } as T;
      case "thread/presets/list":
        return { presets: {} } as T;
      default:
        return { data: [], nextCursor: null } as T;
    }
  };

  onMount(() => {
    const observer = new MutationObserver(() => {
      const phrase = container.querySelector("[data-entry] strong");
      if (!phrase) return;
      observer.disconnect();
      document.getSelection()?.selectAllChildren(phrase);
    });
    observer.observe(container, { childList: true, subtree: true });
    return () => observer.disconnect();
  });
</script>

<Tooltip.Provider>
  <div bind:this={container} class="flex h-dvh flex-col bg-surface">
    <ThreadView {machine} id="main" sidebar onsidebar={() => {}} oninitial={() => {}} />
  </div>
</Tooltip.Provider>
