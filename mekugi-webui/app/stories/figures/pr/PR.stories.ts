import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import Transcript from "../../../src/lib/Transcript.svelte";
import type { Item, State } from "../../../src/lib/figures/status/model";

const meta = {
  title: "Conversation/Figures/PR",
  component: Transcript,
  args: { entries: [], onselect: fn() },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;
const url = "https://github.com/orbit/client/pull/42";
const build: Item = { label: "Build", state: "passed" };
const tests: Item = { label: "Integration tests", state: "passed" };
function ci(...checks: Item[]) {
  const checkCounts: Record<State | "total", number> = {
    total: checks.length,
    passed: 0,
    failed: 0,
    blocked: 0,
    running: 0,
    pending: 0,
    cancelled: 0,
    unknown: 0,
    skipped: 0,
  };
  for (const item of checks) checkCounts[item.state]++;
  return { checks, checkCounts };
}
function story(fields: object, summary: string): Story {
  const data = {
    version: 2,
    type: "pr",
    title: "Keep retries within the request deadline",
    repo: "orbit/client",
    number: 42,
    url,
    state: "open",
    author: "sam",
    head: "fix/deadline",
    base: "main",
    commit: "ab12cde",
    observedAt: 1767225600,
    changes: { files: 2, additions: 16, deletions: 0, commits: 1 },
    links: [{ label: "View changed files", url: url + "/files" }],
    ...fields,
  };
  return {
    args: {
      entries: [
        { position: 1, seq: 1, turn: 1, text: "How does the retry fix look?" },
        { position: 2, seq: 2, kind: "figure", text: JSON.stringify(data) },
      ],
    },
    async play({ canvas }) {
      const figure = canvas.getByRole("figure");
      await expect(figure).toHaveTextContent(summary);
      await expect(canvas.getByRole("link", { name: data.repo + " #42" })).toHaveAttribute(
        "href",
        url,
      );
      await expect(figure.scrollWidth).toBeLessThanOrEqual(figure.clientWidth + 1);
    },
  };
}
const approved = { ...ci(build, tests), review: "approved", unresolved: 0 };
export const PROpenReady = story(approved, "2/2 passed");
export const PRDraft = story(
  { state: "draft", ...ci(), changes: { files: 0, additions: 0, deletions: 0, commits: 0 } },
  "No checks reported",
);
export const PRChecksRunning = story(
  { ...ci(build, { ...tests, state: "running" }), review: "pending" },
  "running",
);
export const PRChecksFailed = story(
  ci(
    build,
    { ...tests, state: "failed", detail: "Deadline exceeded" },
    { label: "Publish", state: "blocked" },
  ),
  "failed",
);
export const PRChangesRequested = story(
  { ...ci(build), review: "changes_requested" },
  "changes requested",
);
export const PRUnresolvedThreads = story({ ...approved, unresolved: 2 }, "Unresolved threads: 2");
export const PRMerged = story({ ...approved, state: "merged" }, "merged");
export const PRClosed = story({ state: "closed", ...ci() }, "closed");
export const PRUnknownChecks = story(
  { review: "required", observedAt: undefined },
  "Checks unknown",
);
export const PRLongBranchNames = story(
  {
    ...approved,
    repo: "orbit/" + "distributed-client-".repeat(8) + "runtime",
    head: "fix/" + "preserve-the-original-deadline-".repeat(7) + "on-retry",
    base: "release/" + "integration".repeat(15),
  },
  "2/2 passed",
);
