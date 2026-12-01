import { Dialog as DialogPrimitive } from "bits-ui";
import Close from "./dialog-close.svelte";
import Content from "./dialog-content.svelte";
import Overlay from "./dialog-overlay.svelte";
import Title from "./dialog-title.svelte";

const Root = DialogPrimitive.Root;
const Portal = DialogPrimitive.Portal;

export {
  Root,
  Title,
  Portal,
  Close,
  Overlay,
  Content,
  Root as Dialog,
  Title as DialogTitle,
  Portal as DialogPortal,
  Close as DialogClose,
  Overlay as DialogOverlay,
  Content as DialogContent,
};
