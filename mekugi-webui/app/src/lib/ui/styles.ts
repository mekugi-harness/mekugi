// Class recipes shared by the UI kit and by elements that only look like a
// control. Each recipe owns the properties it sets; callers add layout
// (margins, flex placement) but never restyle what a recipe sets, since two
// utilities for one property have no reliable order.

export type Variant =
  | "default"
  | "primary"
  | "secondary"
  | "elevated"
  | "warning"
  | "danger"
  | "safe"
  | "quiet"
  | "quiet-danger";
export type Shape = "text" | "icon" | "round";
export type Size = "sm" | "md" | "lg";

// The local shadcn button owns control styling; this recipe also styles
// native controls that cannot render a component.
export const buttonVariant = {
  default: "outline",
  primary: "default",
  secondary: "secondary",
  elevated: "elevated",
  warning: "warning",
  danger: "destructive",
  safe: "safe",
  quiet: "ghost",
  "quiet-danger": "quiet-danger",
} as const;

export const input =
  "min-h-9 w-full min-w-0 rounded-control border border-control/85 bg-surface px-2.5 py-[7px] text-ink shadow-xs transition-[border-color,box-shadow,background-color] dark:bg-raised/60 dark:border-foreground/12 aria-invalid:border-negative max-sm:min-h-11 max-sm:text-base";

// What floats over the page: menus, popovers, suggestions and toasts.
export const floating = "surface-popup rounded-xl text-ink";

// A toolbar picker's pill. It shows what is chosen; its popover changes it.
export const chip =
  "inline-flex h-[30px] min-w-0 max-w-full items-center gap-1.5 rounded-control bg-raised px-2.5 text-small text-muted transition-colors hover:enabled:bg-active hover:enabled:text-ink aria-expanded:bg-active aria-expanded:text-ink disabled:opacity-45 max-sm:h-10 max-sm:text-body";

// Reply suggestions wrap instead of truncating the text being submitted.
export const followUpChip =
  "inline-flex min-h-9 max-w-full items-center gap-2 rounded-full bg-raised px-3.5 py-1.5 text-left text-sm font-medium text-ink outline-none transition-colors hover:enabled:bg-active focus-visible:bg-active aria-expanded:bg-active disabled:cursor-default disabled:text-muted pointer-coarse:min-h-11 max-sm:min-h-11";

const actionSurface =
  "size-7 shrink-0 items-center justify-center rounded-control outline-none transition-colors hover:bg-active hover:text-ink focus-visible:bg-active focus-visible:text-ink max-sm:size-11 pointer-coarse:size-11";

// Transcript actions remain visible and directly reachable.
export const rowAction = `flex ${actionSurface}`;
export const inlineRowAction = `inline-flex align-middle ${actionSurface}`;

// Empty sections use quiet spacing rather than another frame.
export const emptyBox = "py-2.5 text-muted";

// Code, output and file text on a raised well; callers pad it.
export const codeBlock = "overflow-auto rounded-card bg-composer text-code";

// Keyboard shortcut badge used in quick-switcher and menu footers.
export const kbd =
  "inline-flex h-5 min-w-5 items-center justify-center rounded-chip border border-border bg-raised px-1 font-sans text-small font-medium leading-none text-muted";

// A disclosure's triangle, pointing right while closed. Summaries rotate it
// inside an open group/disclosure; buttons as their aria-expanded says.
const triangle =
  "before:border-y-[3.5px] before:border-l-4 before:border-y-transparent before:border-l-current before:transition-transform";
export const caret = `${triangle} group-open/disclosure:before:rotate-90`;
export const caretButton = `${triangle} before:rotate-90 aria-expanded:before:-rotate-90`;

// Composers share one frame; their text grows with its content.
export const composerText =
  "block max-h-[40dvh] w-full resize-none border-0 bg-transparent px-4 leading-[1.375rem] text-ink field-sizing-content max-sm:px-3.5 max-sm:text-base";
export const composerTools = "flex items-center px-2.5 pt-1 pb-2 max-sm:px-2";

// Inline clickable operand pills inside command rows (reads and search targets).
export const targetPill =
  "inline-flex max-w-full min-w-0 items-baseline rounded-chip bg-raised/75 px-1.5 py-px font-mono text-code text-ink transition-colors hover:bg-active hover:text-accent-ink max-sm:min-h-8 max-sm:items-center";
export const rangePill =
  "inline-flex shrink-0 items-baseline rounded-chip bg-raised/75 px-1.5 py-px font-mono text-code whitespace-nowrap text-muted transition-colors hover:bg-active hover:text-ink max-sm:min-h-8 max-sm:items-center";
export const diffPill =
  "inline-flex shrink-0 items-center gap-1 rounded-chip bg-raised/75 px-1.5 py-px font-sans text-small whitespace-nowrap text-muted transition-colors hover:bg-active hover:text-ink max-sm:min-h-8";
