import { expect, test } from "bun:test";
import { renderModules } from "../../test/render.mjs";
import {
  matchesWorkspace,
  parseWorktree,
  projectLabels,
  updateAge,
  workspaceGroups,
} from "./listings.ts";

const { load, render } = await renderModules();
globalThis.location ??= new URL("http://localhost/");
globalThis.addEventListener ??= () => {};
const { default: ThreadCard } = await load("$lib/ThreadCard.svelte");
const now = Date.UTC(2026, 11, 15, 4);

test("project labels expose colliding paths but not unnecessary parent directories", () => {
  const paths = ["/src/studio", "/fork/studio", "/project/atlas-api"];
  expect([
    ...projectLabels(
      paths.map((workspace) => ({ workspace, machine: "local" })),
      "workspace",
    ).values(),
  ]).toEqual(["/src/studio", "/fork/studio", "atlas-api"]);
});

test("workspace labels identify different machines, including worktree-only roots", () => {
  const rows = [
    { workspace: "/linux/studio/.worktrees/review", machine: "arch-dev" },
    { workspace: "/mac/studio", machine: "mac-mini" },
    { workspace: "/linux/studio", machine: "arch-dev" },
    { workspace: "/shared/api", machine: "arch-dev" },
    { workspace: "/shared/api", machine: "mac-mini" },
  ];
  expect(Object.fromEntries(projectLabels(rows, "workspace"))).toEqual({
    "/linux/studio": "studio · arch-dev",
    "/mac/studio": "studio · mac-mini",
    "/shared/api": "api",
  });
  expect(projectLabels(rows, "thread").get("/mac/studio")).toBe("studio");
  expect(projectLabels(rows, "thread").get("/linux/studio/.worktrees/review")).toBe("studio");
  expect(projectLabels(rows, "thread").get("/linux/studio")).toBe("studio");
  const mixed = projectLabels(
    [...rows, { workspace: "/drive/studio", machine: "mac-mini" }],
    "workspace",
  );
  expect(mixed.get("/mac/studio")).toBe("mac/studio · mac-mini");
  expect(mixed.get("/drive/studio")).toBe("drive/studio · mac-mini");
});

test("recency shows elapsed time in a single unit, including clock skew", () => {
  expect(
    [-2, 0, 1, 59, 60, 1439, 1440].map((minutes) => updateAge(now - minutes * 60_000, now)),
  ).toEqual(["now", "now", "1m", "59m", "1h", "23h", "1d"]);
});

test("thread cards keep one current destination, full identity and activity on inspection", () => {
  const thread = {
    id: "id",
    title: "Recover offline sessions",
    workspace: "/long/studio",
    updated: now - 60_000,
    status: { running: true, text: "Waiting for approval" },
    waiting: 1,
  };
  const props = {
    thread,
    project: "studio",
    machine: "Studio",
    current: true,
    href: "#thread=id",
    now,
    onnavigate() {},
  };
  const html = render(ThreadCard, { props }).body;
  expect(html.match(/<a\b/g)).toHaveLength(1);
  expect(html).toContain('aria-current="page"');
  expect(html).toContain('href="#thread=id"');
  expect(html).toContain("/long/studio");
  expect(html).toContain("Updated ");
  expect(html).toContain("Waiting for approval");
  expect(html).toContain("1m");
  const offline = render(ThreadCard, {
    props: {
      ...props,
      thread: { id: "other", title: "Offline thread", status: {}, started: now },
      href: undefined,
      project: undefined,
    },
  }).body;
  expect(offline).not.toContain("href=");
  expect(offline).toContain("No workspace");
  expect(offline).not.toContain("Updated ");
});

test("thread cards expose tridot quick actions outside the link and render unread/pinned states", () => {
  const thread = {
    id: "id",
    title: "Recover VM 102 from I/O error",
    workspace: "/home/yusing/projects/seeuu",
    updated: now - 3_600_000,
    status: { running: false, text: "Idle" },
  };
  const html = render(ThreadCard, {
    props: {
      thread,
      project: "seeuu",
      machine: "arch-dev",
      current: false,
      href: "#thread=id",
      now,
      pinned: true,
      unread: true,
      onnavigate() {},
      actions: { machine: { id: "arch-dev" }, onerror() {} },
    },
  }).body;
  expect(html.match(/<a\b/g)).toHaveLength(1);
  expect(html).toContain('aria-label="Thread actions for Recover VM 102 from I/O error"');
  expect(html).toContain('aria-label="Unread"');
  expect(html).toContain('data-pinned="true"');
  expect(html).toContain('data-unread="true"');
  expect(html).toContain("1h");
  const links = html.match(/<a\b[\s\S]*?<\/a>/g) ?? [];
  expect(links).toHaveLength(1);
  expect(links[0]).not.toContain('aria-label="Thread actions for Recover VM 102 from I/O error"');
});

test("thread cards show sleeping countdown for active reminder waits and spinner when actively working", () => {
  const wakeAt = Math.floor(Date.now() / 1000) + 1800;
  const base = {
    project: "mekugi",
    machine: "arch-dev",
    current: false,
    href: "#thread=sleep",
    now,
    wakeAt,
    onnavigate() {},
  };
  const sleepingHtml = render(ThreadCard, {
    props: {
      ...base,
      thread: {
        id: "sleep",
        title: "Wait one hour",
        workspace: "/repo",
        updated: now,
        status: { running: true, activeFlags: ["waitingOnReminder"], text: "Sleeping" },
      },
    },
  }).body;
  expect(sleepingHtml).toContain("Sleeping · Wake-up in ");
  expect(sleepingHtml).toContain("lucide-moon-star");
  expect(sleepingHtml).not.toContain("lucide-loader-circle");

  const workingHtml = render(ThreadCard, {
    props: {
      ...base,
      thread: {
        id: "sleep",
        title: "Wait one hour",
        workspace: "/repo",
        updated: now,
        status: { running: true, text: "Working" },
      },
    },
  }).body;
  expect(workingHtml).toContain("lucide-loader-circle");
  expect(workingHtml).not.toContain("lucide-moon-star");
});

test("parseWorktree extracts parent workspace and relative worktree name", () => {
  expect(parseWorktree("/home/yusing/projects/mekugi/.worktrees/plane-1023")).toEqual({
    parent: "/home/yusing/projects/mekugi",
    name: "plane-1023",
  });
  expect(parseWorktree("/home/yusing/projects/mekugi/.worktrees/local/tickets/")).toEqual({
    parent: "/home/yusing/projects/mekugi",
    name: "local/tickets",
  });
  expect(parseWorktree("/repo/.claude/worktrees/feat-x")).toEqual({
    parent: "/repo",
    name: "feat-x",
  });
  expect(parseWorktree("/home/yusing/projects/mekugi")).toBeUndefined();
  expect(parseWorktree("/.worktrees/orphan")).toBeUndefined();
});

test("workspaceGroups nests worktrees under their original workspace and rolls up counts", () => {
  const groups = workspaceGroups([
    { workspace: "/home/yusing/projects/mekugi" },
    { workspace: "/home/yusing/projects/mekugi/.worktrees/plane-1023" },
    { workspace: "/home/yusing/projects/scrapit/.worktrees/dot-fast-20261220" },
    { workspace: "/home/yusing/projects/netcup/seeuu/.worktrees/dot-fast-20261220" },
    { workspace: "/home/yusing/projects/mekugi/.worktrees/local/tickets" },
    { workspace: "/home/yusing/projects/mekugi/.worktrees/plane-1023" },
    { workspace: "/home/yusing/projects/scrapit" },
    { workspace: undefined },
  ]);
  expect(groups).toEqual([
    {
      path: "/home/yusing/projects/mekugi",
      count: 4,
      worktrees: [
        {
          path: "/home/yusing/projects/mekugi/.worktrees/plane-1023",
          label: "plane-1023",
          count: 2,
        },
        {
          path: "/home/yusing/projects/mekugi/.worktrees/local/tickets",
          label: "local/tickets",
          count: 1,
        },
      ],
    },
    {
      path: "/home/yusing/projects/scrapit",
      count: 2,
      worktrees: [
        {
          path: "/home/yusing/projects/scrapit/.worktrees/dot-fast-20261220",
          label: "dot-fast-20261220",
          count: 1,
        },
      ],
    },
    {
      path: "/home/yusing/projects/netcup/seeuu",
      count: 1,
      worktrees: [
        {
          path: "/home/yusing/projects/netcup/seeuu/.worktrees/dot-fast-20261220",
          label: "dot-fast-20261220",
          count: 1,
        },
      ],
    },
  ]);
});

test("matchesWorkspace includes nested worktrees for a parent workspace and isolates individual worktrees", () => {
  const parent = "/home/yusing/projects/mekugi";
  const wtA = "/home/yusing/projects/mekugi/.worktrees/plane-1023";
  const wtB = "/home/yusing/projects/mekugi/.worktrees/plane-1022";
  expect(matchesWorkspace(parent, parent)).toBe(true);
  expect(matchesWorkspace(wtA, parent)).toBe(true);
  expect(matchesWorkspace("/home/yusing/projects/mekugi-mcp", parent)).toBe(false);
  expect(matchesWorkspace(wtA, wtA)).toBe(true);
  expect(matchesWorkspace(parent, wtA)).toBe(false);
  expect(matchesWorkspace(wtB, wtA)).toBe(false);
  expect(matchesWorkspace(undefined, parent)).toBe(false);
});

test("thread cards derive monogram from project root and render branch glyph and name", () => {
  const thread = {
    id: "wt-1",
    title: "Clean up references to removed tools",
    workspace: "/home/yusing/projects/mekugi/.worktrees/cleanup-removed-tools",
    branch: "chore/cleanup-removed-tools",
    updated: now,
    status: { running: true, text: "Working" },
  };
  const html = render(ThreadCard, {
    props: {
      thread,
      project: "mekugi",
      machine: "arch-dev",
      current: true,
      href: "#thread=wt-1",
      now,
      onnavigate() {},
    },
  }).body;
  expect(html).toContain(">ME</span>");
  expect(html).toContain("mekugi");
  expect(html).toContain("chore/cleanup-removed-tools");
  expect(html).toContain('title="chore/cleanup-removed-tools"');
  expect(html).not.toContain(">CL</span>");
});
