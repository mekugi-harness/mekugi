<script lang="ts">
  // Escape can make :focus-visible match a pointer-opened dialog's trigger.
  // Highlight controls only after navigation, including for autofocus.
  function navigate(event: KeyboardEvent) {
    const { key, target } = event;
    const shortcut =
      (event.metaKey || event.ctrlKey) && ["k", "\\", "."].includes(key.toLowerCase());
    const editing =
      target instanceof HTMLElement &&
      (target.isContentEditable || target.matches("input, textarea"));
    if (
      key === "Tab" ||
      shortcut ||
      (!editing &&
        (key.startsWith("Arrow") ||
          ["Home", "End", "PageUp", "PageDown", "Enter", " "].includes(key)))
    ) {
      document.documentElement.setAttribute("data-keyboard-focus", "");
    }
  }
</script>

<svelte:window
  onpointerdowncapture={() => document.documentElement.removeAttribute("data-keyboard-focus")}
  onkeydowncapture={navigate}
/>
