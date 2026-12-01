import { DropdownMenu as DropdownMenuPrimitive } from "bits-ui";
import Content from "./dropdown-menu-content.svelte";
import Item from "./dropdown-menu-item.svelte";
import Trigger from "./dropdown-menu-trigger.svelte";

const Root = DropdownMenuPrimitive.Root;
const Portal = DropdownMenuPrimitive.Portal;

export {
  Root,
  Trigger,
  Content,
  Item,
  Portal,
  Root as DropdownMenu,
  Trigger as DropdownMenuTrigger,
  Content as DropdownMenuContent,
  Item as DropdownMenuItem,
  Portal as DropdownMenuPortal,
};
