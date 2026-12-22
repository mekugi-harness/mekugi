<script lang="ts">
  let {
    size = 20,
    kind = "agy",
    class: extra = "",
  }: {
    size?: number;
    kind?: "agy" | "acp";
    class?: string;
  } = $props();
</script>

{#if kind === "agy"}
  <!-- Minimal monochrome Antigravity mark: lifted delta with floating orbital arc -->
  <svg
    width={size}
    height={size}
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.85"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
    class={["shrink-0", extra]}
  >
    <path d="M5.5 19.5 12 4.5l6.5 15" />
    <path d="M8.4 13.75c2.2-1.15 5-1.15 7.2 0" />
    <circle cx="12" cy="18.25" r="1.25" fill="currentColor" stroke="none" />
  </svg>
{:else}
  <!-- Minimal monochrome generic ACP protocol glyph -->
  <svg
    width={size}
    height={size}
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.75"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
    class={["shrink-0", extra]}
  >
    <rect x="3.5" y="4.5" width="17" height="15" rx="3" />
    <path d="M8 10l2.75 2L8 14" />
    <path d="M13.25 14H16.5" />
  </svg>
{/if}
