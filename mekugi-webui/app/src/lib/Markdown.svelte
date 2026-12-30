<script lang="ts">
  import { getContext, mount, unmount } from "svelte";
  import { commandFileLookup, commandValues, type CommandFileLookup } from "./command";
  import { detailLinks, parseDetailLink, type DetailLink } from "./detail-link";
  import { formula } from "./math";
  import MarkdownImage from "./MarkdownImage.svelte";
  import ResponseCopy from "./ResponseCopy.svelte";
  import { highlightWithin, observeVisible, outputLanguage } from "./highlight";
  import { runExcerpt, type RunSource } from "./inline-details";
  import {
    markdownImages,
    type MarkdownImages,
    block as renderBlock,
    inline as renderInline,
    userBlock,
  } from "./markdown";

  // Rendered Markdown from recorded messages, styled by the prose component
  // class since no template declares its elements.
  let {
    text,
    itemId,
    streaming = false,
    quiet = false,
    inline = false,
    breaks = false,
    userMessage = false,
    codeHeaders = false,
    runSource,
    copyText,
    spans,
    context,
  }: {
    text: string;
    itemId?: string;
    streaming?: boolean;
    quiet?: boolean;
    inline?: boolean;
    breaks?: boolean;
    userMessage?: boolean;
    codeHeaders?: boolean;
    runSource?: RunSource;
    copyText?: string;
    spans?: import("./protocol").Entry["spans"];
    context?: import("markdown-it").Env;
  } = $props();
  const html = $derived(
    inline
      ? renderInline(text, context)
      : userMessage
        ? userBlock(text, spans)
        : renderBlock(text, context, breaks, streaming),
  );
  const imageStream = getContext<(() => MarkdownImages) | undefined>(markdownImages);
  const openDetails = getContext<((link: DetailLink) => void) | undefined>(detailLinks);
  let linkError = $state<string>();
  let inlineCopyAttached = $state(false);
  let selectedImage = $state<{ path: string; trigger: HTMLElement }>();
  function closeImage() {
    selectedImage?.trigger.focus({ preventScroll: true });
    selectedImage = undefined;
  }
  // Markdown replaces its HTML on each delta. Move already typeset expressions
  // into matching slots rather than parsing and laying them out from scratch.
  let formulas: HTMLElement[] = [];
  const typeset = (rendered: string, pending: boolean) => (node: HTMLElement) => {
    const previous = formulas;
    formulas = rendered.includes("data-tex=")
      ? Array.from(node.querySelectorAll<HTMLElement>("[data-tex]"))
      : [];
    const stop = formulas.map((target, i) => {
      const prior = previous[i];
      const tex = target.dataset.tex!;
      const display = target.hasAttribute("data-display");
      if (
        prior?.firstElementChild &&
        prior.dataset.tex === tex &&
        prior.hasAttribute("data-display") === display
      ) {
        if (prior !== target) target.replaceChildren(prior.firstElementChild);
        return;
      }
      return formula(tex, display, pending)(target);
    });
    return () => stop.forEach((cancel) => cancel?.());
  };
  const images =
    (rendered: string, id: string | undefined, pending: boolean) => (node: HTMLElement) => {
      if (
        pending ||
        (!rendered.includes("data-markdown-image") && !rendered.includes("data-image-preview"))
      )
        return;
      const embeds = [...node.querySelectorAll<HTMLElement>("[data-markdown-image]")];
      const shown = new Set(embeds.map((target) => target.dataset.markdownImage));
      const mounted = embeds.map((target) => {
        const source = target.dataset.markdownImage!;
        const label = target.dataset.alt || source;
        target.replaceChildren();
        return mount(MarkdownImage, {
          target,
          props: { imageStream, source, label, itemId: id, linked: !!target.closest("a") },
        });
      });
      // Keep the original link and its label. A thumbnail link or an
      // already embedded screenshot needs no second preview.
      for (const anchor of node.querySelectorAll<HTMLAnchorElement>("a[data-image-preview]")) {
        const source = anchor.dataset.imagePreview!;
        if (shown.has(source) || anchor.querySelector("[data-markdown-image]")) continue;
        shown.add(source);
        mounted.push(
          mount(MarkdownImage, {
            target: anchor.parentElement!,
            anchor,
            props: { imageStream, source, label: anchor.textContent || source, itemId: id },
          }),
        );
      }
      return () => {
        for (const component of mounted) void unmount(component);
      };
    };
  // Fenced code names its language as a language-NAME class.
  const language = (code: Element) => /language-(\S+)/.exec(code.className)?.[1];
  const fences = (rendered: string) => (node: HTMLElement) => {
    if (!rendered.includes("<pre>")) return;
    return highlightWithin(node, "pre > code", language);
  };
  const headers = (rendered: string, showHeaders: boolean) => (node: HTMLElement) => {
    if (!showHeaders || !rendered.includes("<pre>")) return;
    // Keep controls outside the scrolling pre and read preserved textContent.
    const cleanup = Array.from(node.querySelectorAll("pre > code:not(.run-block code)"), (code) =>
      codeHeader(code, code.parentElement!),
    );
    return () => {
      cleanup.forEach((remove) => remove());
    };
  };
  function codeHeader(code: Element, block: Element) {
    const bar = document.createElement("div");
    bar.className = "code-header";
    bar.textContent = language(code) ?? "Code";
    block.before(bar);
    const button = mount(ResponseCopy, {
      target: bar,
      props: { text: code.textContent ?? "", variant: "code" },
    });
    return () => {
      void unmount(button);
      bar.remove();
    };
  }

  const runs = (rendered: string, source?: RunSource) => (node: HTMLElement) => {
    if (!source || !rendered.includes("data-run-link")) return;
    const abort = new AbortController();
    const cleanup: (() => void)[] = [];
    const requests = new Map<string, ReturnType<RunSource["readContent"]>>();
    // Reserve insertion points in document order, independent of read order.
    const tails = new Map<Element, Comment>();
    for (const target of node.querySelectorAll<HTMLAnchorElement>("a[data-run-link]")) {
      const link = parseDetailLink(target.dataset.runLink!);
      if (link?.kind !== "run") continue;
      const parent = target.closest("p,h1,h2,h3,h4,h5,h6,li,.table-scroll");
      if (!parent || !node.contains(parent)) continue;
      const slot = document.createComment("run");
      const tail = tails.get(parent);
      if (tail) tail.after(slot);
      else if (parent.tagName === "LI") parent.append(slot);
      else parent.after(slot);
      tails.set(parent, slot);
      cleanup.push(() => slot.remove());
      const load = async () => {
        const { itemId: runId, range } = link;
        let request = requests.get(runId);
        if (!request) {
          request = source
            .readContent({ itemId: runId, runPreview: true }, abort.signal)
            .finally(() => requests.delete(runId));
          requests.set(runId, request);
        }
        // A failed preview leaves the original link and Details error path.
        const response = await request.catch(() => undefined);
        const item = response?.item;
        if (abort.signal.aborted || item?.id !== runId || item.type !== "commandExecution") return;
        const excerpt = runExcerpt(response, range);
        if (!excerpt) return;
        // Reuse the Markdown link handler and fence controls. Shell excerpt is
        // never fed back through Markdown or parsed as HTML.
        const block = target.cloneNode(false) as HTMLAnchorElement;
        block.className = "run-block";
        block.setAttribute("aria-label", `Open command output: ${target.textContent}`);
        const pre = document.createElement("pre");
        const code = document.createElement("code");
        code.textContent = excerpt;
        const values = commandValues({ ...item, aggregatedOutput: excerpt });
        const lang = outputLanguage(values, values.length - 1);
        if (lang) code.className = `language-${lang}`;
        pre.append(code);
        block.append(pre);
        slot.before(block);
        cleanup.push(codeHeader(code, block), () => block.remove());
        if (lang) cleanup.push(highlightWithin(block, "pre > code", language));
      };
      cleanup.push(observeVisible(target, () => void load()));
    }
    return () => {
      abort.abort();
      cleanup.forEach((remove) => remove());
    };
  };
  const inlineBlockTags = new Set(["P", "H1", "H2", "H3", "H4", "H5", "H6"]);
  const containerTags = new Set(["UL", "OL", "BLOCKQUOTE"]);
  const blockTags = new Set([
    "P",
    "H1",
    "H2",
    "H3",
    "H4",
    "H5",
    "H6",
    "UL",
    "OL",
    "LI",
    "BLOCKQUOTE",
    "PRE",
    "DIV",
    "TABLE",
    "HR",
    "SECTION",
    "ARTICLE",
  ]);
  function lastSignificantChild(el: Element): Node | null {
    for (let child = el.lastChild; child; child = child.previousSibling) {
      if (child.nodeType === Node.TEXT_NODE && !child.textContent?.trim()) continue;
      if (child.nodeType === Node.COMMENT_NODE) continue;
      return child;
    }
    return null;
  }
  function findTrailingInlineTarget(root: HTMLElement): HTMLElement | null {
    let current: Element | null = root.lastElementChild;
    while (current) {
      const tag = current.tagName;
      if (containerTags.has(tag)) {
        current = current.lastElementChild;
        continue;
      }
      if (tag === "LI") {
        const last = lastSignificantChild(current);
        if (!last) return null;
        if (last.nodeType === Node.ELEMENT_NODE && blockTags.has((last as Element).tagName)) {
          current = last as Element;
          continue;
        }
        return current as HTMLElement;
      }
      if (inlineBlockTags.has(tag)) {
        const last = lastSignificantChild(current);
        if (!last) return null;
        if (
          last.nodeType === Node.ELEMENT_NODE &&
          ((last as Element).hasAttribute("data-markdown-image") ||
            (last as Element).hasAttribute("data-display") ||
            (last as Element).tagName === "IMG")
        ) {
          return null;
        }
        return current as HTMLElement;
      }
      return null;
    }
    return null;
  }
  const trailingCopy = (rendered: string, textToCopy?: string) => (node: HTMLElement) => {
    void rendered;
    if (!textToCopy) {
      inlineCopyAttached = false;
      return;
    }
    const target = findTrailingInlineTarget(node);
    if (!target) {
      inlineCopyAttached = false;
      return;
    }
    const holder = document.createElement("span");
    holder.className = "ml-0.5 inline-flex items-center align-middle select-none";
    target.append(holder);
    const button = mount(ResponseCopy, {
      target: holder,
      props: { text: textToCopy, variant: "inline-end" },
    });
    inlineCopyAttached = true;
    return () => {
      void unmount(button);
      holder.remove();
      inlineCopyAttached = false;
    };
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
    if (
      link?.kind === "file" &&
      !link.range &&
      /\.(?:png|jpe?g|gif|webp|mp4|webm)$/i.test(link.path)
    ) {
      linkError = undefined;
      selectedImage = { path: link.path, trigger: target };
      return;
    }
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
  <span
    class={["prose-inline", quiet && "text-muted"]}
    {@attach images(html, itemId, streaming)}
    {@attach candidates(html)}
    {@attach links}
  >
    {@html html}
  </span>
  {#if linkError}<span class="ml-2 text-small text-negative" role="alert">{linkError}</span>{/if}
{:else}
  <div
    class={["prose", quiet && "text-sm text-muted"]}
    {@attach typeset(html, streaming)}
    {@attach fences(html)}
    {@attach headers(html, codeHeaders)}
    {@attach runs(html, streaming ? undefined : runSource)}
    {@attach images(html, itemId, streaming)}
    {@attach candidates(html)}
    {@attach links}
    {@attach trailingCopy(html, copyText)}
  >
    {@html html}
  </div>
  {#if copyText && !inlineCopyAttached}
    <div class="mt-1 -ml-2 flex items-center gap-1">
      <ResponseCopy text={copyText} variant="inline" />
    </div>
  {/if}
  {#if linkError}<p class="mt-2 text-small text-negative" role="alert">{linkError}</p>{/if}
{/if}

{#if selectedImage}
  {#key selectedImage}
    <MarkdownImage
      {imageStream}
      source={encodeURI(selectedImage.path)}
      label={selectedImage.path}
      {itemId}
      onclose={closeImage}
    />
  {/key}
{/if}
