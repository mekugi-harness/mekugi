// Class recipes shared by the UI kit and by elements that only look like a
// control. Each recipe owns the properties it sets; callers add layout
// (margins, flex placement) but never restyle what a recipe sets, since two
// utilities for one property have no reliable order.

export type Variant = "default" | "primary" | "danger" | "quiet" | "quiet-danger";
export type Shape = "text" | "icon" | "round";
export type Size = "sm" | "md" | "lg";

// The local shadcn button owns control styling; this recipe also styles
// native controls that cannot render a component.
export const buttonVariant = {
  default: "outline",
  primary: "default",
  danger: "destructive",
  quiet: "ghost",
  "quiet-danger": "quiet-danger",
} as const;

export const input =
  "min-h-9 w-full min-w-0 rounded-control border border-control bg-surface px-2.5 py-[7px] text-ink transition-colors focus-visible:border-accent aria-invalid:border-negative max-sm:min-h-11 max-sm:text-base";

// What floats over the page: menus, popovers, suggestions and toasts.
export const floating = "rounded-float border border-border bg-surface text-ink shadow-float";

// A toolbar picker's pill. It shows what is chosen; its popover changes it.
export const chip =
  "inline-flex h-[30px] min-w-0 max-w-full items-center gap-1.5 rounded-control bg-raised px-2.5 text-small text-muted transition-colors hover:enabled:bg-active hover:enabled:text-ink aria-expanded:bg-active aria-expanded:text-ink disabled:opacity-45 max-sm:h-10 max-sm:text-body";

// Transcript actions remain visible and directly reachable.
export const articleAction =
  "inline-flex min-h-7 items-center gap-1.5 rounded-control px-2 text-small transition-colors hover:bg-active hover:text-ink pointer-coarse:min-h-11 max-sm:min-h-11";
export const rowAction =
  "flex size-7 shrink-0 items-center justify-center rounded-control transition-colors hover:bg-active hover:text-ink max-sm:size-11 pointer-coarse:size-11";

// Empty sections use quiet spacing rather than another frame.
export const emptyBox = "px-3.5 py-2.5 text-muted";

// Code, output and file text on a raised well; callers pad it.
export const codeBlock =
  "overflow-auto rounded-card border border-rule bg-raised text-small leading-[19px]";

// Keyboard shortcut badge used in quick-switcher and menu footers.
export const kbd =
  "inline-flex h-5 min-w-5 items-center justify-center rounded-chip border border-border bg-raised px-1 font-mono text-tiny text-muted";

// A disclosure's triangle, pointing right while closed. Summaries rotate it
// inside an open group/disclosure; buttons as their aria-expanded says.
const triangle =
  "before:border-y-[3.5px] before:border-l-4 before:border-y-transparent before:border-l-current before:transition-transform";
export const caret = `${triangle} group-open/disclosure:before:rotate-90`;
export const caretButton = `${triangle} before:rotate-90 aria-expanded:before:-rotate-90`;

// Composers share one frame; their text grows with its content.
export const composerText =
  "block max-h-[40dvh] w-full resize-none border-0 bg-transparent px-4 leading-[22px] text-ink field-sizing-content focus-visible:outline-none max-sm:px-3.5 max-sm:text-base";
export const composerTools = "flex items-center px-2.5 pt-1 pb-2 max-sm:px-2";

// Inline clickable operand pills inside command rows (reads and search targets).
export const targetPill =
  "inline-flex max-w-full min-w-0 items-baseline rounded-chip bg-raised/75 px-1.5 py-px font-mono text-code text-ink transition-colors hover:bg-active hover:text-accent-ink max-sm:min-h-8 max-sm:items-center";
export const rangePill =
  "inline-flex shrink-0 items-baseline rounded-chip bg-raised/75 px-1.5 py-px font-mono text-code whitespace-nowrap text-muted transition-colors hover:bg-active hover:text-ink max-sm:min-h-8 max-sm:items-center";
export const diffPill =
  "inline-flex shrink-0 items-center gap-1 rounded-chip bg-raised/75 px-1.5 py-px font-sans text-small whitespace-nowrap text-muted transition-colors hover:bg-active hover:text-ink max-sm:min-h-8";
