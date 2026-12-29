import type { MarkdownIt } from "markdown-it";

export const maxTex = 4096;

// Parse before Markdown consumes TeX escapes or turns operators into emphasis.
// A lone dollar in ordinary prose (especially a price) is not a streaming slot.
export function markdownMath(md: MarkdownIt) {
  md.inline.ruler.before("escape", "math", (state, silent) => {
    const { src, pos, posMax } = state;
    if (src[pos] !== "$" || !state.env?.math) return false;
    const display = src[pos + 1] === "$";
    const start = pos + (display ? 2 : 1);
    if (!display && (/\s/.test(src[start]) || src[pos - 1] === "$")) return false;
    let end = start;
    for (; end < posMax && end - start <= maxTex; end++) {
      if (src[end] === "\\") end++;
      else if (src[end] === "$" || (!display && src[end] === "\n")) break;
    }
    const closed = end < posMax && src[end] === "$" && (!display || src[end + 1] === "$");
    if (!display && closed && (/\s/.test(src[end - 1]) || /[\d$]/.test(src[end + 1]))) return false;

    const tex = src.slice(start, end).trim();
    if (tex.length > maxTex || (closed && !tex)) return false;
    if (!closed) {
      const lastDollar = display && end === posMax - 1 && src[end] === "$";
      if (
        (!lastDollar && end < posMax) ||
        typeof state.env.mathTail !== "string" ||
        !state.env.mathTail.endsWith(src.slice(pos))
      )
        return false;
      if (!display && !/^(?:\\|[a-zA-Z](?:$|[\s=^_+*/-]))/.test(tex)) return false;
      if (/\b[a-zA-Z]{3,}\s+[a-zA-Z]{3,}\b/.test(tex) || tex.includes("`")) return false;
    }
    if (!silent) {
      const token = state.push("math", "", 0);
      token.content = closed ? tex : "";
      token.block = display;
    }
    state.pos = closed ? end + (display ? 2 : 1) : posMax;
    return true;
  });

  md.renderer.rules.math = (tokens, i) => {
    const { block, content } = tokens[i];
    return (
      '<span class="' +
      mathClass(block) +
      '" data-tex="' +
      md.utils.escapeHtml(content) +
      '"' +
      (block ? " data-display" : "") +
      "></span>"
    );
  };
}

export function mathClass(display: boolean) {
  return (
    (display ? "block empty:h-12" : "inline-block align-middle empty:h-5 empty:w-12") +
    " max-w-full overflow-x-auto empty:rounded-sm empty:bg-ui-muted"
  );
}

export function formula(tex: string, display: boolean, streaming: boolean) {
  return (node: HTMLElement) => {
    if (!tex) return;
    let current = true;
    const fallback = () => {
      if (current && !streaming) node.textContent = tex;
    };
    void import("./math-render").then(({ typeset }) => {
      if (!current) return;
      const math = typeset(tex, display);
      if (math) node.replaceChildren(math);
      else fallback();
    }, fallback);
    return () => {
      current = false;
    };
  };
}
