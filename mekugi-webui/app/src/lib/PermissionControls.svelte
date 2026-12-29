<script lang="ts">
  import type { PermissionProfileListResponse, ThreadSettingsUpdateParams } from "./protocol";
  import Picker from "./ui/Picker.svelte";
  import Switch from "./ui/Switch.svelte";

  const PROFILE_DESCRIPTIONS: Record<string, string> = {
    ":read-only": "Read-only; approvals apply",
    ":workspace": "Workspace; approvals apply",
    ":danger-full-access": "Unrestricted; approvals apply",
  };

  let {
    profiles,
    profile,
    approvalPolicy,
    approvalsReviewer,
    guard,
    compact = false,
    disabled = false,
    onchange,
  }: {
    profiles: PermissionProfileListResponse["data"];
    profile: string;
    approvalPolicy?: string | null;
    approvalsReviewer?: string | null;
    guard?: boolean | null;
    compact?: boolean;
    disabled?: boolean;
    onchange: (
      patch: Pick<
        ThreadSettingsUpdateParams,
        "permissions" | "approvalPolicy" | "remoteWriteGuard"
      >,
    ) => void;
  } = $props();

  const autoReview = $derived(
    approvalsReviewer === "auto_review" || approvalsReviewer === "guardian_subagent",
  );

  const approvalModes = $derived([
    {
      value: "untrusted",
      label: "Untrusted",
      detail: "Ask before untrusted commands and tools",
    },
    {
      value: "on-request",
      label: autoReview ? "Auto review" : "On request",
      detail: autoReview
        ? "Guardian auto-reviews commands and tools needing approval"
        : "Ask when a command or tool needs approval",
    },
    {
      value: "never",
      label: "Never",
      detail: "Never ask for approval; sandbox restrictions still apply",
    },
  ] as const);
</script>

<div class="flex min-w-0 max-w-full flex-wrap items-center gap-1.5">
  {#if profiles.length}
    <Picker
      label="Permissions"
      class="max-w-36"
      confirmed
      value={profile}
      text={profiles.find((p) => p.id === profile)?.label ?? "Permissions"}
      groups={[
        {
          choices: profiles.map((item) => ({
            value: item.id,
            label: item.label,
            detail: item.description ?? PROFILE_DESCRIPTIONS[item.id] ?? undefined,
            disabled: !item.allowed,
          })),
        },
      ]}
      {disabled}
      onchange={(permissions) => onchange({ permissions })}
    />
  {/if}
  {#if approvalPolicy != null}
    <Picker
      label="Approval"
      class="max-w-36"
      confirmed
      value={approvalPolicy}
      text={approvalModes.find((m) => m.value === approvalPolicy)?.label ??
        (approvalPolicy || "Approval")}
      groups={[{ choices: [...approvalModes] }]}
      {disabled}
      onchange={(mode) =>
        onchange({ approvalPolicy: mode as "untrusted" | "on-request" | "never" })}
    />
  {/if}
  {#if guard != null}
    <label class="flex shrink-0 items-center whitespace-nowrap text-small font-medium text-ink">
      <span class:sr-only={compact}>Remote write guard</span>
      <Switch
        label="Remote write guard"
        checked={guard}
        {disabled}
        onchange={(remoteWriteGuard) => onchange({ remoteWriteGuard })}
      />
    </label>
  {/if}
</div>
