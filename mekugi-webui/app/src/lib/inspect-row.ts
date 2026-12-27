// The real button owns keyboard activation. Delegate pointer clicks from the
// row so selecting text and using nested links and disclosures still work.
export function inspectRow(node: HTMLElement) {
  function click(event: MouseEvent) {
    if (
      event.defaultPrevented ||
      !(event.target instanceof Element) ||
      event.target.closest(
        "a,button,summary,input,textarea,select,audio,video,[role=button],[role=link],[data-inline-details]",
      ) ||
      document.getSelection()?.isCollapsed === false
    )
      return;
    // A tool disclosure takes precedence over the enclosing entry's inspector.
    event.preventDefault();
    node.querySelector<HTMLButtonElement>(":scope > .inspect")?.click();
  }
  node.addEventListener("click", click);
  return () => node.removeEventListener("click", click);
}
