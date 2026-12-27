<script lang="ts">
  import { Switch } from "bits-ui";

  let {
    label,
    checked,
    disabled = false,
    onchange,
  }: {
    label: string;
    checked: boolean;
    disabled?: boolean;
    onchange: (value: boolean) => void;
  } = $props();
</script>

<Switch.Root
  aria-label={label}
  {disabled}
  class="group flex min-h-10 min-w-11 shrink-0 items-center justify-end rounded-control max-md:min-h-11 pointer-coarse:min-h-11"
  bind:checked={() => checked, onchange}
>
  <span
    class="flex h-5 w-8.5 items-center rounded-full bg-muted p-0.5 transition-colors group-aria-checked:bg-primary"
  >
    <Switch.Thumb
      class="size-4 rounded-full bg-on-primary shadow-xs transition-transform group-aria-checked:translate-x-3.5"
    />
  </span>
</Switch.Root>
