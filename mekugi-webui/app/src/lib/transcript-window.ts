export const VIRTUALIZE_THRESHOLD = 24;
export const DEFAULT_OVERSCAN_PX = 900;
export const MIN_WINDOW_SEGMENTS = 12;

export interface WindowRange {
  start: number;
  end: number;
}

export interface WindowLayout {
  offsets: number[];
  heights: number[];
  totalHeight: number;
}

export function buildWindowLayout(
  keys: readonly string[],
  measured: ReadonlyMap<string, number>,
  estimate: (index: number) => number,
): WindowLayout {
  const n = keys.length;
  const offsets: number[] = [];
  const heights: number[] = [];
  let y = 0;
  for (let i = 0; i < n; i++) {
    offsets.push(y);
    const h = measured.get(keys[i]) ?? estimate(i);
    const clamped = h > 0 ? h : 1;
    heights.push(clamped);
    y += clamped;
  }
  return { offsets, heights, totalHeight: y };
}

function findIndexAtOffset(layout: WindowLayout, y: number): number {
  const { offsets, heights } = layout;
  const n = offsets.length;
  if (n === 0) return 0;
  if (y <= 0) return 0;
  if (y >= layout.totalHeight) return n - 1;
  let lo = 0;
  let hi = n - 1;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (offsets[mid] + heights[mid] <= y) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

export function computeWindowRange(
  layout: WindowLayout,
  scrollTop: number,
  viewportHeight: number,
  options?: {
    pinned?: boolean;
    overscanPx?: number;
    focusIndex?: number;
  },
): WindowRange {
  const n = layout.offsets.length;
  if (n === 0) return { start: 0, end: -1 };
  if (n <= VIRTUALIZE_THRESHOLD) return { start: 0, end: n - 1 };

  const viewH = viewportHeight > 0 ? viewportHeight : 900;
  const overscan = options?.overscanPx ?? Math.max(DEFAULT_OVERSCAN_PX, viewH * 1.5);

  let start: number;
  let end: number;

  if (options?.focusIndex !== undefined && options.focusIndex >= 0 && options.focusIndex < n) {
    const centerY = layout.offsets[options.focusIndex] + layout.heights[options.focusIndex] / 2;
    start = findIndexAtOffset(layout, Math.max(0, centerY - viewH / 2 - overscan));
    end = findIndexAtOffset(layout, Math.min(layout.totalHeight, centerY + viewH / 2 + overscan));
  } else if (options?.pinned) {
    end = n - 1;
    start = findIndexAtOffset(layout, Math.max(0, layout.totalHeight - viewH - overscan));
  } else {
    const top = Math.max(0, scrollTop - overscan);
    const bottom = Math.min(layout.totalHeight, scrollTop + viewH + overscan);
    start = findIndexAtOffset(layout, top);
    end = findIndexAtOffset(layout, bottom);
  }

  // Ensure at least MIN_WINDOW_SEGMENTS stay mounted when available.
  if (end - start + 1 < MIN_WINDOW_SEGMENTS) {
    const deficit = MIN_WINDOW_SEGMENTS - (end - start + 1);
    const before = Math.min(start, Math.ceil(deficit / 2));
    start -= before;
    end = Math.min(n - 1, end + (deficit - before));
    if (end - start + 1 < MIN_WINDOW_SEGMENTS) {
      start = Math.max(0, end - MIN_WINDOW_SEGMENTS + 1);
    }
  }

  return { start, end };
}

export function spacerHeights(
  layout: WindowLayout,
  range: WindowRange,
): {
  top: number;
  bottom: number;
} {
  const n = layout.offsets.length;
  if (n === 0 || range.end < range.start) return { top: 0, bottom: 0 };
  const top = range.start > 0 ? layout.offsets[range.start] : 0;
  const lastEnd = layout.offsets[range.end] + layout.heights[range.end];
  const bottom = range.end < n - 1 ? Math.max(0, layout.totalHeight - lastEnd) : 0;
  return { top, bottom };
}

// Project an unmounted segment's offset into the mounted DOM coordinate space
// so binary search over mixed mounted/unmounted landmarks stays monotonic even
// when measured heights inside the mounted window diverge from estimates.
export function estimateAnchoredOffset(
  layout: WindowLayout,
  range: WindowRange,
  segIdx: number,
  mountedStartTop: number,
  mountedEndBottom: number,
): number {
  const n = layout.offsets.length;
  if (n === 0 || segIdx < 0 || segIdx >= n) return 0;
  if (segIdx < range.start) {
    return mountedStartTop - (layout.offsets[range.start] - layout.offsets[segIdx]);
  }
  if (segIdx > range.end) {
    const rangeEndBottom = layout.offsets[range.end] + layout.heights[range.end];
    return mountedEndBottom + (layout.offsets[segIdx] - rangeEndBottom);
  }
  return mountedStartTop + (layout.offsets[segIdx] - layout.offsets[range.start]);
}
