import { test } from "bun:test";
import assert from "node:assert/strict";
import { layout } from "./layout";
import { parseFigure } from "../../figure";

const graph = {
  version: 1,
  type: "diagram",
  title: "Review",
  direction: "auto",
  nodes: ["a", "b", "c", "d"].map((id) => ({
    id,
    label: id === "c" ? "分析".repeat(10) + "\n👩‍💻" : id,
  })),
  edges: [
    ["a", "b"],
    ["b", "c"],
    ["c", "d"],
    ["a", "d"],
    ["a", "d"],
    ["b", "d"],
  ].map(([from, to]) => ({ from, to, label: "路徑 標題" })),
};

test("routed extents contain labels, nodes and independent shortcut rails", () => {
  for (const direction of ["auto", "down", "right"]) {
    const { nodes, edges, width, height } = layout(
      { ...graph, direction },
      220,
      (line) => Array.from(line).length * 14,
    );
    assert.ok(nodes[2].height > nodes[0].height);
    assert.ok(nodes[2].lines.includes("👩‍💻"));
    for (const r of [...nodes, ...edges.map((e) => e.label)]) {
      assert.ok(r.x >= 0 && r.y >= 0 && r.x + r.width <= width && r.y + r.height <= height);
    }
    const rails = new Set();
    for (const { edge, points, start, end } of edges) {
      for (const [i, p] of points.entries()) {
        assert.ok(p.x >= 0 && p.x <= width && p.y >= 0 && p.y <= height);
        if (i) assert.ok(p.x === points[i - 1].x || p.y === points[i - 1].y);
      }
      const target = nodes.find((b) => b.node.id === edge.to);
      const last = points.at(-1);
      if (direction === "right") {
        assert.equal(last.x, target.x);
        assert.ok(last.y > target.y && last.y < target.y + target.height);
      } else {
        assert.equal(last.y, target.y);
        assert.ok(last.x > target.x && last.x < target.x + target.width);
      }
      if (end > start + 1)
        rails.add(Math.max(...points.map((p) => (direction === "right" ? p.y : p.x))));
    }
    assert.equal(rails.size, 3);
  }
});

test("invalid retained diagram options and self-loops surface errors", () => {
  for (const patch of [{ direction: "up" }, { edges: [{ from: "a", to: "a" }] }]) {
    assert.equal(
      parseFigure(JSON.stringify({ ...graph, ...patch })).model.error,
      "Invalid diagram data",
    );
  }
});

test("cyclic diagrams lay out back-edges along outer rails in both directions", () => {
  const cyclic = {
    title: "Hub-Level Always-On Bot Architecture",
    nodes: [
      { id: "clients", label: "Clients" },
      { id: "hub", label: "Hub" },
      { id: "bot", label: "Bot" },
    ],
    edges: [
      { from: "clients", to: "hub", label: "Stream" },
      { from: "hub", to: "bot", label: "Inbox" },
      { from: "bot", to: "hub", label: "Tools" },
      { from: "bot", to: "clients", label: "Notify" },
    ],
  };
  for (const direction of ["down", "right"]) {
    const drawing = layout({ ...cyclic, direction }, 640, (line) => line.length * 8);
    assert.equal(drawing.nodes.length, 3);
    assert.equal(drawing.edges.length, 4);
    assert.ok(Number.isFinite(drawing.width) && drawing.width > 0);
    assert.ok(Number.isFinite(drawing.height) && drawing.height > 0);
    for (const { points } of drawing.edges) {
      assert.ok(points.length >= 2);
      for (const p of points) {
        assert.ok(Number.isFinite(p.x) && Number.isFinite(p.y));
      }
    }
  }
});

for (const direction of ["down", "right"]) {
  test(`crossed unlabeled edges share no line segments going ${direction}`, () => {
    const { edges } = layout(
      {
        title: "Release",
        direction,
        nodes: ["Build", "Review", "Approve", "Test"].map((id) => ({ id, label: id })),
        edges: [
          { from: "Build", to: "Test", style: "dashed" },
          { from: "Review", to: "Approve", style: "solid" },
        ],
      },
      640,
      (line) => line.length * 8,
    );
    const [first, second] = edges.map(({ points }) =>
      points.slice(1).map((end, i) => {
        const start = points[i];
        const axis = start.x === end.x ? "y" : "x";
        const fixed = axis === "x" ? "y" : "x";
        assert.equal(start[fixed], end[fixed]);
        return {
          axis,
          track: start[fixed],
          lo: Math.min(start[axis], end[axis]),
          hi: Math.max(start[axis], end[axis]),
        };
      }),
    );
    for (const a of first) {
      for (const b of second) {
        if (a.axis === b.axis && a.track === b.track) {
          const overlap = Math.min(a.hi, b.hi) - Math.max(a.lo, b.lo);
          assert.ok(overlap <= 0, `shared ${overlap}px along ${a.axis} on track ${a.track}`);
        }
      }
    }
  });
}
