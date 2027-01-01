// Persistent widths for the desktop sidebar and thread inspector panes.
// Stored widths apply only when the user resizes a pane; clearing a stored
// width returns the pane to its responsive default.

export const SIDEBAR_DEFAULT = 272;
export const SIDEBAR_MIN = 220;
export const SIDEBAR_MAX = 480;
export const MAIN_MIN_FOR_SIDEBAR = 480;

export const INSPECTOR_MIN = 320;
export const INSPECTOR_DEFAULT_MIN = 528;
export const INSPECTOR_DEFAULT_MAX = 768;
export const INSPECTOR_FALLBACK = 560;
export const INSPECTOR_MAX_FALLBACK = 960;
export const CHAT_MIN_FOR_INSPECTOR = 360;

export type StoredPaneLayout = {
  sidebarWidth?: number;
  inspectorWidth?: number;
};

const storageKey = "mekugi.paneLayout";

function finiteNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value > 0
    ? Math.round(value)
    : undefined;
}

export function maxSidebarWidth(viewportWidth?: number): number {
  if (!viewportWidth || !Number.isFinite(viewportWidth) || viewportWidth <= 0) {
    return SIDEBAR_MAX;
  }
  return Math.max(
    SIDEBAR_MIN,
    Math.min(SIDEBAR_MAX, Math.floor(viewportWidth - MAIN_MIN_FOR_SIDEBAR)),
  );
}

export function clampSidebarWidth(width: number, viewportWidth?: number): number {
  const max = maxSidebarWidth(viewportWidth);
  return Math.round(Math.min(max, Math.max(SIDEBAR_MIN, width)));
}

export function maxInspectorWidth(paneWidth?: number): number {
  if (!paneWidth || !Number.isFinite(paneWidth) || paneWidth <= 0) {
    return INSPECTOR_MAX_FALLBACK;
  }
  return Math.max(INSPECTOR_MIN, Math.floor(paneWidth - CHAT_MIN_FOR_INSPECTOR));
}

export function defaultInspectorWidth(paneWidth?: number): number {
  if (!paneWidth || !Number.isFinite(paneWidth) || paneWidth <= 0) {
    return INSPECTOR_FALLBACK;
  }
  const ideal = Math.round(
    Math.min(INSPECTOR_DEFAULT_MAX, Math.max(INSPECTOR_DEFAULT_MIN, paneWidth * 0.45)),
  );
  return Math.min(maxInspectorWidth(paneWidth), Math.max(INSPECTOR_MIN, ideal));
}

export function clampInspectorWidth(width: number, paneWidth?: number): number {
  const max = maxInspectorWidth(paneWidth);
  return Math.round(Math.min(max, Math.max(INSPECTOR_MIN, width)));
}

class PaneLayout {
  sidebarWidth = $state<number | undefined>(undefined);
  inspectorWidth = $state<number | undefined>(undefined);

  constructor() {
    try {
      const raw = localStorage.getItem(storageKey);
      if (raw) {
        const parsed = JSON.parse(raw) as Partial<StoredPaneLayout>;
        this.sidebarWidth = finiteNumber(parsed.sidebarWidth);
        this.inspectorWidth = finiteNumber(parsed.inspectorWidth);
      }
    } catch {
      // Unreadable or malformed storage leaves responsive defaults.
    }
  }

  private persist(): void {
    try {
      const payload: StoredPaneLayout = {};
      if (this.sidebarWidth !== undefined) payload.sidebarWidth = this.sidebarWidth;
      if (this.inspectorWidth !== undefined) payload.inspectorWidth = this.inspectorWidth;
      if (payload.sidebarWidth === undefined && payload.inspectorWidth === undefined) {
        localStorage.removeItem(storageKey);
      } else {
        localStorage.setItem(storageKey, JSON.stringify(payload));
      }
    } catch {
      // Ignore storage quota / privacy-mode errors; keep in-memory widths.
    }
  }

  setSidebarWidth(width: number | undefined): void {
    const next = finiteNumber(width);
    if (this.sidebarWidth === next) return;
    this.sidebarWidth = next;
    this.persist();
  }

  resetSidebarWidth(): void {
    this.setSidebarWidth(undefined);
  }

  setInspectorWidth(width: number | undefined): void {
    const next = finiteNumber(width);
    if (this.inspectorWidth === next) return;
    this.inspectorWidth = next;
    this.persist();
  }

  resetInspectorWidth(): void {
    this.setInspectorWidth(undefined);
  }
}

export const paneLayout = new PaneLayout();
