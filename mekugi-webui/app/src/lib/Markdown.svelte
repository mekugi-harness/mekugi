<script lang="ts">
  import { getContext, mount, unmount } from "svelte";
  import { commandFileLookup, type CommandFileLookup } from "./command";
  import { detailLinks, parseDetailLink, type DetailLink } from "./detail-link";
  import ResponseCopy from "./ResponseCopy.svelte";
  import { highlightWithin } from "./highlight";
  import { block, inline as renderInline, userBlock } from "./markdown";

  // Rendered Markdown from recorded messages, styled by the prose component
  // class since no template declares its elements.
  let {
    text,
    quiet = false,
    inline = false,
    breaks = false,
    userMessage = false,
    codeHeaders = false,
    spans,
    context,
  }: {
    text: string;
    quiet?: boolean;
    inline?: boolean;
    breaks?: boolean;
    userMessage?: boolean;
    codeHeaders?: boolean;
    spans?: import("./protocol").Entry["spans"];
    context?: import("markdown-it").Env;
  } = $props();
  const html = $derived(
    inline
      ? renderInline(text, context)
      : userMessage
        ? userBlock(text, spans)
        : block(text, context, breaks),
  );
  const openDetails = getContext<((link: DetailLink) => void) | undefined>(detailLinks);
  let linkError = $state<string>();
  // Fenced code names its language as a language-NAME class.
  const language = (code: Element) => /language-(\S+)/.exec(code.className)?.[1];
  const fences = (rendered: string) => (node: HTMLElement) => {
    if (!rendered.includes("<pre>")) return;
    highlightWithin(node, "pre > code", language);
    if (!codeHeaders) return;

    // Keep controls outside the scrolling pre and copy the original text before highlighting.
    const headers = Array.from(node.querySelectorAll("pre > code"), (code) => {
      const bar = document.createElement("div");
      bar.className = "code-header";
      bar.textContent = language(code) ?? "Code";
      code.parentElement!.before(bar);
      const button = mount(ResponseCopy, {
        target: bar,
        props: { text: code.textContent ?? "", variant: "code" },
      });
      return () => {
        void unmount(button);
        bar.remove();
      };
    });
    return () => headers.forEach((remove) => remove());
  };
  // File-shaped spans become links once the workspace confirms a regular
  // file. Keep each registration while a message streams in the same workspace.
  const getFiles = getContext<CommandFileLookup | undefined>(commandFileLookup);
  const requests = $derived.by(() => ({
    files: getFiles?.(),
    watched: new Map<string, () => void>(),
  }));
  $effect(() => {
    const { watched } = requests;
    return () => {
      for (const stop of watched.values()) stop();
    };
  });
  const candidates = (rendered: string) => (node: HTMLElement) => {
    if (!getFiles) return;
    const { files, watched } = requests;
    if (!watched.size && !rendered.includes("data-file-candidate")) return;
    const found = [...node.querySelectorAll<HTMLElement>("[data-file-candidate]")].flatMap(
      (element) => {
        const target = element.dataset.fileCandidate ?? "";
        const link = parseDetailLink(target);
        return link?.kind === "file" ? [{ element, target, path: link.path }] : [];
      },
    );
    const paths = new Set(found.map(({ path }) => path));
    for (const [path, stop] of watched) {
      if (paths.has(path)) continue;
      stop();
      watched.delete(path);
    }
    if (files) {
      for (const path of paths) if (!watched.has(path)) watched.set(path, files.watch(path));
    }
    $effect(() => {
      for (const { element, target, path } of found) {
        if (files?.has(path)) {
          element.dataset.fileLink = target;
          element.classList.add("file-link");
          element.role = "link";
          element.tabIndex = 0;
          element.title = target;
        } else if (element.dataset.fileLink) {
          delete element.dataset.fileLink;
          element.classList.remove("file-link");
          element.removeAttribute("role");
          element.removeAttribute("tabindex");
          element.removeAttribute("title");
        }
      }
    });
  };
  function onLinkKey(event: KeyboardEvent) {
    if (event.key === "Enter" && event.target instanceof HTMLElement)
      if (event.target.matches("span[data-file-link]")) onLinkClick(event);
  }
  function onLinkClick(event: Event) {
    const target =
      event.target instanceof Element
        ? event.target.closest<HTMLElement>("[data-file-link], [data-run-link]")
        : null;
    if (!target) return;
    const value = target.dataset.fileLink || target.dataset.runLink;
    if (!value) return;
    event.preventDefault();
    const link = parseDetailLink(value);
    if (link && openDetails) {
      linkError = undefined;
      openDetails(link);
    } else {
      linkError = link
        ? "Open a thread to view its linked details."
        : "The detail link is invalid.";
    }
  }
  const links = (node: HTMLElement) => {
    node.addEventListener("click", onLinkClick);
    node.addEventListener("keydown", onLinkKey);
    return () => {
      node.removeEventListener("click", onLinkClick);
      node.removeEventListener("keydown", onLinkKey);
    };
  };
</script>

{#if inline}
  <span class={["prose-inline", quiet && "text-muted"]} {@attach candidates(html)} {@attach links}>
    {@html html}
  </span>
  {#if linkError}<span class="ml-2 text-small text-negative" role="alert">{linkError}</span>{/if}
{:else}
  <div
    class={["prose", quiet && "text-muted"]}
    {@attach fences(html)}
    {@attach candidates(html)}
    {@attach links}
  >
    {@html html}
  </div>
  {#if linkError}<p class="mt-2 text-small text-negative" role="alert">{linkError}</p>{/if}
{/if}
