<script module lang="ts">
  // An indented subgrid would widen the parent command's icon column.
  export const toolGrid = (labels: boolean) => [
    "grid grid-cols-[max-content_minmax(0,1fr)_auto] gap-x-2",
    labels && "max-sm:grid-cols-[minmax(0,1fr)_auto]",
  ];
  export const effectGrid = (labels: boolean) => [
    ...toolGrid(labels),
    "ml-3 border-l border-rule pl-3",
  ];
</script>

<script lang="ts">
  import { preferences } from "./preferences.svelte";
  import { getContext, untrack } from "svelte";
  import { inspectRow } from "./inspect-row";
  import LogsIcon from "@lucide/svelte/icons/logs";
  import CircleAlertIcon from "@lucide/svelte/icons/circle-alert";
  import FilePenLineIcon from "@lucide/svelte/icons/file-pen-line";
  import FileTextIcon from "@lucide/svelte/icons/file-text";
  import FolderSyncIcon from "@lucide/svelte/icons/folder-sync";
  import GitCommitHorizontalIcon from "@lucide/svelte/icons/git-commit-horizontal";
  import PaperclipIcon from "@lucide/svelte/icons/paperclip";
  import SearchIcon from "@lucide/svelte/icons/search";
  import QuestionIcon from "@lucide/svelte/icons/message-circle-question-mark";
  import MoonStar from "@lucide/svelte/icons/moon-star";
  import Sunrise from "@lucide/svelte/icons/sunrise";
  import TerminalIcon from "@lucide/svelte/icons/terminal";
  import Trash2Icon from "@lucide/svelte/icons/trash-2";
  import Code from "./Code.svelte";
  import {
    commandFileCandidate,
    commandFileLookup,
    parseCommandLineRange,
    type CommandFileLookup,
  } from "./command";
  import { detailLinks, type DetailLink, type LineRange } from "./detail-link";
  import { workspacePath } from "./diff";
  import ApprovalBadge from "./ApprovalBadge.svelte";
  import { duration } from "./format";
  import { breakable, highlightWithin } from "./highlight";
  import { annotates, failed, family } from "./kinds";
  import AssistantMarkdown from "./AssistantMarkdown.svelte";
  import Markdown from "./Markdown.svelte";
  import { hasBlockMarkdown, referenceContext, toolLabel } from "./markdown";
  import Path from "./Path.svelte";
  import type { Entry, QuestionAnswerImage, Value } from "./protocol";
  import ResponseCopy from "./ResponseCopy.svelte";
  import { streams } from "./stream.svelte";
  import UserImage from "./UserImage.svelte";
  import Dot from "./ui/Dot.svelte";
  import Icon from "./ui/Icon.svelte";
  import { Spinner } from "./ui/spinner";
  import { codeBlock, diffPill, rangePill, targetPill } from "./ui/styles";
  import Tag from "./ui/Tag.svelte";
  import * as Trace from "./ui/trace";
  import { editFullPath, editWithin, normalizeWorkdir, relativeEditLabel } from "./workdir";

  // outputLang names the grammar of the retained output, when known.
  let {
    value,
    contentRef,
    outputLang,
    onload,
    groupWorkdir,
    workspace,
    onchanges,
    hasSavedChange,
  }: {
    value: Value;
    contentRef?: Entry["content"];
    outputLang?: string;
    onload?: () => unknown;
    groupWorkdir?: string;
    workspace?: string;
    onchanges?: (paths: string[]) => void;
    hasSavedChange?: (paths: string[]) => boolean;
  } = $props();

  const openDetails = getContext<((link: DetailLink) => void) | undefined>(detailLinks);
  const capture = $derived(openDetails && value.capture);
  const captureTitle = $derived(
    capture
      ? `View captured change for ${value.path}` +
          (value.observers?.length ? `\nAlso observed during: ${value.observers.join(", ")}` : "")
      : undefined,
  );
  const getFiles = getContext<CommandFileLookup | undefined>(commandFileLookup);
  const commandFiles = $derived(getFiles?.());

  function openFileTarget(resolvedPath: string, displayTarget: string, range?: LineRange) {
    if (!openDetails) return;
    const shown = workspace ? workspacePath(resolvedPath, workspace) : displayTarget;
    const label = range
      ? `${shown}:${range.first === range.last ? range.first : `${range.first}-${range.last}`}`
      : shown;
    openDetails({ kind: "file", path: resolvedPath, label, range });
  }

  const lines = (n: number) => `${n} ${n === 1 ? "line" : "lines"}`;
  const count = (sign: string, n: string) =>
    `<span class="${n === "0" ? "text-muted" : sign === "+" ? "text-positive" : "text-negative"}">${sign}${n}</span>`;

  // A compound command's result under its listed steps: the steps say what
  // ran, so the row holds only the outcome and the combined output.
  const result = $derived(value.batchExit && !value.code);
  const verb = $derived(result ? "" : (value.verb ?? value.kind ?? ""));
  const exited = $derived(value.exitCode != null && value.exitCode !== 0);
  const normalizedWorkdir = $derived(normalizeWorkdir(value.workdir, workspace));
  const showWorkdir = $derived(
    !result && !!normalizedWorkdir && (!groupWorkdir || normalizedWorkdir !== groupWorkdir),
  );
  const hasSuffix = $derived(
    showWorkdir || value.observers?.length || value.sources?.length || value.autoReload,
  );
  const editRoot = $derived(groupWorkdir || workspace);
  const displayPath = $derived(
    editRoot && value.path
      ? editWithin(value, editRoot, groupWorkdir ? workspace : undefined) || value.path
      : value.path,
  );
  const displayLabel = $derived(
    groupWorkdir && !value.path
      ? relativeEditLabel(value, groupWorkdir, workspace)
      : (value.label ?? ""),
  );
  const editPathTitle = $derived(
    groupWorkdir && !value.path && displayLabel !== (value.label ?? "")
      ? editFullPath(value)
      : undefined,
  );
  const labelParts = $derived(parts(displayLabel));
  // A label ending in "failed", as an MCP call's does, states the outcome the
  // status column shows for every failed action.
  const labelFailed = $derived(labelParts.length > 1 && labelParts.at(-1) === "failed");
  const actionFailed = $derived(!exited && (failed(value) || labelFailed));
  const changes = $derived((value.changes ?? []).filter((c) => !c.footer));
  const footer = $derived(value.changes?.find((c) => c.footer));
  // Labels join their parts with " · " and state diff counts as "+5 −3".
  // Render segments with space instead of punctuation; diff counts keep their
  // colours, while punctuation within code spans remains authored text. A
  // tool-managed edit's "(diagnostic: +5 -3)" reads as its plain counts.
  const formattedLabelParts = $derived(
    labelParts.slice(0, labelFailed ? -1 : undefined).flatMap((part) =>
      breakable(toolLabel(part, verb))
        .split(/(<code>[\s\S]*?<\/code>)/)
        .map((text, i) =>
          i % 2
            ? text
            : text
                .replace(/ \(diagnostic: ([^)]*)\)/g, (_, counts) =>
                  /^\+\d+ [−-]\d+$/.test(counts)
                    ? ` ${counts}`
                    : `\0<span class="text-muted">${counts}</span>`,
                )
                .replace(
                  /(^|\s)\+(\d+) [−-](\d+)(?=\s|$)/g,
                  (_, lead, added, removed) => `${lead}${count("+", added)} ${count("−", removed)}`,
                ),
        )
        .join("")
        .split("\0")
        .filter(Boolean),
    ),
  );
  const labelKey = $derived(formattedLabelParts.join("\0"));

  // Splits Activity's " · " separators, but not inside code spans.
  function parts(text: string): string[] {
    const out: string[] = [];
    // A label with an empty first part, such as a commit without a message,
    // starts with its separator.
    let start = text.startsWith("· ") ? 2 : 0;
    for (let i = start; i < text.length;) {
      if (text[i] === "`") {
        let n = 1;
        while (text[i + n] === "`") n++;
        const end = text.indexOf("`".repeat(n), i + n);
        i = end < 0 ? i + n : end + n;
      } else if (text.startsWith(" · ", i)) {
        out.push(text.slice(start, i));
        i = start = i + 3;
      } else i++;
    }
    out.push(text.slice(start));
    return out.filter(Boolean);
  }

  const hasOutput = $derived(!!value.tailLines || value.tail?.some((line) => line.trim()));
  const tailLines = $derived(value.tailLines ?? value.tail?.length ?? 0);
  const outputDisclosure = $derived(
    value.kind !== "error" &&
      hasOutput &&
      (value.foldOutput === "auto" && preferences.tools === "auto"
        ? !value.running && !actionFailed
        : value.foldOutput === true || tailLines > 1 || !!value.tailOmitted),
  );
  const code = $derived(value.code?.replace(/\n$/, ""));
  const multiline = $derived(
    (value.codeLines ?? 0) > 1 || (code !== undefined && code.includes("\n")),
  );
  const codeLines = $derived(value.codeLines ?? code?.split("\n").length ?? 0);
  // An operation's label names its subject, as an attached skill's name does
  // beside its optional source path; a read's targets are its subject.
  const reads = $derived(
    value.kind === "op" && (value.label || value.path) ? [] : (value.reads ?? []),
  );
  // A long one-line program shows an excerpt, as a longer one shows its first
  // line, with its full source behind the Script disclosure.
  const programExcerpt = 80;
  const excerpt = $derived(
    annotates(value) && !multiline && code && code.length > programExcerpt
      ? Array.from(code).slice(0, programExcerpt).join("").trimEnd()
      : undefined,
  );
  const search = $derived(value.search?.query ? value.search : undefined);
  const candidates = $derived(
    [
      ...reads.map((read) => commandFileCandidate(read.path, value, workspace, read.nonFile)),
      ...(search?.targets ?? []).map((target) => commandFileCandidate(target, value, workspace)),
    ].filter(Boolean),
  );
  // Ignore output-only updates to the same command row.
  const candidateKey = $derived(candidates.join("\0"));
  $effect(() => {
    if (commandFiles && workspace && candidateKey) {
      commandFiles.check(untrack(() => candidates));
    }
  });
  // A command with no label is its own subject: its first nonblank line takes
  // the label, followed by any label that annotates it.
  const headline = $derived(
    (!value.label || annotates(value)) && !reads.length && !search && code
      ? (value.codePreview ?? excerpt ?? code.split("\n").find((line) => line.trim()) ?? "")
      : undefined,
  );
  // Tool arguments and results often carry JSON text inside a JSON string;
  // they read as one indented document.
  const json = $derived.by(() => {
    if (value.lang !== "json" || !code) return undefined;
    if (value.opaqueJSON) return code;
    const decode = (v: unknown): unknown => {
      if (typeof v === "string" && /^\s*[[{]/.test(v)) {
        try {
          return decode(JSON.parse(v));
        } catch {
          return v;
        }
      }
      if (Array.isArray(v)) return v.map(decode);
      if (v && typeof v === "object")
        return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, decode(x)]));
      return v;
    };
    try {
      return JSON.stringify(decode(JSON.parse(code)), null, 2);
    } catch {
      return code;
    }
  });
  // The row opens the source or tool payload independently of output.
  const fold = $derived.by(() => {
    if (json !== undefined || (value.codeLines && value.lang === "json"))
      return {
        name: "Arguments and result",
        json: true,
        lines: lines(value.codeLines ?? json?.split("\n").length ?? codeLines),
      };
    if (
      multiline ||
      excerpt !== undefined ||
      (value.codePreview && value.codePreview !== code) ||
      (value.foldSource && !!code)
    ) {
      const name = value.foldSource ? "Source" : "Script";
      return { name, lines: lines(codeLines) };
    }
    return undefined;
  });
  const status = $derived(
    hasOutput ||
      value.running ||
      value.pending ||
      exited ||
      actionFailed ||
      !!value.approval ||
      !!value.editOutcome ||
      !!value.duration,
  );
  const output = $derived.by(() => {
    const shown = tailLines;
    return value.tailOmitted
      ? `last ${shown} of ${lines(shown + value.tailOmitted)}`
      : lines(shown);
  });
  // Disclosed text renders, and is highlighted, once it is opened.
  let scriptOpen = $state(false);
  let outputOpen = $state(false);
  $effect(() => {
    if ((scriptOpen && value.codeLines) || (outputOpen && value.tailLines)) onload?.();
  });
  // A Run label quotes its command as inline code.
  const commandLabel = (html: string) => (node: HTMLElement) => {
    if (html && (verb === "Run" || verb === "Ran" || verb === "Running"))
      return highlightWithin(node, "code", () => "bash", true);
  };
  const verbInk: Record<string, string> = {
    run: "text-kind-run",
    read: "text-kind-read",
    write: "text-kind-write",
    fail: "text-negative",
  };
  const eventLabel = $derived(value.skipped ? "Skipped" : verb);
  const verbFamily = $derived(exited || actionFailed ? "fail" : (family(verb) ?? ""));
  const verbLower = $derived(verb.toLowerCase());
  const changeCodes: Record<string, string> = { A: "text-positive", D: "text-negative" };
  // Details below the label use the card's full width, past the meta column.
  const extra = "col-[2/-1] min-w-0 max-sm:col-span-full";
  const block = `${codeBlock} mt-1 mb-1.5`;
  const scroll = `${block} max-h-80 px-3 py-2.5`;
  const toggle =
    "-my-1.5 inline-flex min-h-8 items-center gap-1 rounded-control px-2 font-sans text-small text-muted hover:bg-active hover:text-ink max-sm:min-h-11";
  const rowClasses = $derived([
    "min-w-0 col-span-full items-start",
    value.pending ? "opacity-55" : value.subsumed && "opacity-70",
    value.effect ? effectGrid(preferences.eventLabels) : "w-full grid grid-cols-subgrid",
  ]);
</script>

{#snippet answerImages(images: QuestionAnswerImage[] | undefined)}
  {#if images?.length}
    <div class="mt-2 flex flex-wrap items-start gap-2">
      {#each images as image, i (`${image.itemId}:${image.index}`)}
        <UserImage
          entry={image}
          index={image.index}
          image=""
          label={`Answer image ${i + 1}`}
          small
        />
      {/each}
    </div>
  {/if}
{/snippet}

{#snippet rowBody()}
  <div
    {@attach capture || fold || outputDisclosure ? inspectRow : undefined}
    data-captured-edit={capture?.path}
    class={[
      "relative col-span-full grid grid-cols-subgrid items-start py-[5px]",
      (capture || fold || outputDisclosure) &&
        "cursor-pointer rounded-control hover:bg-hover has-focus-visible:bg-hover",
    ]}
    title={captureTitle ??
      (fold ? `${fold.name}: ${fold.lines}` : outputDisclosure ? `Output: ${output}` : undefined)}
  >
    {#if capture}
      <button
        type="button"
        class="inspect sr-only outline-none"
        aria-label={captureTitle}
        onclick={() => capture && openDetails?.({ kind: "capture", ...capture })}
      ></button>
    {:else if fold}
      <button
        type="button"
        class="inspect sr-only outline-none"
        aria-expanded={scriptOpen}
        aria-label={`${fold.name}: ${fold.lines}`}
        onclick={() => (scriptOpen = !scriptOpen)}
      ></button>
    {:else if outputDisclosure}
      <Trace.CollapsibleTrigger
        class="inspect sr-only outline-none"
        aria-label={`Output: ${output}`}
      />
    {/if}
    <Trace.Line
      status={exited || actionFailed
        ? "error"
        : value.running
          ? "running"
          : value.pending
            ? "pending"
            : undefined}
      title={eventLabel}
      class={[
        "min-h-5 gap-2 text-small font-medium whitespace-nowrap data-[status=pending]:opacity-100",
        preferences.eventLabels && "max-sm:col-span-full",
      ]}
    >
      {#if value.skipped || verb}
        <Trace.Icon class={["size-3.5", verbInk[verbFamily] ?? "text-muted"]}>
          {#if value.running}
            <Spinner class="size-3.5 text-working-ink" aria-label="Running" />
          {:else if verbFamily === "fail"}
            <CircleAlertIcon />
          {:else if value.questions?.length}
            <QuestionIcon />
          {:else if verbLower === "schedule"}
            <MoonStar />
          {:else if verbLower === "resume"}
            <Sunrise />
          {:else if verbLower === "project"}
            <FolderSyncIcon />
          {:else if verbLower === "search"}
            <SearchIcon />
          {:else if verbLower === "delete" || verbLower === "deleted"}
            <Trash2Icon />
          {:else if verbLower === "commit" || verbLower === "committed" || verbLower === "stage" || verbLower === "diff"}
            <GitCommitHorizontalIcon />
          {:else if verbLower === "attach" || verbLower === "attached" || verbLower === "attached skill"}
            <PaperclipIcon />
          {:else if verbFamily === "write"}
            <FilePenLineIcon />
          {:else if verbFamily === "read"}
            <FileTextIcon />
          {:else}
            <TerminalIcon />
          {/if}
        </Trace.Icon>
        <Trace.Title
          class={[
            verbFamily === "fail" ? "text-negative" : "text-muted",
            !preferences.eventLabels && !value.skipped && "sr-only",
          ]}
        >
          {eventLabel}
        </Trace.Title>
      {/if}
    </Trace.Line>
    <!-- Code in a tool label is the subject itself, not an aside: mono, no chip. -->
    <!-- Rows share their entry's columns; a row without status lends the status
       column to its label, so paths wrap only where the row runs out. -->
    <div class={["min-w-0 wrap-break-word [&_code]:text-code", !status && "col-span-2"]}>
      {#if reads.length}
        {#each reads as read, i (i)}
          {@const resolvedPath = commandFileCandidate(read.path, value, workspace, read.nonFile)}
          {@const inSavedDiff = resolvedPath && hasSavedChange?.([resolvedPath])}
          {@const addressable = resolvedPath && commandFiles?.has(resolvedPath)}
          {@const parsedRanges = (read.ranges ?? []).map((raw) => ({
            raw,
            parsed: parseCommandLineRange(raw),
          }))}
          {@const validRanges = parsedRanges.filter((entry) => entry.parsed !== undefined)}
          {@const singleValidRange = parsedRanges.length === 1 && validRanges.length === 1}
          {@const hasSeparateRanges = Boolean(
            addressable && parsedRanges.length && !singleValidRange,
          )}
          <div
            class={[
              "max-w-full min-w-0 items-baseline gap-x-1.5 gap-y-0.5 font-mono text-code",
              hasSuffix && i === reads.length - 1 ? "inline-flex" : "flex",
              hasSeparateRanges && "flex-wrap",
            ]}
          >
            {#if addressable}
              {#if singleValidRange}
                {@const only = validRanges[0]}
                <button
                  type="button"
                  class={targetPill}
                  data-command-target={resolvedPath}
                  data-command-range={only.raw}
                  title={`${resolvedPath}:${only.raw}`}
                  onclick={() => openFileTarget(resolvedPath, read.path, only.parsed)}
                >
                  <code class="min-w-0"><Path path={read.path} title={resolvedPath} /></code><span
                    class="shrink-0 whitespace-nowrap text-muted"
                  >
                    :{only.raw}
                  </span>
                </button>
              {:else}
                <button
                  type="button"
                  class={targetPill}
                  data-command-target={resolvedPath}
                  title={resolvedPath}
                  onclick={() => openFileTarget(resolvedPath, read.path)}
                >
                  <code class="min-w-0"><Path path={read.path} title={resolvedPath} /></code>
                </button>
                {#if parsedRanges.length}
                  <span class="inline-flex flex-wrap items-baseline gap-1 text-muted">
                    {#each parsedRanges as item, r (r)}
                      {#if item.parsed}
                        <button
                          type="button"
                          class={rangePill}
                          data-command-target={resolvedPath}
                          data-command-range={item.raw}
                          aria-label={`${read.path} lines ${item.raw}`}
                          title={`Open ${resolvedPath} lines ${item.raw}`}
                          onclick={() => openFileTarget(resolvedPath, read.path, item.parsed)}
                        >
                          {item.raw}
                        </button>
                      {:else}
                        <span class="wrap-anywhere">{item.raw}</span>
                      {/if}
                    {/each}
                  </span>
                {/if}
              {/if}
            {:else}
              <span class="flex min-w-0 flex-wrap font-mono text-code">
                <Path path={read.path} />{#if read.ranges?.length}
                  <span class="wrap-anywhere text-muted">:{read.ranges.join(",")}</span>
                {/if}
              </span>
            {/if}
            {#if inSavedDiff && onchanges}
              <button
                type="button"
                class={diffPill}
                data-command-diff={resolvedPath}
                aria-label={`Saved Diff for ${read.path}`}
                title={`View Saved Diff for ${resolvedPath}`}
                onclick={() => onchanges([resolvedPath])}
              >
                <Icon name="diff" size={12} />
                <span>Diff</span>
              </button>
            {/if}
          </div>
        {/each}
      {:else if search}
        <span class="inline-flex max-w-full flex-wrap items-baseline gap-x-1.5 gap-y-0.5">
          <code class="text-accent">{search.query}</code>
          {#if search.targets.length}
            <span class="text-muted">in</span>
            {#each search.targets as target, i (i)}
              {@const resolvedPath = commandFileCandidate(target, value, workspace)}
              {@const inSavedDiff = resolvedPath && hasSavedChange?.([resolvedPath])}
              {@const addressable = resolvedPath && commandFiles?.has(resolvedPath)}
              {#if addressable || inSavedDiff}
                <span class="inline-flex max-w-full min-w-0 items-baseline gap-1">
                  {#if addressable}
                    <button
                      type="button"
                      class={targetPill}
                      data-command-target={resolvedPath}
                      title={resolvedPath}
                      onclick={() => openFileTarget(resolvedPath, target)}
                    >
                      <code class="tool-operand min-w-0">
                        <Path path={target} title={resolvedPath} />
                      </code>
                    </button>
                  {:else}
                    <code class="tool-operand">{target}</code>
                  {/if}
                  {#if inSavedDiff && onchanges}
                    <button
                      type="button"
                      class={diffPill}
                      data-command-diff={resolvedPath}
                      aria-label={`Saved Diff for ${target}`}
                      title={`View Saved Diff for ${resolvedPath}`}
                      onclick={() => onchanges([resolvedPath])}
                    >
                      <Icon name="diff" size={12} />
                      <span>Diff</span>
                    </button>
                  {/if}
                </span>
              {:else}
                <code class="tool-operand">{target}</code>
              {/if}
            {/each}
          {/if}
        </span>
      {:else if value.path}
        <div
          class={[
            "max-w-full min-w-0 flex-wrap items-baseline gap-x-2",
            hasSuffix ? "inline-flex" : "flex",
          ]}
        >
          <span class="min-w-0 font-mono text-code">
            {#if scriptOpen && value.foldSource}
              <bdi class="wrap-anywhere" style="direction: ltr">{value.path}</bdi>
            {:else}
              <Path path={displayPath!} title={value.path} />
            {/if}
          </span>
          {#each formattedLabelParts as part, i (i)}
            {#if i > 0}{" "}{/if}<span class="min-w-0 wrap-anywhere text-muted">{@html part}</span>
          {/each}
        </div>
      {:else if headline !== undefined}
        <code>
          <Code code={headline} lang={value.lang} wrap />{#if multiline || excerpt !== undefined}
            <span class="text-muted">{" …"}</span>
          {/if}
        </code>{#if formattedLabelParts.length}
          {" "}<span
            class={formattedLabelParts.length > 1
              ? "inline-flex max-w-full flex-wrap items-baseline gap-x-2"
              : "inline-block"}
            {@attach commandLabel(labelKey)}
          >
            {#if formattedLabelParts.length > 1}
              {#each formattedLabelParts as part, i (i)}
                {#if i > 0}{" "}{/if}<span class="min-w-0"
                  >{#if i === 0 && annotates(value)}{"· "}{/if}{@html part}</span
                >
              {/each}
            {:else}
              {#if annotates(value)}{"· "}{/if}{@html formattedLabelParts[0]}
            {/if}
          </span>
        {/if}
      {:else if formattedLabelParts.length}
        {#if formattedLabelParts.length > 1}
          <span
            title={editPathTitle}
            class="inline-flex max-w-full flex-wrap items-baseline gap-x-2"
            {@attach commandLabel(labelKey)}
          >
            {#each formattedLabelParts as part, i (i)}
              {#if i > 0}{" "}{/if}<span class="min-w-0">{@html part}</span>
            {/each}
          </span>
        {:else}
          <span title={editPathTitle} {@attach commandLabel(labelKey)}
            >{@html formattedLabelParts[0]}</span
          >
        {/if}
      {/if}
      {#if value.questions?.length}
        <ul class="grid gap-2 py-0.5 text-small [&_.prose]:text-small">
          {#each value.questions as q, i (i)}
            {@const questionText = q.text ?? q.question}
            {@const questionContext = referenceContext(questionText)}
            {@const blockQuestion = hasBlockMarkdown(questionText)}
            {@const answer = q.skipped ? "Skipped" : q.answer}
            {@const blockAnswer = answer ? hasBlockMarkdown(answer, questionContext) : false}
            <li>
              {#if q.text}
                <AssistantMarkdown text={q.text} breaks />
              {:else}
                <Markdown text={questionText} inline={!blockQuestion} breaks={blockQuestion} />
              {/if}
              {#if answer}
                <div class="text-muted">
                  <Markdown text={answer} context={questionContext} inline={!blockAnswer} breaks />
                </div>
              {/if}
              {#if q.note}
                <div class="text-muted">
                  <Markdown text={q.note} context={questionContext} breaks />
                </div>
              {/if}
              {@render answerImages(q.images)}
            </li>
          {/each}
        </ul>
        {@render answerImages(value.questionImages)}
      {/if}
      {#if value.observers?.length}
        <span class="ml-1 text-small text-muted"
          >Observed by {value.observers.length + 1} commands</span
        >
      {/if}
      {#each value.sources ?? [] as source, i (i)}
        <Tag mono class="ml-1.5 align-[1px]">{source}</Tag>
      {/each}
      {#if value.autoReload}
        <span class="ml-2 inline-block whitespace-nowrap text-small text-muted"
          >(auto reloaded)</span
        >
      {/if}
      {#if showWorkdir}
        <span class="ml-1 inline-block max-w-full text-muted">
          {`in `}<span class="font-mono">
            <Path path={normalizedWorkdir} title={value.workdir} />
          </span>
        </span>
      {/if}
    </div>
    {#if status}
      <span
        class="flex min-h-5 items-center justify-end gap-2 font-mono text-small whitespace-nowrap tabular-nums"
      >
        {#if fold && outputDisclosure}
          <Trace.CollapsibleTrigger
            aria-label={`Output: ${output}`}
            title={`Output: ${output}`}
            class={toggle}
          >
            <LogsIcon size={14} />
          </Trace.CollapsibleTrigger>
        {/if}
        {#if value.running}
          <span class="inline-flex items-center gap-1.5 text-working-ink">
            <Dot tone="running" size={6} />running
          </span>
        {:else if value.pending}
          <span class="inline-flex items-center gap-1.5 text-muted">
            <Dot tone="idle" size={6} />pending
          </span>
        {:else if exited}
          <Tag tone="negative">exit {value.exitCode}</Tag>
        {:else if actionFailed}
          <Tag tone="negative">{value.hook?.status ?? "failed"}</Tag>
        {/if}
        {#if value.approval}<ApprovalBadge approval={value.approval} />{/if}
        {#if value.editOutcome}
          <Tag tone={value.editOutcome === "failed" ? "negative" : "neutral"}>
            {value.editOutcome}
          </Tag>
        {/if}
        {#if value.duration}<span class="text-muted">{duration(value.duration)}</span>{/if}
      </span>
    {/if}
  </div>
  {#if fold ? scriptOpen : value.codeLines || (code && value.fenced && headline === undefined)}
    <div class={extra}>
      {#if fold?.json}
        <pre class="{scroll} whitespace-pre-wrap wrap-anywhere"><Code
            code={json ?? ""}
            lang="json"
          /></pre>
      {:else if fold}
        <pre class="{scroll} whitespace-pre"><Code code={code ?? ""} lang={value.lang} /></pre>
      {:else}
        <pre class="{block} px-2.5 py-1.5 whitespace-pre"><Code
            code={code ?? ""}
            lang={value.lang}
          /></pre>
      {/if}
    </div>
  {/if}

  {#if changes.length || footer}
    <div class={extra}>
      {#if changes.length}
        <ul class="mt-1 text-code leading-5">
          {#each changes as change, i (i)}
            <li class="grid grid-cols-[14px_minmax(0,1fr)_auto] gap-2">
              <span class="font-mono {changeCodes[change.code ?? ''] ?? 'text-kind-write'}">
                {change.code ?? change.verb ?? ""}
              </span>
              <span class="min-w-0 font-mono">
                {#if change.code || change.verb}
                  <Path path={change.label ?? ""} />
                {:else}
                  <span class="block truncate">{change.label}</span>
                {/if}
              </span>
              {#if change.added || change.removed}
                <span class="font-mono tabular-nums">
                  {@html `${count("+", String(change.added ?? 0))} ${count("−", String(change.removed ?? 0))}`}
                </span>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
      {#if footer}
        <div class="mt-0.5 flex flex-wrap gap-x-2 text-small text-muted">
          <span class="font-mono">{footer.label}</span>
          {#if footer.added || footer.removed}
            <span class="font-mono tabular-nums">
              {@html `${count("+", String(footer.added ?? 0))} ${count("−", String(footer.removed ?? 0))}`}
            </span>
          {/if}
          {#each footer.note?.split(" · ") ?? [] as note, i (i)}<span>{note}</span>{/each}
        </div>
      {/if}
    </div>
  {/if}

  {#if value.waits?.length}
    <div class={[extra, "flex flex-wrap items-center gap-2 text-muted"]}>
      <span>Waiting on</span>
      {#each value.waits as wait}
        <Tag>
          {streams.current.label(wait.name)}{#if wait.status}
            <span class="ml-1">({wait.status})</span>
          {/if}
        </Tag>
      {/each}
    </div>
  {/if}

  {#if hasOutput && (!outputDisclosure || outputOpen)}
    {@const outputText = value.tail?.join("\n") ?? ""}
    {@const resolveOutput =
      value.tailOmitted && contentRef?.itemId
        ? async () => {
            const live =
              contentRef.turnId && contentRef.itemId
                ? streams.current.activityDetailsItem(contentRef.turnId, contentRef.itemId)
                : undefined;
            if (live?.type === "commandExecution" && live.aggregatedOutput) {
              return live.aggregatedOutput;
            }
            try {
              const res = await streams.current.readContent(contentRef);
              if (res.item?.type === "commandExecution" && res.item.aggregatedOutput) {
                return res.item.aggregatedOutput;
              }
            } catch {
              // Fall back to the visible tail when full output cannot be read.
            }
            return outputText;
          }
        : undefined}
    <div class={extra}>
      {#snippet outputContent()}
        <div class="relative">
          <pre class="{scroll} pr-9 whitespace-pre"><Code
              code={outputText}
              lang={outputLang}
            /></pre>
          {#if outputText}
            <div
              class="absolute top-1.5 right-1.5 flex items-center gap-1 rounded-control bg-composer/90"
            >
              <ResponseCopy
                text={outputText}
                resolveText={resolveOutput}
                variant="code"
                label="Copy output"
                copied="Output copied."
              />
            </div>
          {/if}
        </div>
      {/snippet}
      {#if outputDisclosure}
        <Trace.CollapsibleContent class="m-0 border-0 p-0 text-ink">
          {@render outputContent()}
        </Trace.CollapsibleContent>
      {:else}
        {@render outputContent()}
      {/if}
    </div>
  {/if}
{/snippet}

{#if outputDisclosure}
  <Trace.Collapsible bind:open={outputOpen} data-ai-element="tool" class={rowClasses}>
    {@render rowBody()}
  </Trace.Collapsible>
{:else}
  <div data-ai-element="tool" class={rowClasses}>
    {@render rowBody()}
  </div>
{/if}
