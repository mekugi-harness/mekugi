import { test, expect } from "bun:test";
import { parseFigure } from "../../figure.ts";

const read = (data) => parseFigure(JSON.stringify({ version: 1, title: "Test", ...data })).model;
test("frozen bars use a common numeric scale and retain interpretations", () => {
  const series = {
    name: "A",
    values: [-1200, 600, 0],
    display: ["-1.2 GB", "600 MB", "0 MB"],
    interpretations: ["favorable", "unfavorable", "neutral"],
  };
  const data = { type: "bar", labels: ["A", "B", "C"], unit: "MB", series: [series] };
  const m = read(data);
  expect(m.origin).toBe(50);
  expect(m.peak).toBe(1200);
  expect(m.items.map((i) => i.fact)).toEqual(series.interpretations);
  expect(m.items[0].exact).toBe("-1200 MB");
  series.interpretations.pop();
  expect(read(data).kind).toBe("invalid");
});
test("ratings distinguish missing from zero", () => {
  const data = {
    type: "ratings",
    criteria: ["A", "B"],
    max: 5,
    items: [{ label: "App", scores: [0, null] }],
  };
  expect(read(data).items).toEqual(data.items);
  data.items[0].scores[0] = 6;
  expect(read(data).kind).toBe("invalid");
});
test("meter uses domain and raw value", () => {
  const item = {
    label: "Disk",
    display: "1 GB",
    value: 1000,
    interpretation: "neutral",
    meter: { min: 500, max: 1500 },
  };
  const data = { type: "metrics", items: [item] };
  expect(read(data).items[0].meter).toBeCloseTo(50);
  item.meter.max = 900;
  expect(read(data).kind).toBe("invalid");
});
