<script lang="ts">
  import { tick, untrack } from "svelte";
  import { preferredScrollBehavior } from "./diff";
  import EntryView from "./EntryView.svelte";
  import InlineDetails from "./InlineDetails.svelte";
  import { fitsInlineDetails, mustOpenDetailsPane } from "./inline-details";
  import { date } from "./format";
  import {
    editEntryPaths,
    failed,
    hasDetails,
    isEditEntry,
    isUser,
    isView,
    joinsEdit,
    mergeEdits,
    responseText,
  } from "./kinds";
  import { groupTools, activitySummary } from "./tool-activity";
  import Path from "./Path.svelte";
  import { preferences } from "./preferences.svelte";
  import ReferenceSelection from "./ReferenceSelection.svelte";
  import ResponseCopy from "./ResponseCopy.svelte";
  import type { Entry, ThreadItem } from "./protocol";
  import { errorText } from "./transport";
  import type { AcpStreamAdapter } from "./acp-stream.svelte";
  import type { Stream } from "./stream.svelte";
  import Icon from "./ui/Icon.svelte";
  import { Skeleton } from "./ui/skeleton";
  import { emptyBox, rowAction } from "./ui/styles";
  import { segmentWorkdirRows, workdirGroups } from "./workdir";

  // The real button owns keyboard activation. Delegate pointer clicks from the
  // row so selecting text and using nested links and disclosures still work.
  function inspectRow(node: HTMLElement) {
    function click(event: MouseEvent) {
      if (
        event.defaultPrevented ||
        !(event.target instanceof Element) ||
        event.target.closest(
          "a,button,summary,input,textarea,select,audio,video,[role=button],[role=link],[data-inline-details]",
        ) ||
        document.getSelection()?.isCollapsed === false
      )
        return;
      node.querySelector<HTMLButtonElement>(":scope > .inspect")?.click();
    }
    node.addEventListener("click", click);
    return () => node.removeEventListener("click", click);
  }

  let {
    entries,
    transcript,
    owner = "/root",
    workspace,
    jumps = 0,
    empty = "No messages yet.",
    onselect,
    onreference,
    onchanges,
    hasSavedChange,
    onhiddenhooks,
  }: {
    entries: readonly Entry[];
    transcript?: Stream | AcpStreamAdapter;
    owner?: string;
    workspace?: string;
    jumps?: number;
    empty?: string;
    onselect?: (entry: Entry) => void;
    onreference?: (text: string, description: string, source: string) => boolean;
    onchanges?: (paths: string[]) => void;
    hasSavedChange?: (paths: string[]) => boolean;
    onhiddenhooks?: (count: number) => void;
  } = $props();

  let scroller = $state<HTMLElement>();
  let contentEl = $state<HTMLElement>();
  let pinned = $state(true);
  let mountedSource: Stream | AcpStreamAdapter | undefined;
  let mountedScroller: HTMLElement | undefined;
  let pagingViewport: HTMLElement | undefined;

  type ReadingPosition = NonNullable<Stream["scroll"]>;
  const rowIdentity = (entry: Entry) =>
    entry.rowKey ?? JSON.stringify([entry.turnId, entry.itemId ?? entry.seq]);

  const isHiddenHook = (entry: Entry): boolean => {
    if (entry.kind !== "hook") return false;
    if (preferences.hooks === "all") return false;
    if (preferences.hooks === "off") return true;
    return !entry.values?.some(failed);
  };

  // A completion must not unmount a focused command link.
  let focusedLive = $state<string>();
  let flashedId = $state<string>();
  let flashTimer: ReturnType<typeof setTimeout> | undefined;
  let jumping = false;
  let jumpGuardTimer: ReturnType<typeof setTimeout> | undefined;
  let inlineOpen = $state<Record<string, { item?: ThreadItem; loading?: boolean; error?: string }>>(
    {},
  );
  const inlineAborts = new Map<string, AbortController>();

  function closeInline(rowId: string) {
    inlineAborts.get(rowId)?.abort();
    inlineAborts.delete(rowId);
    if (rowId in inlineOpen) {
      const next = { ...inlineOpen };
      delete next[rowId];
      inlineOpen = next;
    }
  }

  function openInlineOrDetails(rowId: string, entry: Entry) {
    if (rowId in inlineOpen) {
      closeInline(rowId);
      return;
    }
    if (mustOpenDetailsPane(entry)) {
      onselect?.(entry);
      return;
    }
    const source = transcript;
    const ref = entry.content;
    const live =
      ref?.turnId && ref.itemId && source && "activityDetailsItem" in source
        ? source.activityDetailsItem(ref.turnId, ref.itemId)
        : undefined;
    if (live !== undefined) {
      if (fitsInlineDetails(entry, live)) {
        inlineOpen = { ...inlineOpen, [rowId]: { item: live } };
      } else {
        onselect?.(entry);
      }
      return;
    }
    const attachmentDetails = entry.kind === "attachments" || !!entry.sourceReceipts?.length;
    if (attachmentDetails || !ref?.itemId) {
      if (fitsInlineDetails(entry)) {
        inlineOpen = { ...inlineOpen, [rowId]: {} };
      } else {
        onselect?.(entry);
      }
      return;
    }
    if (!source || !("readContent" in source)) {
      onselect?.(entry);
      return;
    }
    const controller = new AbortController();
    inlineAborts.get(rowId)?.abort();
    inlineAborts.set(rowId, controller);
    inlineOpen = { ...inlineOpen, [rowId]: { loading: true } };
    void source
      .readContent(ref, controller.signal)
      .then((res) => {
        if (controller.signal.aborted || transcript !== source) return;
        inlineAborts.delete(rowId);
        if (fitsInlineDetails(entry, res.item)) {
          inlineOpen = { ...inlineOpen, [rowId]: { item: res.item } };
        } else {
          closeInline(rowId);
          onselect?.(entry);
        }
      })
      .catch((failure) => {
        if (controller.signal.aborted || transcript !== source) return;
        inlineAborts.delete(rowId);
        inlineOpen = { ...inlineOpen, [rowId]: { error: errorText(failure) } };
      });
  }
  const filtered = $derived.by(() => {
    let hiddenHooks = 0;
    const grouped: {
      entry: Entry;
      rawAt: string;
      views?: Entry[];
      thoughts?: Entry[];
      edits?: Entry[];
    }[] = [];
    for (const entry of entries) {
      if (entry.kind === "reasoning" && !currentEntry(entry).values?.length) continue;
      // A code-mode edit appears once its receipt names the files, as in the terminal.
      if (entry.retainedFileChange && !currentEntry(entry).values?.length) continue;
      if (isHiddenHook(entry)) {
        hiddenHooks++;
        continue;
      }
      const last = grouped.at(-1);
      if (last?.thoughts && entry.kind === "reasoning" && entry.agent === last.entry.agent) {
        last.thoughts.push(entry);
        continue;
      }
      if (
        preferences.tools === "auto" &&
        last?.views &&
        last.entry.turnId === entry.turnId &&
        !last.entry.running &&
        !entry.running &&
        !last.entry.outcome &&
        !entry.outcome &&
        isView(entry) &&
        entry.agent === last.entry.agent &&
        entry.values?.[0]?.verb === last.entry.values?.[0]?.verb
      ) {
        last.views.push(entry);
        continue;
      }
      const current = currentEntry(entry);
      const lastCurrent = last ? currentEntry(last.entry) : undefined;
      if (
        preferences.tools === "auto" &&
        last &&
        lastCurrent &&
        !last.thoughts &&
        !last.views &&
        last.entry.turnId === entry.turnId &&
        joinsEdit(lastCurrent, current) &&
        !lastCurrent.values?.[0]?.approval &&
        !current.values?.[0]?.approval
      ) {
        (last.edits ??= [last.entry]).push(entry);
        continue;
      }
      const rawAt = entry.observed ? date(entry.observed).slice(11) : "";
      grouped.push({
        entry,
        rawAt,
        views: isView(entry) ? [entry] : undefined,
        thoughts: entry.kind === "reasoning" ? [entry] : undefined,
      });
    }
    let previous = "";
    const out: {
      entry: Entry;
      id: string;
      at: string;
      continues?: boolean;
      work: boolean;
      joined: boolean;
      views?: Entry[];
      thoughts?: Entry[];
      edits?: Entry[];
    }[] = [];
    for (const row of grouped) {
      let rawAt = row.rawAt;
      let thoughts = row.thoughts;
      if (thoughts && preferences.thoughts === "hidden") {
        thoughts = thoughts.filter((entry) => entry.running);
        const live = thoughts[0];
        if (!live) continue;
        rawAt = live.observed ? date(live.observed).slice(11) : "";
      }
      const user = isUser(row.entry);
      // Adjacency changes only where the controls sit, never what is shown or copied.
      const prior = out.at(-1);
      if (prior && !user && prior.entry.turnId === row.entry.turnId) prior.continues = true;
      // The rail connects visual neighbors, not results. Keep each item's
      // original row key, disclosure, action and live rendering independent.
      const work = [
        "tool",
        "attachments",
        "reasoning",
        "hook",
        "compaction",
        "question",
        "question_reply",
      ].includes(row.entry.kind ?? "");
      const joined =
        !!prior?.work &&
        !!row.entry.turnId &&
        prior.entry.turnId === row.entry.turnId &&
        prior.entry.agent === row.entry.agent;
      out.push({
        entry: row.entry,
        work,
        joined: work && joined,
        id: rowIdentity(row.entry),
        at: user || rawAt !== previous ? rawAt : "",
        views: row.views,
        thoughts,
        edits: row.edits,
      });
      previous = rawAt;
    }
    return { rows: out, hiddenHooks };
  });
  const rows = $derived(filtered.rows);
  const lastRow = $derived(rows.at(-1));
  // Latest rows are already visible at the bottom on initial open.
  const eager = $derived(new Set(rows.slice(-12)));
  $effect(() => {
    onhiddenhooks?.(filtered.hiddenHooks);
  });

  const segments = $derived.by(() => {
    const { grouped, directories } = groupTools(
      rows,
      workdirGroups(rows, workspace),
      preferences.tools,
      currentEntry,
      focusedLive,
    );
    return segmentWorkdirRows(grouped, directories);
  });
  type DisplayRow = Extract<(typeof segments)[number], { kind: "row" }>["row"];
  const segmentKey = (segment: (typeof segments)[number]) =>
    segment.kind === "row"
      ? segment.row.id
      : `workdir:${JSON.stringify([segment.workdir, segment.rows[0].id])}`;

  function currentEntry(entry: Entry): Entry {
    return transcript?.entry(entry.seq) ?? entry;
  }

  function renderedThoughts(thoughts: Entry[] | undefined): Entry[] | undefined {
    if (!thoughts) return undefined;
    const current = thoughts.map(currentEntry);
    if (preferences.thoughts !== "hidden") return current;
    return current.map((entry) => ({
      ...entry,
      values: entry.values?.filter((value) => value.live),
    }));
  }

  function readingPosition(viewport: HTMLElement): ReadingPosition {
    const position: ReadingPosition = { top: viewport.scrollTop, pinned };
    if (pinned) return position;
    const { left, top, width, height } = viewport.getBoundingClientRect();
    const hit = viewport.ownerDocument.elementFromPoint(
      left + width / 2,
      top + Math.min(48, height / 2),
    );
    // A modal covers the transcript during display changes. Keep the last
    // visible row and its offset, including across repeated changes.
    if (!viewport.contains(hit)) {
      position.anchor = transcript?.scroll?.anchor;
      return position;
    }
    const row = hit?.closest<HTMLElement>("[data-entry-id], [data-activity-id]");
    const id = row?.dataset.entryId ?? row?.dataset.activityId;
    if (row && id && viewport.contains(row)) {
      position.anchor = { id, offset: row.getBoundingClientRect().top - top };
    }
    return position;
  }

  function findRow(viewport: HTMLElement, id: string) {
    const row = viewport.querySelector<HTMLElement>(`[data-entry-id="${CSS.escape(id)}"]`);
    return row?.closest<HTMLElement>("details.activity:not([open])") ?? row;
  }

  function findJumpTarget(
    viewport: HTMLElement,
    target: { turnId?: string; itemId?: string; seq: number },
  ): { id: string; row?: HTMLElement } {
    const id = JSON.stringify([target.turnId, target.itemId ?? target.seq]);
    const byId = viewport.querySelector<HTMLElement>(`[data-entry-id="${CSS.escape(id)}"]`);
    if (byId) return { id, row: byId };
    if (target.seq > 0) {
      const bySeq = viewport.querySelector<HTMLElement>(`[data-entry="${target.seq}"]`);
      if (bySeq) return { id: bySeq.dataset.entryId ?? id, row: bySeq };
    }
    return { id };
  }

  async function jumpToEntry(target: { turnId?: string; itemId?: string; seq: number }) {
    const viewport = scroller;
    const source = transcript;
    if (!viewport) return;
    let found = findJumpTarget(viewport, target);
    if (source) {
      for (let pages = 0; !found.row && pages < 20; pages++) {
        if (!source.hasEarlier || !(await source.earlier())) break;
        await tick();
        if (scroller !== viewport || transcript !== source) return;
        found = findJumpTarget(viewport, target);
      }
    }
    const row = found.row;
    if (!row) return;
    for (
      let ancestor = row.parentElement?.closest<HTMLDetailsElement>("details");
      ancestor && viewport.contains(ancestor);
      ancestor = ancestor.parentElement?.closest<HTMLDetailsElement>("details")
    ) {
      ancestor.open = true;
    }
    row.setAttribute("data-anchor-layout", "");
    pinned = false;
    jumping = true;
    clearTimeout(jumpGuardTimer);
    const computeTop = () => {
      const viewRect = viewport.getBoundingClientRect();
      const rowRect = row.getBoundingClientRect();
      return Math.max(
        0,
        viewport.scrollTop + rowRect.top - viewRect.top - (viewRect.height - rowRect.height) / 2,
      );
    };
    const targetTop = computeTop();
    const rowId = row.dataset.entryId ?? found.id;
    if (source) {
      source.scroll = {
        top: targetTop,
        pinned: false,
        anchor: { id: rowId, offset: (viewport.clientHeight - row.offsetHeight) / 2 },
      };
    }
    viewport.scrollTo({ top: targetTop, behavior: preferredScrollBehavior() });
    const settle = () => {
      jumping = false;
      if (scroller === viewport && row.isConnected) {
        // Deferred rows expanding during smooth scroll can shift the target;
        // recenter once if it landed outside the visible band.
        const viewRect = viewport.getBoundingClientRect();
        const rowRect = row.getBoundingClientRect();
        if (rowRect.top < viewRect.top + 24 || rowRect.bottom > viewRect.bottom - 24) {
          viewport.scrollTop = computeTop();
        }
        if (source) source.scroll = readingPosition(viewport);
      }
      requestAnimationFrame(() => row.removeAttribute("data-anchor-layout"));
    };
    const onScrollEnd = () => {
      clearTimeout(jumpGuardTimer);
      settle();
    };
    viewport.addEventListener("scrollend", onScrollEnd, { once: true });
    jumpGuardTimer = setTimeout(() => {
      viewport.removeEventListener("scrollend", onScrollEnd);
      settle();
    }, 700);
    flashedId = rowId;
    clearTimeout(flashTimer);
    flashTimer = setTimeout(() => {
      flashedId = undefined;
    }, 1100);
  }

  function restorePosition(viewport: HTMLElement, position: ReadingPosition) {
    if (position.pinned) {
      viewport.scrollTop = viewport.scrollHeight;
      return;
    }
    const anchor = position.anchor;
    const row = anchor && findRow(viewport, anchor.id);
    if (row && row.classList.contains("deferred") && -anchor.offset >= row.offsetHeight) {
      // A deep offset may land past the skipped row's placeholder. Keep only
      // this row laid out until the restored position has been painted.
      row.setAttribute("data-anchor-layout", "");
      requestAnimationFrame(() => {
        requestAnimationFrame(() => row.removeAttribute("data-anchor-layout"));
      });
    }
    // Align an existing row instead of measuring the list height: retained
    // rows can grow at the other end, and skipped rows have estimated heights.
    const top = row
      ? viewport.scrollTop +
        row.getBoundingClientRect().top -
        viewport.getBoundingClientRect().top -
        anchor.offset
      : position.top;
    if (Math.abs(viewport.scrollTop - top) >= 1) viewport.scrollTop = top;
  }

  async function maybeEarlier(viewport: HTMLElement) {
    const source = transcript;
    if (
      !source?.hasEarlier ||
      source.loadingEarlier ||
      source.hydrating ||
      pagingViewport === viewport ||
      viewport.scrollTop >= 120
    ) {
      return;
    }
    pagingViewport = viewport;
    try {
      do {
        if (!(await source.earlier())) return;
        await tick();
        if (scroller !== viewport || transcript !== source) return;
        // A batch fully hidden by preferences may not trigger another resize.
      } while (source.hasEarlier && viewport.scrollHeight <= viewport.clientHeight);
    } finally {
      if (pagingViewport === viewport) pagingViewport = undefined;
    }
  }

  function onscroll(event: Event & { currentTarget: HTMLElement }) {
    const viewport = event.currentTarget;
    if (!transcript || mountedScroller !== viewport || mountedSource !== transcript) return;
    // Opening the phone/tablet drawer can reflow rows, but its inert canvas
    // is excluded from hit testing. Keep the last reading anchor while covered.
    if (viewport.closest("[inert]")) return;
    const distance = viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight;
    if (!jumping) pinned = distance < 48;
    transcript.scroll = readingPosition(viewport);
    void maybeEarlier(viewport);
  }

  $effect(() => {
    const source = transcript;
    const viewport = scroller;
    if (!viewport) return;
    if (mountedSource !== source) {
      for (const controller of inlineAborts.values()) controller.abort();
      inlineAborts.clear();
      inlineOpen = {};
    }
    mountedSource = source;
    mountedScroller = viewport;
    const position = source?.scroll ?? { top: 0, pinned: true };
    pinned = position.pinned;
    restorePosition(viewport, position);
  });

  const focusables = "a[href], button, input, select, summary, textarea, [tabindex]";
  $effect.pre(() => {
    // Bulk rows change on structural events, not when text is appended.
    void segments;
    const source = transcript;
    const viewport = scroller;
    if (!viewport || mountedSource !== source || mountedScroller !== viewport) return;

    untrack(() => {
      const position = pinned ? undefined : readingPosition(viewport);
      const doc = viewport.ownerDocument;
      const control = doc.activeElement;
      const row = control?.closest<HTMLElement>("[data-entry-id]");
      const id = row?.dataset.entryId;
      const index =
        control && row && viewport.contains(row)
          ? [...row.querySelectorAll(focusables)].indexOf(control)
          : -1;
      if (!position && index < 0) return;

      void tick().then(() => {
        if (transcript !== source || scroller !== viewport) return;
        if (position && !pinned) restorePosition(viewport, position);
        if (!id || index < 0 || doc.activeElement !== doc.body) return;
        const replacement = findRow(viewport, id)?.querySelectorAll<HTMLElement>(focusables)[index];
        if (
          replacement &&
          replacement.tagName === control?.tagName &&
          replacement.getAttribute("aria-label") === control.getAttribute("aria-label")
        ) {
          replacement.focus({ preventScroll: true });
        }
      });
    });
  });

  $effect(() => {
    void segments;
    void jumps;
    const viewport = scroller;
    if (!pinned || !viewport) return;
    void tick().then(() => {
      if (pinned && scroller === viewport) viewport.scrollTop = viewport.scrollHeight;
    });
  });

  $effect(() => {
    const viewport = scroller;
    const content = contentEl;
    if (!viewport || !content || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      if (scroller !== viewport) return;
      if (pinned) viewport.scrollTop = viewport.scrollHeight;
      // A short initial page may not be scrollable at all.
      if (viewport.scrollHeight <= viewport.clientHeight) void maybeEarlier(viewport);
    });
    observer.observe(content);
    observer.observe(viewport);
    return () => observer.disconnect();
  });

  function jumpToLatest() {
    pinned = true;
    scroller?.scrollTo({ top: scroller.scrollHeight, behavior: preferredScrollBehavior() });
  }
</script>

{#snippet activityRow(row: DisplayRow, groupWorkdir?: string)}
  {#if row.activity}
    <details class="activity group/disclosure">
      <summary
        data-activity-id={row.id}
        class="flex min-h-8 cursor-pointer list-none items-center gap-2 rounded-control text-small text-muted hover:text-ink focus-visible:bg-active focus-visible:text-ink pointer-coarse:min-h-11 max-sm:min-h-11"
      >
        <Icon name={preferences.tools === "compact" ? "terminal" : "search"} size={14} />
        <span>{activitySummary(row.activity)}</span>
        <span class="-rotate-90 transition-transform group-open/disclosure:rotate-0">
          <Icon name="chevron" size={14} />
        </span>
      </summary>
      {#each row.activity.members as member (member.id)}
        {@render transcriptRow(member, groupWorkdir)}
      {/each}
    </details>
  {:else}
    {@render transcriptRow(row, groupWorkdir)}
  {/if}
{/snippet}

{#snippet transcriptRow(row: (typeof rows)[number], groupWorkdir?: string)}
  {@const views = row.views?.map(currentEntry)}
  {@const thoughts = renderedThoughts(row.thoughts)}
  {@const entry =
    thoughts?.[0] ??
    (row.edits ? mergeEdits(row.edits.map(currentEntry)) : currentEntry(row.entry))}
  {@const editPaths = isEditEntry(entry) ? editEntryPaths(entry) : []}
  {@const openChanges =
    !!onchanges &&
    !entry.retainedFileChange &&
    isEditEntry(entry) &&
    (!hasSavedChange || (editPaths.length > 0 && hasSavedChange(editPaths)))}
  {@const details =
    !!onselect &&
    entry.kind !== "reasoning" &&
    (!!entry.content?.itemId || hasDetails(entry, owner))}
  {@const user = isUser(entry)}
  {@const latestDelivery = transcript?.latestDelivery}
  {@const delivery =
    user && row === lastRow
      ? latestDelivery &&
        entry.itemId &&
        (entry.itemId === latestDelivery.itemId || entry.itemId === latestDelivery.clientId)
        ? { state: latestDelivery.state, error: latestDelivery.error }
        : entry.seq === -1 && !entry.itemId
          ? { state: "sending" as const }
          : undefined
      : undefined}
  {@const response =
    !user && !entry.assignment ? responseText(entry.kind, entry.text, entry.values?.[0]?.body) : ""}
  {@const userText = user && entry.text?.trim() ? entry.text : ""}
  {@const stamp = row.at && preferences.timestamps !== "off"}
  {@const footer = !!response && !row.continues}
  {@const inspect = openChanges
    ? () => onchanges?.(editPaths)
    : details
      ? row.work
        ? () => openInlineOrDetails(row.id, entry)
        : () => onselect?.(entry)
      : undefined}
  {@const expanded = row.work ? inlineOpen[row.id] : undefined}
  {@const label = openChanges ? "View changes" : "Details"}
  <div
    {@attach row.work && inspect ? inspectRow : undefined}
    class:prompt={user}
    class:work={row.work}
    class:joined={row.joined}
    class:answer={!!response}
    class={[
      "relative transition-colors duration-300",
      flashedId === row.id && "rounded-control bg-active/60",
      user
        ? "flex flex-row-reverse items-center max-sm:flex-col max-sm:items-end"
        : row.work
          ? "grid grid-cols-[auto_minmax(0,1fr)_auto] items-start"
          : "grid grid-cols-[minmax(0,1fr)_auto] items-start",
    ]}
    class:deferred={!eager.has(row)}
    onfocusin={() => {
      if (entry.running && entry.kind === "tool") focusedLive = row.id;
    }}
    onfocusout={(event) => {
      if (
        focusedLive === row.id &&
        !event.currentTarget.contains(event.relatedTarget as Node | null)
      )
        focusedLive = undefined;
    }}
    data-entry={entry.seq}
    data-entry-id={row.id}
  >
    {#if row.work}
      <div class="marker" aria-hidden="true">
        <span class="size-1.5 rounded-full bg-control"></span>
      </div>
      {#if inspect}
        <button
          type="button"
          class="inspect pointer-events-none absolute inset-0 rounded-control"
          aria-label={label}
          onclick={inspect}
        ></button>
      {/if}
    {/if}
    <!-- Resuming an active turn restores its ID but not its live item IDs. -->
    <EntryView
      {entry}
      {delivery}
      activeTurn={!!entry.turnId && entry.turnId === transcript?.activeTurnId}
      expandThoughts={preferences.thoughts === "expanded"}
      {views}
      {thoughts}
      {owner}
      {groupWorkdir}
      {workspace}
      {onchanges}
      {hasSavedChange}
      ondetails={inspect}
      onjump={jumpToEntry}
    />
    {#if (!row.work && inspect) || response || userText || stamp}
      <div
        class={[
          "flex items-center gap-1",
          user && "max-sm:mt-0.5 max-sm:mr-0",
          user && (details || userText) && "mr-1",
          row.work && "self-center max-sm:col-[2/-1] max-sm:mt-0.5",
          footer
            ? ["col-span-full mt-1 flex-wrap", stamp ? "@min-[54rem]:-ml-2" : "-ml-2"]
            : response
              ? "ml-2 self-center has-[.text-negative]:col-span-full has-[.text-negative]:flex-wrap max-sm:col-span-full max-sm:mt-0.5 max-sm:ml-0 max-sm:flex-wrap"
              : !user &&
                !row.work && [
                  (details || openChanges) && "ml-1",
                  "max-sm:col-span-full max-sm:mt-0.5 max-sm:ml-0 max-sm:flex-wrap",
                ],
        ]}
      >
        {#if stamp}
          <time
            class={[
              "pointer-events-none text-tiny text-muted tabular-nums @min-[54rem]:absolute @min-[54rem]:top-1 @min-[54rem]:right-full @min-[54rem]:mr-4",
              preferences.timestamps === "hover" && "clock",
            ]}
            title="Time"
          >
            {row.at}
          </time>
        {/if}
        {#if response}<ResponseCopy text={response} variant="inline" />{/if}
        {#if userText}
          <ResponseCopy
            text={userText}
            variant="inline"
            label="Copy message"
            copied="Message copied."
          />
        {/if}
        {#if !row.work && inspect}
          <button
            type="button"
            class="{rowAction} text-muted"
            aria-label={label}
            title={label}
            onclick={inspect}
          >
            <Icon name={openChanges ? "diff" : user ? "attach" : "info"} size={15} />
          </button>
        {/if}
      </div>
    {/if}
    {#if expanded}
      <InlineDetails
        {entry}
        item={expanded.item}
        loading={expanded.loading}
        error={expanded.error}
        onopenpane={
          onselect
            ? () => {
                closeInline(row.id);
                onselect(entry);
              }
            : undefined
        }
      />
    {/if}
  </div>
{/snippet}

<div class="relative min-h-0 flex-1">
  {#key transcript}
    <div
      bind:this={scroller}
      {onscroll}
      class="@container h-full overflow-y-auto overscroll-contain"
    >
      <div
        bind:this={contentEl}
        class="mx-auto w-full max-w-column px-6 pt-[clamp(1.75rem,4.2vh,4rem)] pb-6 max-sm:px-4 max-sm:pt-5 max-sm:pb-4"
      >
        {#if transcript?.loadingEarlier}
          <span role="status" class="sr-only">Loading earlier turns</span>
        {/if}
        {#if segments.length}
          {#each segments as seg (segmentKey(seg))}
            {#if seg.kind === "group"}
              <section data-workdir-group={seg.workdir} class="my-2 first:mt-0">
                <div
                  data-workdir-heading={seg.workdir}
                  class="sticky top-0 z-10 bg-surface/95 py-1.5 backdrop-blur-sm"
                >
                  <div
                    class="flex min-w-0 items-baseline gap-1.5 border-b border-rule/80 pb-1 text-small"
                  >
                    <span class="shrink-0 text-muted">In</span>
                    <span class="min-w-0 font-mono text-ink"><Path path={seg.workdir} /></span>
                  </div>
                </div>
                {#each seg.rows as row (row.id)}
                  {@render activityRow(row, seg.workdir)}
                {/each}
              </section>
            {:else}
              {@render activityRow(seg.row)}
            {/if}
          {/each}
        {:else if transcript?.hydrating || transcript?.connection === "connecting"}
          <div class="mt-6 grid gap-3" role="status" aria-label="Loading thread">
            <Skeleton class="h-5 w-3/4 bg-active" />
            <Skeleton class="h-5 w-1/2 bg-active" />
            <Skeleton class="h-5 w-5/6 bg-active" />
          </div>
        {:else}
          <p class="{emptyBox} mt-6">{empty}</p>
        {/if}
      </div>
    </div>
  {/key}
  {#if onreference}
    <ReferenceSelection root={scroller} {onreference} />
  {/if}
  {#if !pinned}
    <button
      type="button"
      class="absolute bottom-4 left-1/2 flex h-8 -translate-x-1/2 items-center gap-1.5 rounded-full border border-border bg-surface/95 px-3.5 text-small font-medium text-ink shadow-float backdrop-blur-sm transition-colors hover:border-control hover:bg-raised max-sm:h-11"
      onclick={jumpToLatest}
    >
      <Icon name="down" size={14} /> Latest
    </button>
  {/if}
</div>

<style>
  .prompt:not(:first-child) {
    margin-top: 28px;
  }
  .prompt + .prompt {
    margin-top: 6px;
  }
  .prompt + :not(.prompt) {
    margin-top: 20px;
  }
  .prompt:has(+ .prompt) :global([data-slot="bubble-content"]) {
    border-bottom-right-radius: 6px;
  }
  .prompt + .prompt :global([data-slot="bubble-content"]) {
    border-top-right-radius: 6px;
  }

  .work:has(> .inspect) {
    cursor: pointer;
  }
  @media (hover: hover) and (pointer: fine) {
    .work:has(> .inspect):hover {
      background: var(--mk-hover);
      border-radius: var(--radius-control);
    }
  }
  .work {
    --center: 18px;
    --hit: 16px;
    /* Match the first line, independent of wrapping and the touch target. */
    --heading-height: calc(10px + var(--text-code--line-height));
    --glyph-center: calc(0.125rem + var(--heading-height) / 2);
  }
  @media (pointer: coarse), (width < 40rem) {
    .work {
      --center: 24px;
      --hit: 16px;
    }
  }
  .work:has(
    > :global(article:is([data-kind="reasoning"], [data-kind="hook"], [data-kind="compaction"]))
  ) {
    --heading-height: 26px;
  }
  .activity {
    padding-block: 0.125rem;
    padding-left: 22px;
  }
  .activity > .work {
    margin-left: -22px;
  }
  @media (pointer: coarse) {
    .work:has(> :global(article[data-kind="reasoning"] [data-slot="trace-collapsible-trigger"])) {
      --heading-height: 2.25rem;
    }
  }
  @media (pointer: coarse), (width < 40rem) {
    .work:has(> :global(article[data-kind="compaction"] :is(button, summary))) {
      --heading-height: 2.75rem;
    }
  }
  .marker {
    position: relative;
    display: flex;
    justify-content: center;
    align-items: center;
    align-self: stretch;
    margin-right: 6px;
    width: var(--hit);
    min-height: calc(2 * var(--center));
  }
  .marker > :first-child {
    position: absolute;
    top: var(--glyph-center);
    transform: translateY(-50%);
  }
  .work + .work.joined .marker::before,
  .work:has(+ .work.joined) .marker::after {
    content: "";
    position: absolute;
    width: 1px;
    background: var(--control);
    pointer-events: none;
  }
  .marker::before {
    top: 0;
    height: calc(var(--glyph-center) - 6px);
  }
  .marker::after {
    top: calc(var(--glyph-center) + 6px);
    bottom: 0;
  }
  :is(.work, .activity) + .answer {
    margin-top: 16px;
    border-top: 1px solid var(--rule);
    padding-top: 12px;
  }

  /* Hover clocks never allocate a grid track. On touch keep them visible with
     the controls; wide panes already have room outside the reading column. */
  @media (hover: hover) and (pointer: fine) {
    .clock {
      position: absolute;
      opacity: 0;
    }
    @container (width < 54rem) {
      .clock {
        right: 0;
        bottom: 100%;
        background: var(--surface);
        z-index: 1;
      }
    }
    [data-entry]:is(:hover, :focus-within) .clock {
      opacity: 1;
    }
  }

  /* Keep the sticky heading and the row controls outside containment. */
  .deferred > :global(article) {
    content-visibility: auto;
    contain-intrinsic-block-size: auto 4rem;
  }

  .deferred:focus-within > :global(article),
  .deferred:global([data-anchor-layout]) > :global(article) {
    content-visibility: visible;
  }
</style>
