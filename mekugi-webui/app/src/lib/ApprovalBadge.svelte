<script lang="ts">
  import type { ActivityApproval } from "./protocol";
  import Tag from "./ui/Tag.svelte";

  let { approval }: { approval: ActivityApproval } = $props();

  const labels: Record<ActivityApproval, string> = {
    pending: "Pending Approval",
    approved: "Approved",
    approvedForSession: "Approved for this session",
    denied: "Denied",
  };
</script>

<Tag tone={approval === "pending" ? "live" : approval === "denied" ? "negative" : "neutral"}>
  {labels[approval]}
</Tag>
