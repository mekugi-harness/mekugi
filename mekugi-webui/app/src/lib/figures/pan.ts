// Enhance the existing scrollport. Touch, keyboard, scrollbars and two-axis
// trackpads keep their native scrolling and bounds.
export function panFigure(frame: HTMLElement) {
  const listeners = new AbortController();
  const { signal } = listeners;
  let start: PointerEvent | undefined;
  let left = 0;
  let top = 0;

  function down(event: PointerEvent) {
    if (
      event.pointerType === "touch" ||
      event.button !== 0 ||
      !event.isPrimary ||
      event.shiftKey ||
      !(event.target instanceof Element) ||
      event.target.closest("a") ||
      (frame.scrollWidth <= frame.clientWidth && frame.scrollHeight <= frame.clientHeight)
    )
      return;

    start = event;
    left = frame.scrollLeft;
    top = frame.scrollTop;
    frame.classList.add("select-none");
    // Keep a normal click on its node or sort button until this becomes a drag.
    event.target.setPointerCapture(event.pointerId);
  }

  function move(event: PointerEvent) {
    if (!start || event.pointerId !== start.pointerId) return;
    const dx = start.clientX - event.clientX;
    const dy = start.clientY - event.clientY;
    if (!frame.hasPointerCapture(event.pointerId)) {
      if (Math.hypot(dx, dy) < 4) return;
      frame.setPointerCapture(event.pointerId);
    }
    frame.classList.add("cursor-grabbing");
    frame.scrollTo(left + dx, top + dy);
  }

  function end(event: PointerEvent) {
    if (event.pointerId !== start?.pointerId || frame.hasPointerCapture(event.pointerId)) return;
    start = undefined;
    frame.classList.remove("select-none", "cursor-grabbing");
  }

  function wheel(event: WheelEvent) {
    // Only redirect a plain vertical wheel when there's nowhere to scroll
    // vertically. At the horizontal ends let the transcript scroll again.
    if (
      event.ctrlKey ||
      event.metaKey ||
      event.shiftKey ||
      event.altKey ||
      !event.cancelable ||
      event.deltaX ||
      !event.deltaY ||
      frame.scrollWidth <= frame.clientWidth ||
      frame.scrollHeight > frame.clientHeight
    )
      return;
    const before = frame.scrollLeft;
    const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? frame.clientWidth : 1;
    frame.scrollLeft += event.deltaY * unit;
    if (frame.scrollLeft !== before) event.preventDefault();
  }

  frame.addEventListener("pointerdown", down, { signal });
  frame.addEventListener("pointermove", move, { signal });
  frame.addEventListener("lostpointercapture", end, { signal });
  frame.addEventListener("wheel", wheel, { passive: false, signal });
  return { destroy: () => listeners.abort() };
}
