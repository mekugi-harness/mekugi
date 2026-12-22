import { type VariantProps, tv } from "tailwind-variants";
import type { WithElementRef } from "$lib/utils.js";
import type { HTMLButtonAttributes } from "svelte/elements";

export const buttonVariants = tv(
  {
    base: "aria-invalid:ring-destructive/20 dark:aria-invalid:ring-destructive/40 aria-invalid:border-destructive dark:aria-invalid:border-destructive/50 rounded-lg border border-transparent bg-clip-padding text-sm font-medium aria-invalid:ring-3 active:not-aria-[haspopup]:scale-[0.98] [&_svg:not([class*='size-'])]:size-4 group/button inline-flex shrink-0 cursor-pointer items-center justify-center whitespace-nowrap transition-all select-none disabled:pointer-events-none disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:shrink-0 max-sm:min-h-11 max-sm:min-w-11",
    variants: {
      variant: {
        default:
          "bg-primary text-primary-foreground not-disabled:shadow-[inset_0_1px_0_rgb(255_255_255/18%),0_1px_2px_rgb(0_0_0/14%)] hover:bg-primary/90",
        outline:
          "border-control/75 bg-popover/90 text-foreground shadow-xs hover:bg-ui-accent hover:text-foreground aria-expanded:bg-ui-accent aria-expanded:text-foreground dark:border-foreground/10 dark:bg-ui-muted dark:shadow-[inset_0_1px_0_rgb(255_255_255/5%)] dark:hover:bg-ui-accent",
        elevated:
          "border-0 bg-popover text-foreground shadow-xs hover:bg-ui-accent hover:text-foreground aria-pressed:bg-ui-accent aria-pressed:text-foreground aria-expanded:bg-ui-accent aria-expanded:text-foreground dark:bg-ui-accent/75 dark:shadow-[inset_0_1px_0_rgb(255_255_255/7%),0_1px_2px_rgb(0_0_0/32%)] dark:hover:bg-ui-accent",
        secondary:
          "bg-secondary text-secondary-foreground hover:bg-[color-mix(in_oklch,var(--secondary),var(--foreground)_5%)] aria-expanded:bg-secondary aria-expanded:text-secondary-foreground",
        ghost:
          "hover:bg-ui-muted/80 hover:text-foreground dark:hover:bg-ui-muted/65 aria-pressed:bg-ui-muted aria-pressed:text-foreground aria-expanded:bg-ui-muted aria-expanded:text-foreground",
        warning: "bg-warning-tint text-warning-ink hover:bg-warning-edge",
        safe: "bg-live-tint text-live-ink hover:bg-live/20",
        destructive:
          "bg-destructive/10 hover:bg-destructive/20 dark:bg-destructive/20 text-destructive dark:hover:bg-destructive/30",
        "quiet-danger": "text-destructive hover:bg-ui-muted dark:hover:bg-ui-muted/50",
        link: "text-primary underline-offset-4 hover:underline",
      },
      size: {
        default:
          "h-8 gap-1.5 px-2.5 has-data-[icon=inline-end]:pr-2 has-data-[icon=inline-start]:pl-2",
        xs: "h-6 gap-1 rounded-[min(var(--radius-md),10px)] px-2 text-xs in-data-[slot=button-group]:rounded-lg has-data-[icon=inline-end]:pr-1.5 has-data-[icon=inline-start]:pl-1.5 [&_svg:not([class*='size-'])]:size-3",
        sm: "h-7 gap-1 rounded-[min(var(--radius-md),12px)] px-2.5 text-small in-data-[slot=button-group]:rounded-lg has-data-[icon=inline-end]:pr-1.5 has-data-[icon=inline-start]:pl-1.5 [&_svg:not([class*='size-'])]:size-3.5",
        md: "h-8 gap-1.5 px-2.5 has-data-[icon=inline-end]:pr-2 has-data-[icon=inline-start]:pl-2",
        lg: "h-9 gap-1.5 px-2.5 has-data-[icon=inline-end]:pr-2 has-data-[icon=inline-start]:pl-2",
        icon: "size-8",
        "icon-xs":
          "size-6 rounded-[min(var(--radius-md),10px)] in-data-[slot=button-group]:rounded-lg [&_svg:not([class*='size-'])]:size-3",
        "icon-sm":
          "size-7 rounded-[min(var(--radius-md),12px)] in-data-[slot=button-group]:rounded-lg",
        "icon-lg": "size-9",
      },
      shape: {
        text: "",
        icon: "px-0",
        round: "rounded-full px-0",
      },
    },
    compoundVariants: [
      { size: "sm", shape: ["icon", "round"], class: "w-7 max-sm:w-11" },
      { size: ["md", "default"], shape: ["icon", "round"], class: "w-8 max-sm:w-11" },
      {
        size: "lg",
        shape: ["icon", "round"],
        class: "w-9 max-sm:w-11 [&_svg:not([class*='size-'])]:size-5",
      },
      {
        variant: "elevated",
        shape: ["icon", "round"],
        class:
          "relative max-sm:h-8 max-sm:min-h-8 max-sm:w-8 max-sm:min-w-8 max-sm:[&_svg:not([class*='size-'])]:size-4 max-sm:after:absolute max-sm:after:top-1/2 max-sm:after:left-1/2 max-sm:after:size-11 max-sm:after:-translate-x-1/2 max-sm:after:-translate-y-1/2",
      },
    ],
    defaultVariants: { variant: "default", size: "default", shape: "text" },
  },
  { twMerge: false },
);

export type ButtonVariant = VariantProps<typeof buttonVariants>["variant"];
export type ButtonSize = VariantProps<typeof buttonVariants>["size"];

export type ButtonProps = WithElementRef<HTMLButtonAttributes, HTMLButtonElement> & {
  variant?: ButtonVariant;
  size?: ButtonSize;
  shape?: "text" | "icon" | "round";
};
