<script lang="ts">
  import { setContext, tick, untrack } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import { hub, type UnreadPosition } from "./hub.svelte";
  import { preferredScrollBehavior } from "./diff";
  import FollowUps from "./FollowUps.svelte";
  import EntryView from "./EntryView.svelte";
  import InlineDetails from "./InlineDetails.svelte";
  import {
    fitsInlineDetails,
    mustOpenDetailsPane,
    runPreviews,
    type RunSource,
  } from "./inline-details";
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
  import ReferenceSelection, { type SelectionActions } from "./ReferenceSelection.svelte";
  import TranscriptScrubber from "./TranscriptScrubber.svelte";
  import {
    extractLandmarks,
    extractLandmarkSnippet,
    findActiveLandmarkIndexByProbe,
    type ScrubberLandmark,
  } from "./transcript-scrubber";
  import ResponseCopy from "./ResponseCopy.svelte";
  import type { Entry, ThreadItem } from "./protocol";
  import { errorText } from "./transport";
  import type { AcpStreamAdapter } from "./acp-stream.svelte";
  import type { Stream } from "./stream.svelte";
  import Icon from "./ui/Icon.svelte";
  import { Skeleton } from "./ui/skeleton";
  import { emptyBox, rowAction } from "./ui/styles";
  import { segmentWorkdirRows, workdirGroups } from "./workdir";
  import {
    VIRTUALIZE_THRESHOLD,
    buildWindowLayout,
    computeWindowRange,
    estimateAnchoredOffset,
    spacerHeights,
  } from "./transcript-window";

  import { inspectRow } from "./inspect-row";

  let {
    entries,
    followUp,
    transcript,
    owner = "/root",
    workspace,
    jumps = 0,
    empty = "No messages yet.",
    onselect,
    selectionActions,
    onchanges,
    hasSavedChange,
    onhiddenhooks,
  }: {
    entries: readonly Entry[];
    followUp?: {
      seq: number;
      edit: (query: string) => void;
      send: (query: string) => Promise<string | undefined>;
    };
    transcript?: Stream | AcpStreamAdapter;
    owner?: string;
    workspace?: string;
    jumps?: number;
    empty?: string;
    onselect?: (entry: Entry) => void;
    selectionActions?: SelectionActions;
    onchanges?: (paths: string[]) => void;
    hasSavedChange?: (paths: string[]) => boolean;
    onhiddenhooks?: (count: number) => void;
  } = $props();

  setContext<() => RunSource | undefined>(runPreviews, () =>
    transcript && "readContent" in transcript ? transcript : undefined,
  );

  let scroller = $state<HTMLElement>();
  let contentEl = $state<HTMLElement>();
  let pinned = $state(true);
  let mountedSource: Stream | AcpStreamAdapter | undefined;
  let mountedScroller: HTMLElement | undefined;
  let pagingViewport: HTMLElement | undefined;
  let lastScrollTop = 0;
  let lastMaxScroll = 0;

  function recordScrollMetrics(viewport: HTMLElement) {
    lastScrollTop = viewport.scrollTop;
    lastMaxScroll = Math.max(0, viewport.scrollHeight - viewport.clientHeight);
  }

  function pinToBottom(viewport: HTMLElement) {
    viewport.scrollTop = viewport.scrollHeight;
    recordScrollMetrics(viewport);
  }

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
  let scrubSeq = 0;
  let jumpGuardTimer: ReturnType<typeof setTimeout> | undefined;
  let jumpSettleFrame: number | undefined;
  let jumpCleanup: (() => void) | undefined;

  function cancelJump() {
    clearTimeout(jumpGuardTimer);
    jumpGuardTimer = undefined;
    if (jumpSettleFrame !== undefined) {
      cancelAnimationFrame(jumpSettleFrame);
      jumpSettleFrame = undefined;
    }
    jumpCleanup?.();
    jumpCleanup = undefined;
    jumping = false;
  }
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
      structural: Entry;
      views?: Entry[];
      thoughts?: Entry[];
      edits?: Entry[];
    }[] = [];
    for (const entry of entries) {
      if (entry.kind === "reasoning" && !hasReasoningContent(entry)) continue;
      // A code-mode edit appears once its receipt names the files, as in the terminal.
      const structural = structuralEntry(entry);
      if (entry.retainedFileChange && !structural.values?.length) continue;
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
      const lastStructural = last?.structural;
      if (
        preferences.tools === "auto" &&
        last &&
        lastStructural &&
        !last.thoughts &&
        !last.views &&
        last.entry.turnId === entry.turnId &&
        joinsEdit(lastStructural, structural) &&
        !lastStructural.values?.[0]?.approval &&
        !structural.values?.[0]?.approval
      ) {
        (last.edits ??= [last.entry]).push(entry);
        continue;
      }
      grouped.push({
        entry,
        structural,
        views: isView(entry) ? [entry] : undefined,
        thoughts: entry.kind === "reasoning" ? [entry] : undefined,
      });
    }
    let previousMinute: number | undefined;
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
      let observed = row.entry.observed;
      let thoughts = row.thoughts;
      if (thoughts && preferences.thoughts === "hidden") {
        thoughts = thoughts.filter((entry) => entry.running);
        const live = thoughts[0];
        if (!live) continue;
        observed = live.observed;
      }
      let at = "";
      if (observed) {
        const minute = Math.floor(observed / 60_000);
        if (minute !== previousMinute) at = date(observed).slice(11);
        previousMinute = minute;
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
        at,
        views: row.views,
        thoughts,
        edits: row.edits,
      });
    }
    return { rows: out, hiddenHooks };
  });
  const rows = $derived(filtered.rows);
  const lastRow = $derived(rows.at(-1));
  const landmarkEntries = $derived(
    transcript &&
      "allTranscriptEntries" in transcript &&
      transcript.allTranscriptEntries.length >= entries.length
      ? transcript.allTranscriptEntries
      : entries,
  );
  const landmarks = $derived(
    extractLandmarks(
      landmarkEntries.map((entry) => ({ id: rowIdentity(entry), entry: structuralEntry(entry) })),
      { lazySnippets: true },
    ),
  );
  const landmarkEntriesById = $derived(
    new Map(landmarkEntries.map((entry) => [rowIdentity(entry), entry])),
  );
  let activeLandmarkIndex = $state(0);
  const activeTime = $derived(landmarks[activeLandmarkIndex]?.at);
  const visibleClocks = new SvelteSet<HTMLElement>();

  function trackActiveClock(node: HTMLElement) {
    const observer = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) visibleClocks.add(node);
      else visibleClocks.delete(node);
    });
    observer.observe(node);
    return () => {
      observer.disconnect();
      observer.takeRecords();
      visibleClocks.delete(node);
    };
  }

  // Latest rows are already visible at the bottom on initial open.
  const eager = $derived(new Set(rows.slice(-12).map((row) => row.id)));
  $effect(() => {
    onhiddenhooks?.(filtered.hiddenHooks);
  });

  const segments = $derived.by(() => {
    const { grouped, directories } = groupTools(
      rows,
      workdirGroups(rows, workspace),
      preferences.tools,
      structuralEntry,
      focusedLive,
    );
    return segmentWorkdirRows(grouped, directories);
  });
  type DisplayRow = Extract<(typeof segments)[number], { kind: "row" }>["row"];
  const segmentKey = (segment: (typeof segments)[number]) =>
    segment.kind === "row"
      ? segment.row.id
      : `workdir:${JSON.stringify([segment.workdir, segment.rows[0].id])}`;

  let openActivities = $state<Record<string, boolean>>({});
  const rowNodes = new Map<string, HTMLElement>();
  const rowSeqNodes = new Map<number, HTMLElement>();
  const activityNodes = new Map<string, HTMLElement>();
  const segmentNodes = new Map<string, HTMLElement>();
  const heightsByTranscript = new WeakMap<object, Map<string, number>>();
  const fallbackHeights = new Map<string, number>();
  const currentHeights = () => {
    if (!transcript) return fallbackHeights;
    let map = heightsByTranscript.get(transcript);
    if (!map) {
      map = new Map<string, number>();
      heightsByTranscript.set(transcript, map);
    }
    return map;
  };
  let heightsVersion = $state(0);
  let heightsFlushFrame: number | undefined;
  let lastViewportWidthBucket = 0;
  let windowStart = $state(0);
  let windowEnd = $state(-1);
  let scrollMeasureFrame: number | undefined;

  const segmentKeys = $derived(segments.map(segmentKey));
  const segmentLookup = $derived.by(() => {
    const byId = new Map<string, number>();
    const bySeq = new Map<number, number>();
    for (let i = 0; i < segments.length; i++) {
      const seg = segments[i];
      const list = seg.kind === "row" ? [seg.row] : seg.rows;
      for (const row of list) {
        byId.set(row.id, i);
        if (row.entry.seq > 0) bySeq.set(row.entry.seq, i);
        if (row.activity) {
          for (const member of row.activity.members) {
            byId.set(member.id, i);
            if (member.entry.seq > 0) bySeq.set(member.entry.seq, i);
          }
        }
      }
    }
    return { byId, bySeq };
  });

  function estimateSegmentHeight(index: number): number {
    const seg = segments[index];
    if (!seg) return 96;
    if (seg.kind === "group") return 40 + seg.rows.length * 64;
    if (seg.row.activity) return 40;
    const len = seg.row.entry.text?.length ?? 0;
    return Math.min(480, Math.max(72, Math.ceil(len / 80) * 24 + 48));
  }

  const windowActive = $derived(
    typeof window !== "undefined" && segments.length > VIRTUALIZE_THRESHOLD,
  );
  const windowLayout = $derived.by(() => {
    void heightsVersion;
    return buildWindowLayout(segmentKeys, currentHeights(), estimateSegmentHeight);
  });
  const effectiveRange = $derived.by(() => {
    const n = segments.length;
    if (!windowActive || n === 0) return { start: 0, end: n - 1 };
    if (windowEnd < windowStart || windowStart >= n) {
      return computeWindowRange(
        windowLayout,
        scroller?.scrollTop ?? 0,
        scroller?.clientHeight ?? 900,
        { pinned },
      );
    }
    return { start: Math.max(0, windowStart), end: Math.min(n - 1, windowEnd) };
  });
  const visibleSegments = $derived(
    windowActive ? segments.slice(effectiveRange.start, effectiveRange.end + 1) : segments,
  );
  const spacers = $derived(
    windowActive ? spacerHeights(windowLayout, effectiveRange) : { top: 0, bottom: 0 },
  );

  let segObserver: ResizeObserver | undefined;
  const observedSegmentKeys = new WeakMap<Element, string>();

  function getSegmentObserver(): ResizeObserver | undefined {
    if (typeof ResizeObserver === "undefined") return undefined;
    if (!segObserver) {
      segObserver = new ResizeObserver((resized) => {
        const map = currentHeights();
        let dirty = false;
        for (const entry of resized) {
          const key = observedSegmentKeys.get(entry.target);
          if (!key) continue;
          // Spacers replace the gaps between messages as well as their boxes.
          const style = getComputedStyle(entry.target);
          const h =
            (entry.borderBoxSize?.[0]?.blockSize ?? entry.contentRect.height) +
            parseFloat(style.marginTop) +
            parseFloat(style.marginBottom);
          if (h > 0 && Math.abs((map.get(key) ?? 0) - h) >= 1) {
            map.set(key, h);
            dirty = true;
          }
        }
        if (dirty && heightsFlushFrame === undefined) {
          heightsFlushFrame = requestAnimationFrame(() => {
            heightsFlushFrame = undefined;
            heightsVersion += 1;
          });
        }
      });
    }
    return segObserver;
  }

  function observeSegment(key: string) {
    return (node: HTMLElement) => {
      segmentNodes.set(key, node);
      observedSegmentKeys.set(node, key);
      const observer = getSegmentObserver();
      observer?.observe(node);
      return () => {
        observer?.unobserve(node);
        observedSegmentKeys.delete(node);
        if (segmentNodes.get(key) === node) segmentNodes.delete(key);
      };
    };
  }

  function syncWindow(viewport: HTMLElement, focusIndex?: number) {
    if (!windowActive) return;
    const next = computeWindowRange(windowLayout, viewport.scrollTop, viewport.clientHeight, {
      pinned: focusIndex === undefined ? pinned : false,
      focusIndex,
    });
    if (next.start === effectiveRange.start && next.end === effectiveRange.end) return;

    // Pre-paint anchor compensation for browsers without CSS overflow-anchor (Safari).
    let anchorNode: HTMLElement | undefined;
    let anchorBeforeTop = 0;
    if (!pinned && focusIndex === undefined && next.start !== effectiveRange.start) {
      const overlapStart = Math.max(effectiveRange.start, next.start);
      const overlapEnd = Math.min(effectiveRange.end, next.end);
      for (let i = overlapStart; i <= overlapEnd; i++) {
        const node = segmentNodes.get(segmentKeys[i]);
        if (node?.isConnected) {
          anchorNode = node;
          anchorBeforeTop = node.getBoundingClientRect().top;
          break;
        }
      }
    }

    windowStart = next.start;
    windowEnd = next.end;

    if (anchorNode) {
      const node = anchorNode;
      void tick().then(() => {
        if (scroller !== viewport || !node.isConnected) return;
        const delta = node.getBoundingClientRect().top - anchorBeforeTop;
        if (Math.abs(delta) >= 0.5) viewport.scrollTop += delta;
      });
    }
  }

  async function ensureSegmentMounted(index: number): Promise<void> {
    const viewport = scroller;
    if (!viewport || !windowActive || index < 0 || index >= segments.length) return;
    if (index >= effectiveRange.start && index <= effectiveRange.end) return;
    const next = computeWindowRange(
      windowLayout,
      windowLayout.offsets[index],
      viewport.clientHeight,
      { focusIndex: index },
    );
    windowStart = next.start;
    windowEnd = next.end;
    await tick();
  }

  function trackRow(node: HTMLElement) {
    const id = node.dataset.entryId;
    const seq = Number(node.dataset.entry);
    if (id) rowNodes.set(id, node);
    if (!Number.isNaN(seq)) rowSeqNodes.set(seq, node);
    return () => {
      if (id && rowNodes.get(id) === node) rowNodes.delete(id);
      if (!Number.isNaN(seq) && rowSeqNodes.get(seq) === node) rowSeqNodes.delete(seq);
    };
  }

  function trackActivity(node: HTMLElement) {
    const id = node.dataset.activityId;
    if (id) activityNodes.set(id, node);
    return () => {
      if (id && activityNodes.get(id) === node) activityNodes.delete(id);
    };
  }

  function currentEntry(entry: Entry): Entry {
    return transcript?.entry(entry.seq) ?? entry;
  }

  function structuralEntry(entry: Entry): Entry {
    if (transcript && "structuralEntry" in transcript && transcript.structuralEntry) {
      return transcript.structuralEntry(entry);
    }
    return transcript?.entry(entry.seq) ?? entry;
  }

  function hasReasoningContent(entry: Entry): boolean {
    if (transcript && "hasReasoningContent" in transcript && transcript.hasReasoningContent) {
      return transcript.hasReasoningContent(entry);
    }
    return !!(transcript?.entry(entry.seq) ?? entry).values?.length;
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
    const row = rowNodes.get(id);
    if (row && viewport.contains(row)) {
      return row.closest<HTMLElement>("details.activity:not([open])") ?? row;
    }
    const activity = activityNodes.get(id);
    if (activity && viewport.contains(activity)) return activity;
    return undefined;
  }

  function findCollapsedActivity(id: string, seq: number): string | undefined {
    for (const segment of segments) {
      const list = segment.kind === "row" ? [segment.row] : segment.rows;
      for (const row of list) {
        if (!row.activity || openActivities[row.id]) continue;
        if (
          row.activity.members.some(
            (member) => member.id === id || (seq > 0 && member.entry.seq === seq),
          )
        ) {
          return row.id;
        }
      }
    }
    return undefined;
  }

  function findSegmentIndex(id: string, seq: number): number | undefined {
    return segmentLookup.byId.get(id) ?? (seq > 0 ? segmentLookup.bySeq.get(seq) : undefined);
  }

  function findJumpTarget(
    viewport: HTMLElement,
    target: JumpTarget,
  ): { id: string; row?: HTMLElement; activityId?: string } {
    const id = target.id ?? JSON.stringify([target.turnId, target.itemId ?? target.seq]);
    const byId = rowNodes.get(id);
    if (byId && viewport.contains(byId)) return { id, row: byId };
    if (target.seq > 0) {
      const bySeq = rowSeqNodes.get(target.seq);
      if (bySeq && viewport.contains(bySeq)) return { id: bySeq.dataset.entryId ?? id, row: bySeq };
    }
    const activityId = findCollapsedActivity(id, target.seq);
    if (activityId) return { id, activityId };
    return { id };
  }

  const LANDMARK_TOP_OFFSET = 24;

  type JumpTarget = {
    id?: string;
    turnId?: string;
    itemId?: string;
    seq: number;
    align?: "start" | "center";
  };

  async function jumpToEntry(request: JumpTarget | { unread: UnreadPosition }) {
    const viewport = scroller;
    const source = transcript;
    if (!viewport) return;
    const token = ++scrubSeq;
    cancelJump();
    const unread = "unread" in request;
    // Stop tail-follow before paging or mounting the target. Otherwise
    // the pinned window effect immediately evicts the requested segment.
    pinned = false;
    jumping = true;
    let target: JumpTarget;
    let found: ReturnType<typeof findJumpTarget>;
    let segIdx: number | undefined;
    for (let pages = 0; ; pages++) {
      // Prepending a page renumbers entries. Resolve against the new projection.
      const entry = unread ? source?.unreadEntry(request.unread) : undefined;
      const candidate = unread ? entry && { id: rowIdentity(entry), seq: entry.seq } : request;
      if (candidate) {
        target = candidate;
        found = findJumpTarget(viewport, target);
        if (found.row || found.activityId) break;
        segIdx = findSegmentIndex(found.id, target.seq);
        if (segIdx !== undefined) break;
      }
      const loaded = pages < 20 && source?.hasEarlier && (await source.earlier());
      await tick();
      if (scroller !== viewport || transcript !== source || scrubSeq !== token) return;
      if (!loaded) {
        jumping = false;
        if (unread) {
          pinned = true;
          if (windowActive) syncWindow(viewport);
          pinToBottom(viewport);
          if (source) source.scroll = { top: viewport.scrollTop, pinned: true };
        }
        return;
      }
    }
    if (!found.row && !found.activityId && windowActive && segIdx !== undefined) {
      await ensureSegmentMounted(segIdx);
      if (scroller !== viewport || transcript !== source || scrubSeq !== token) return;
      found = findJumpTarget(viewport, target);
    }
    if (!found.row && found.activityId) {
      const actIdx = segmentLookup.byId.get(found.activityId);
      if (actIdx !== undefined) {
        await ensureSegmentMounted(actIdx);
        if (scroller !== viewport || transcript !== source || scrubSeq !== token) return;
      }
      openActivities = { ...openActivities, [found.activityId]: true };
      await tick();
      if (scroller !== viewport || transcript !== source || scrubSeq !== token) return;
      found = findJumpTarget(viewport, target);
    }
    const row = found.row;
    if (!row) {
      jumping = false;
      if (unread) {
        pinned = true;
        if (windowActive) syncWindow(viewport);
        pinToBottom(viewport);
        if (source) source.scroll = { top: viewport.scrollTop, pinned: true };
      }
      return;
    }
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
    const align = unread ? "unread" : (request.align ?? "center");
    const offset = () => {
      if (align === "unread") return 0;
      if (align === "start") return LANDMARK_TOP_OFFSET;
      return Math.max(LANDMARK_TOP_OFFSET, (viewport.clientHeight - row.offsetHeight) / 2);
    };
    const computeTop = () => {
      const viewRect = viewport.getBoundingClientRect();
      const rowRect = row.getBoundingClientRect();
      return Math.max(0, viewport.scrollTop + rowRect.top - viewRect.top - offset());
    };
    const targetTop = computeTop();
    const rowId = row.dataset.entryId ?? found.id;
    if (source) {
      source.scroll = {
        top: targetTop,
        pinned: false,
        anchor: { id: rowId, offset: offset() },
      };
    }
    const behavior = unread ? "instant" : preferredScrollBehavior();
    const needsScroll = Math.abs(viewport.scrollTop - targetTop) >= 1;
    if (needsScroll) {
      viewport.scrollTo({ top: targetTop, behavior });
    }
    const onUserScroll = () => {
      cancelJump();
    };
    const settle = () => {
      viewport.removeEventListener("wheel", onUserScroll);
      viewport.removeEventListener("touchstart", onUserScroll);
      viewport.removeEventListener("pointerdown", onUserScroll);
      if (scroller === viewport && row.isConnected) {
        // Deferred rows can shift the target as they expand above it.
        const nextTop = computeTop();
        if (Math.abs(viewport.scrollTop - nextTop) >= 1) {
          viewport.scrollTop = nextTop;
        }
        if (source) source.scroll = readingPosition(viewport);
      }
      jumpSettleFrame = requestAnimationFrame(() => {
        jumpSettleFrame = undefined;
        jumpCleanup = undefined;
        if ((unread || align === "start") && row.isConnected && scroller === viewport) {
          // Measure again after deferred rows above the target have expanded.
          const nextTop = computeTop();
          if (Math.abs(viewport.scrollTop - nextTop) >= 1) {
            viewport.scrollTop = nextTop;
          }
          if (source) source.scroll = readingPosition(viewport);
        }
        jumping = false;
        row.removeAttribute("data-anchor-layout");
        recordScrollMetrics(viewport);
        if (scroller === viewport && transcript === source) {
          if (unread && viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight <= 1) {
            pinned = true;
            if (source) source.scroll = { top: viewport.scrollTop, pinned: true };
          }
          syncWindow(viewport);
          if (!pinned) syncActiveLandmark(viewport);
        }
      });
    };
    const onScrollEnd = () => {
      clearTimeout(jumpGuardTimer);
      jumpGuardTimer = undefined;
      settle();
    };
    jumpCleanup = () => {
      viewport.removeEventListener("scrollend", onScrollEnd);
      viewport.removeEventListener("wheel", onUserScroll);
      viewport.removeEventListener("touchstart", onUserScroll);
      viewport.removeEventListener("pointerdown", onUserScroll);
      row.removeAttribute("data-anchor-layout");
    };
    if (unread || behavior === "instant" || !needsScroll) {
      jumpSettleFrame = requestAnimationFrame(settle);
    } else {
      viewport.addEventListener("wheel", onUserScroll, { passive: true, once: true });
      viewport.addEventListener("touchstart", onUserScroll, { passive: true, once: true });
      viewport.addEventListener("pointerdown", onUserScroll, { passive: true, once: true });
      viewport.addEventListener("scrollend", onScrollEnd, { once: true });
      jumpGuardTimer = setTimeout(() => {
        viewport.removeEventListener("scrollend", onScrollEnd);
        settle();
      }, 700);
    }
    flashedId = rowId;
    clearTimeout(flashTimer);
    flashTimer = setTimeout(() => {
      flashedId = undefined;
    }, 1100);
  }

  function restorePosition(viewport: HTMLElement, position: ReadingPosition) {
    if (position.pinned) {
      if (windowActive) {
        const next = computeWindowRange(windowLayout, 0, viewport.clientHeight, { pinned: true });
        windowStart = next.start;
        windowEnd = next.end;
        pinToBottom(viewport);
        void tick().then(() => {
          if (pinned && scroller === viewport) pinToBottom(viewport);
        });
        return;
      }
      pinToBottom(viewport);
      return;
    }
    const anchor = position.anchor;
    const row = anchor && findRow(viewport, anchor.id);
    if (!row && anchor && windowActive) {
      const segIdx = segmentLookup.byId.get(anchor.id);
      if (segIdx !== undefined && (segIdx < effectiveRange.start || segIdx > effectiveRange.end)) {
        const next = computeWindowRange(
          windowLayout,
          windowLayout.offsets[segIdx],
          viewport.clientHeight,
          { focusIndex: segIdx },
        );
        windowStart = next.start;
        windowEnd = next.end;
        void tick().then(() => {
          if (scroller === viewport) restorePosition(viewport, position);
        });
        return;
      }
    }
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
    recordScrollMetrics(viewport);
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

  function cancelScrollMeasure() {
    if (scrollMeasureFrame !== undefined) {
      cancelAnimationFrame(scrollMeasureFrame);
      scrollMeasureFrame = undefined;
    }
  }

  function onscroll(event: Event & { currentTarget: HTMLElement }) {
    const viewport = event.currentTarget;
    const source = transcript;
    if (!source || mountedScroller !== viewport || mountedSource !== source) return;
    // Opening the phone/tablet drawer can reflow rows, but its inert canvas
    // is excluded from hit testing. Keep the last reading anchor while covered.
    if (viewport.closest("[inert]")) return;
    const maxScroll = Math.max(0, viewport.scrollHeight - viewport.clientHeight);
    const distance = maxScroll - viewport.scrollTop;
    if (!jumping) {
      if (pinned) {
        // A slow swipe starts inside the old follow threshold. Detach as soon
        // as the reader moves scrollTop upward, while ignoring layout growth
        // (hydration, deferred rows, window measurement) that grows maxScroll
        // without the reader scrolling up.
        if (distance > 1 && viewport.scrollTop < lastScrollTop - 0.5) {
          pinned = false;
        } else if (distance > 1 && maxScroll > lastMaxScroll) {
          pinToBottom(viewport);
        }
      } else if (distance <= 1) {
        pinned = true;
      }
    }
    recordScrollMetrics(viewport);
    if (pinned) {
      cancelScrollMeasure();
      source.scroll = { top: viewport.scrollTop, pinned: true };
      if (landmarks.length) activeLandmarkIndex = landmarks.length - 1;
    } else {
      source.scroll = {
        top: viewport.scrollTop,
        pinned: false,
        anchor: source.scroll?.anchor,
      };
      if (scrollMeasureFrame === undefined) {
        scrollMeasureFrame = requestAnimationFrame(() => {
          scrollMeasureFrame = undefined;
          if (
            mountedScroller === viewport &&
            mountedSource === source &&
            !viewport.closest("[inert]")
          ) {
            if (!jumping) syncWindow(viewport);
            if (!pinned) {
              source.scroll = readingPosition(viewport);
              if (!jumping) syncActiveLandmark(viewport);
            }
          }
        });
      }
    }
    void maybeEarlier(viewport);
  }

  $effect(() => {
    const source = transcript;
    const viewport = scroller;
    if (!viewport) return;
    cancelScrollMeasure();
    cancelJump();
    if (mountedSource !== source) {
      for (const controller of inlineAborts.values()) controller.abort();
      inlineAborts.clear();
      inlineOpen = {};
      openActivities = {};
      windowStart = 0;
      windowEnd = -1;
    }
    mountedSource = source;
    mountedScroller = viewport;
    const position = source?.scroll ?? { top: 0, pinned: true };
    pinned = position.pinned;
    untrack(() => restorePosition(viewport, position));
    return () => {
      cancelScrollMeasure();
      cancelJump();
    };
  });

  $effect(() => {
    const request = hub.unreadJump;
    const source = transcript;
    if (
      !request ||
      !source ||
      !scroller ||
      source.machine?.id !== request.machineId ||
      ("stateId" in source ? source.stateId : source.threadId) !== request.threadId ||
      source.hydrating ||
      source.loadingEarlier ||
      !source.session
    )
      return;
    hub.unreadJump = undefined;
    untrack(() => void jumpToEntry({ unread: request.position }));
  });

  const focusables = "a[href], button, input, select, summary, textarea, [tabindex]";
  $effect.pre(() => {
    // Bulk rows change on structural events, not when text is appended.
    void segments;
    const source = transcript;
    const viewport = scroller;
    if (!viewport || mountedSource !== source || mountedScroller !== viewport) return;

    untrack(() => {
      const position = pinned || jumping ? undefined : readingPosition(viewport);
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
        if (position && !pinned && !jumping) restorePosition(viewport, position);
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
    if (windowActive) syncWindow(viewport);
    void tick().then(() => {
      if (pinned && scroller === viewport) pinToBottom(viewport);
    });
  });

  $effect(() => {
    const viewport = scroller;
    const content = contentEl;
    if (!viewport || !content || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      if (scroller !== viewport) return;
      const bucket = Math.round(viewport.clientWidth / 16);
      if (lastViewportWidthBucket && bucket !== lastViewportWidthBucket) {
        currentHeights().clear();
        heightsVersion += 1;
      }
      lastViewportWidthBucket = bucket;
      if (pinned && viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight > 1) {
        pinToBottom(viewport);
      }
      // A short initial page may not be scrollable at all.
      if (viewport.scrollHeight <= viewport.clientHeight) void maybeEarlier(viewport);
    });
    observer.observe(content);
    observer.observe(viewport);
    return () => {
      observer.disconnect();
      if (heightsFlushFrame !== undefined) {
        cancelAnimationFrame(heightsFlushFrame);
        heightsFlushFrame = undefined;
      }
      segObserver?.disconnect();
      segObserver = undefined;
    };
  });

  function syncActiveLandmark(viewport: HTMLElement) {
    if (landmarks.length < 2) {
      activeLandmarkIndex = 0;
      return;
    }
    if (jumping) return;
    if (pinned) {
      activeLandmarkIndex = landmarks.length - 1;
      return;
    }
    // Scrubber is hidden on narrow viewports (max-sm); skip DOM measurement there.
    if (typeof window !== "undefined" && window.innerWidth < 640) return;
    const viewRect = viewport.getBoundingClientRect();
    const anchorOffset = viewport.scrollTop + viewport.clientHeight * 0.28;
    let mountedStartTop = spacers.top;
    let mountedEndBottom =
      windowLayout.offsets[effectiveRange.end] !== undefined
        ? windowLayout.offsets[effectiveRange.end] + windowLayout.heights[effectiveRange.end]
        : 0;
    if (windowActive && effectiveRange.end >= effectiveRange.start) {
      const firstNode = segmentNodes.get(segmentKeys[effectiveRange.start]);
      if (firstNode && viewport.contains(firstNode)) {
        mountedStartTop = viewport.scrollTop + firstNode.getBoundingClientRect().top - viewRect.top;
      }
      const lastNode = segmentNodes.get(segmentKeys[effectiveRange.end]);
      if (lastNode && viewport.contains(lastNode)) {
        mountedEndBottom =
          viewport.scrollTop + lastNode.getBoundingClientRect().bottom - viewRect.top;
      }
    }
    activeLandmarkIndex = findActiveLandmarkIndexByProbe(
      landmarks.length,
      (index) => {
        const landmark = landmarks[index];
        const node = rowNodes.get(landmark.id) ?? rowSeqNodes.get(landmark.seq);
        if (node && viewport.contains(node)) {
          return viewport.scrollTop + node.getBoundingClientRect().top - viewRect.top;
        }
        if (windowActive) {
          const segIdx = findSegmentIndex(landmark.id, landmark.seq);
          if (segIdx !== undefined) {
            return estimateAnchoredOffset(
              windowLayout,
              effectiveRange,
              segIdx,
              mountedStartTop,
              mountedEndBottom,
            );
          }
        }
        return undefined;
      },
      anchorOffset,
    );
  }

  function resolveLandmarkSnippet(landmark: ScrubberLandmark): string {
    const entry = landmarkEntriesById.get(landmark.id);
    if (!entry) return landmark.snippet;
    return extractLandmarkSnippet(currentEntry(entry));
  }

  function selectLandmark(
    landmark: ScrubberLandmark,
    index: number,
    options: { instant?: boolean },
  ) {
    activeLandmarkIndex = index;
    if (options.instant) {
      const viewport = scroller;
      if (!viewport) return;
      const token = ++scrubSeq;
      cancelJump();
      const node = rowNodes.get(landmark.id) ?? rowSeqNodes.get(landmark.seq);
      if (node && viewport.contains(node)) {
        pinned = false;
        const viewRect = viewport.getBoundingClientRect();
        const rowRect = node.getBoundingClientRect();
        const targetTop = Math.max(
          0,
          viewport.scrollTop + rowRect.top - viewRect.top - LANDMARK_TOP_OFFSET,
        );
        viewport.scrollTop = targetTop;
        if (transcript) transcript.scroll = readingPosition(viewport);
        return;
      }
      if (windowActive) {
        const segIdx = findSegmentIndex(landmark.id, landmark.seq);
        if (segIdx !== undefined) {
          pinned = false;
          jumping = true;
          syncWindow(viewport, segIdx);
          viewport.scrollTop = Math.max(0, windowLayout.offsets[segIdx] - LANDMARK_TOP_OFFSET);
          void tick().then(() => {
            if (scrubSeq !== token || scroller !== viewport) return;
            const mounted = rowNodes.get(landmark.id) ?? rowSeqNodes.get(landmark.seq);
            if (mounted && viewport.contains(mounted)) {
              const viewRect = viewport.getBoundingClientRect();
              const rowRect = mounted.getBoundingClientRect();
              viewport.scrollTop = Math.max(
                0,
                viewport.scrollTop + rowRect.top - viewRect.top - LANDMARK_TOP_OFFSET,
              );
            }
            if (transcript) transcript.scroll = readingPosition(viewport);
            jumpSettleFrame = requestAnimationFrame(() => {
              jumpSettleFrame = undefined;
              jumping = false;
            });
          });
        }
      }
      return;
    }
    void jumpToEntry({
      id: landmark.id,
      turnId: landmark.turnId,
      itemId: landmark.itemId,
      seq: landmark.seq,
      align: "start",
    });
  }

  $effect(() => {
    const count = landmarks.length;
    if (count === 0) {
      activeLandmarkIndex = 0;
    } else if (pinned) {
      activeLandmarkIndex = count - 1;
    } else if (activeLandmarkIndex >= count) {
      activeLandmarkIndex = count - 1;
    }
  });

  function jumpToLatest(options?: { instant?: boolean }) {
    scrubSeq += 1;
    cancelJump();
    pinned = true;
    const viewport = scroller;
    if (!viewport) return;
    const scrollBottom = () => {
      if (!pinned || scroller !== viewport) return;
      if (options?.instant) {
        pinToBottom(viewport);
      } else {
        recordScrollMetrics(viewport);
        viewport.scrollTo({ top: viewport.scrollHeight, behavior: preferredScrollBehavior() });
      }
    };
    if (windowActive) {
      syncWindow(viewport);
      void tick().then(scrollBottom);
      return;
    }
    scrollBottom();
  }
</script>

{#snippet activityRow(row: DisplayRow, groupWorkdir?: string, segKey?: string)}
  {#if row.activity}
    <details
      {@attach segKey ? observeSegment(segKey) : undefined}
      class="activity group/disclosure"
      open={!!openActivities[row.id]}
      ontoggle={(event) => {
        const open = event.currentTarget.open;
        if (!!openActivities[row.id] !== open) openActivities[row.id] = open;
      }}
    >
      <summary
        {@attach trackActivity}
        data-activity-id={row.id}
        class="flex min-h-8 cursor-pointer list-none items-center gap-2 rounded-control text-small text-muted outline-none hover:text-ink focus-visible:bg-active focus-visible:text-ink pointer-coarse:min-h-11 max-sm:min-h-11"
      >
        <Icon name={preferences.tools === "compact" ? "terminal" : "search"} size={14} />
        <span>{activitySummary(row.activity)}</span>
        <span class="-rotate-90 transition-transform group-open/disclosure:rotate-0">
          <Icon name="chevron" size={14} />
        </span>
      </summary>
      {#if openActivities[row.id]}
        {#each row.activity.members as member (member.id)}
          {@render transcriptRow(member, groupWorkdir)}
        {/each}
      {/if}
    </details>
  {:else}
    {@render transcriptRow(row, groupWorkdir, segKey)}
  {/if}
{/snippet}

{#snippet transcriptRow(row: (typeof rows)[number], groupWorkdir?: string, segKey?: string)}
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
  {@const inlineResponseCopy =
    !!response &&
    !entry.traffic &&
    (entry.kind === "text" || entry.kind === "final" || entry.kind === "assistant")}
  {@const rowResponse = inlineResponseCopy ? "" : response}
  {@const userText = user && entry.text?.trim() ? entry.text : ""}
  {@const stamp = row.at && preferences.timestamps !== "off"}
  {@const footer = !!rowResponse && !row.continues}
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
    {@attach trackRow}
    {@attach segKey ? observeSegment(segKey) : undefined}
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
    class:deferred={!eager.has(row.id)}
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
          class="inspect pointer-events-none absolute inset-0 rounded-control outline-none"
          aria-label={label}
          onclick={inspect}
        ></button>
      {/if}
    {/if}
    <!-- A resumed active turn may not identify every unfinished item. -->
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
      responseCopy={inlineResponseCopy ? response : undefined}
      ondetails={inspect}
      onjump={jumpToEntry}
    />
    {#if entry.followUps && followUp?.seq === entry.seq}
      {#key entry.followUps}
        <FollowUps group={entry.followUps} onsend={followUp.send} onedit={followUp.edit} />
      {/key}
    {/if}
    {#if (!row.work && inspect) || rowResponse || userText || stamp}
      <div
        class={[
          "flex items-center gap-1",
          user && "max-sm:mt-0.5 max-sm:mr-0",
          user && (details || userText) && "mr-1",
          row.work && "self-center max-sm:col-[2/-1] max-sm:mt-0.5",
          footer
            ? ["col-span-full mt-1 flex-wrap", stamp ? "@min-[54rem]:-ml-2" : "-ml-2"]
            : rowResponse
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
            {@attach row.at === activeTime && preferences.timestamps === "auto"
              ? trackActiveClock
              : undefined}
            class={[
              "pointer-events-none text-tiny text-muted tabular-nums @min-[54rem]:absolute @min-[54rem]:top-1 @min-[54rem]:right-full @min-[54rem]:mr-4",
              preferences.timestamps === "hover" && "clock",
            ]}
            title="Time"
          >
            {row.at}
          </time>
        {/if}
        {#if rowResponse}<ResponseCopy text={rowResponse} variant="inline" />{/if}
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
        onopenpane={onselect
          ? () => {
              closeInline(row.id);
              onselect(entry);
            }
          : undefined}
      />
    {/if}
  </div>
{/snippet}

<div class="thread-content relative min-h-0 flex-1">
  {#key transcript}
    <div
      bind:this={scroller}
      {onscroll}
      class="transcript-scroller @container h-full overflow-x-hidden overflow-y-auto overscroll-contain"
    >
      <div
        bind:this={contentEl}
        class="thread-column pt-[clamp(1.75rem,4.2vh,4rem)] pb-6 max-sm:pt-5 max-sm:pb-4"
      >
        {#if transcript?.loadingEarlier}
          <span role="status" class="sr-only">Loading earlier turns</span>
        {/if}
        {#if segments.length}
          {#if spacers.top > 0}
            <div class="virtual-spacer" aria-hidden="true" style:height={`${spacers.top}px`}></div>
          {/if}
          {#each visibleSegments as seg (segmentKey(seg))}
            {@const key = segmentKey(seg)}
            {#if seg.kind === "group"}
              <section
                {@attach observeSegment(key)}
                data-workdir-group={seg.workdir}
                class="my-2 first:mt-0"
              >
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
              {@render activityRow(seg.row, undefined, key)}
            {/if}
          {/each}
          {#if spacers.bottom > 0}
            <div
              class="virtual-spacer"
              aria-hidden="true"
              style:height={`${spacers.bottom}px`}
            ></div>
          {/if}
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
  {#if selectionActions}
    <ReferenceSelection root={scroller} actions={selectionActions} />
  {/if}
  {#if landmarks.length >= 2}
    <TranscriptScrubber
      {landmarks}
      activeIndex={activeLandmarkIndex}
      activeTimeVisible={visibleClocks.size > 0}
      {pinned}
      resolveSnippet={resolveLandmarkSnippet}
      onselect={selectLandmark}
      onlatest={jumpToLatest}
    />
  {/if}
  {#if !pinned}
    <button
      type="button"
      class="absolute bottom-4 left-1/2 flex h-8 -translate-x-1/2 items-center gap-1.5 rounded-full border border-border bg-surface/95 px-3.5 text-small font-medium text-ink backdrop-blur-sm transition-colors hover:border-control hover:bg-raised max-sm:h-11"
      onclick={() => jumpToLatest()}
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
  .work:has(> .inspect:focus-visible) {
    background: var(--active);
    border-radius: var(--radius-control);
  }
  @media (hover: hover) and (pointer: fine) {
    .work:has(> .inspect):hover:not(:has(:global([data-captured-edit]:hover))) {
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
  /* On touch, measure the mounted window once. Expanding placeholders
     above the reader mid-swipe shifts the entire visible transcript. */
  @media (min-width: 900px) and (pointer: fine) {
    .deferred > :global(article) {
      content-visibility: auto;
      contain-intrinsic-block-size: auto 4rem;
    }
  }

  .deferred:focus-within > :global(article),
  .deferred:global([data-anchor-layout]) > :global(article) {
    content-visibility: visible;
  }

  .transcript-scroller {
    overflow-anchor: auto;
  }

  .virtual-spacer {
    overflow-anchor: none;
    contain: strict;
    pointer-events: none;
  }
</style>
