<script lang="ts">
  import type { PermissionProfileListResponse, ThreadSettingsUpdateParams } from "./protocol";
  import Picker from "./ui/Picker.svelte";
  import Switch from "./ui/Switch.svelte";

  let {
    profiles,
    profile,
    guard,
    compact = false,
    disabled = false,
    onchange,
  }: {
    profiles: PermissionProfileListResponse["data"];
    profile: string;
    guard?: boolean | null;
    compact?: boolean;
    disabled?: boolean;
    onchange: (patch: Pick<ThreadSettingsUpdateParams, "permissions" | "remoteWriteGuard">) => void;
  } = $props();
</script>

<div class="flex min-w-0 max-w-full items-center gap-1.5">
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
            detail: item.description ?? undefined,
            disabled: !item.allowed,
          })),
        },
      ]}
      {disabled}
      onchange={(permissions) => onchange({ permissions })}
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
