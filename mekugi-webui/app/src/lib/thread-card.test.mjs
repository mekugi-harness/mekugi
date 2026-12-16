import { expect, test } from "bun:test";
import { renderModules } from "../../test/render.mjs";
import { projectLabels, updateAge } from "./listings.ts";

const { load, render } = await renderModules();
const { default: ThreadCard } = await load("$lib/ThreadCard.svelte");
const now = Date.UTC(2026, 11, 15, 4);

test("project labels expose colliding paths but not unnecessary parent directories", () => {
  const paths = ["/src/studio", "/fork/studio", "/project/atlas-api"];
  expect([...projectLabels(paths).values()]).toEqual(["/src/studio", "/fork/studio", "atlas-api"]);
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
