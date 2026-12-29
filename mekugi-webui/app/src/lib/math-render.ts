import { render } from "katex";
import "katex/dist/katex.min.css";
import { maxTex } from "./math";

// Build off-screen so an invalid replacement never clears the last good result.
// Never pass source or exception messages to an HTML sink.
export function typeset(tex: string, display: boolean) {
  if (!tex || tex.length > maxTex) return;
  const target = document.createElement("span");
  try {
    render(tex, target, {
      displayMode: display,
      strict: "error",
      trust: false,
      throwOnError: true,
      maxExpand: 256,
      maxSize: 10,
    });
    return target;
  } catch {
    return;
  }
}
