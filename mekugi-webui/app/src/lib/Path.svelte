<script lang="ts">
  // Geometry-only elision. Keep the full source and its original LTR order for
  // selection, accessibility and copy while the overflow marker sits on the left.
  let { path, title = path }: { path: string; title?: string } = $props();
</script>

<span class="path inline-block max-w-full min-w-0 truncate text-left align-bottom" {title}
  ><bdi>{path}</bdi></span
>

<style>
  .path {
    direction: rtl;
  }
  .path bdi {
    direction: ltr;
  }
</style>
