<script lang="ts" module>
  type Scene = "list" | "loading" | "list-error" | "empty" | "edits" | "no-edits" | "preview-error";
</script>

<script lang="ts">
  import Rewind from "../src/lib/Rewind.svelte";
  import { Machine } from "../src/lib/hub.svelte";

  let { scene, busy = false }: { scene: Scene; busy?: boolean } = $props();

  const machine = new Machine("Studio laptop", "https://studio.example.invalid", "story", "rewind");
  machine.request = async <T>(method: string): Promise<T> => {
    switch (method) {
      case "thread/turns/list":
        if (scene === "loading") return new Promise<T>(() => {});
        if (scene === "list-error") throw Error("Could not load user messages.");
        return {
          data:
            scene === "empty"
              ? []
              : [
                  {
                    id: "turn",
                    status: "completed",
                    items: [
                      {
                        type: "userMessage",
                        id: "first",
                        content: [{ type: "text", text: "Check the parser." }],
                      },
                      {
                        type: "userMessage",
                        id: "follow-up",
                        content: [{ type: "text", text: "Check reopened sessions too." }],
                      },
                    ],
                  },
                ],
          nextCursor: null,
        } as T;
      case "thread/revert/preview":
        if (scene === "preview-error") throw Error("Could not preview captured edits.");
        return {
          changeIds: scene === "edits" ? ["workspace-edit"] : [],
          reason: scene === "edits" ? null : "No captured workspace edits.",
        } as T;
      default:
        // These review scenes must never modify history or contact a host.
        throw Error("Only listing and previewing are available in this story.");
    }
  };
</script>

{#key scene}
  <Rewind {machine} thread="standalone-preview" {busy} onclose={() => {}} />
{/key}
