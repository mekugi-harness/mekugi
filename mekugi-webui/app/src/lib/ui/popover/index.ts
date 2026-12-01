import { Popover as PopoverPrimitive } from "bits-ui";
import Content from "./popover-content.svelte";
import Trigger from "./popover-trigger.svelte";

const Root = PopoverPrimitive.Root;
const Portal = PopoverPrimitive.Portal;

export {
  Root,
  Content,
  Trigger,
  Portal,
  Root as Popover,
  Content as PopoverContent,
  Trigger as PopoverTrigger,
  Portal as PopoverPortal,
};
