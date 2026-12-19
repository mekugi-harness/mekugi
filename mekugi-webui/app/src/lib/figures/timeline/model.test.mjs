import { test, expect } from "bun:test";
import { parse, stamp } from "./model";
test("malformed retained data falls back", () => {
  const axis = { kind: "epoch_seconds", label: "UTC", min: 0, max: 100 };
  const lanes = [{ label: "A", spans: [{ start: 1, end: 2 }] }];
  for (const data of [
    { axis, lanes: [null] },
    { axis, lanes, markers: [{ label: "Outside", at: 101 }] },
    { axis: { ...axis, unit: "s" }, lanes },
    {
      axis,
      lanes: [
        {
          label: "A",
          spans: [
            { start: 1, end: 3 },
            { start: 2, end: 4 },
          ],
        },
      ],
    },
  ]) {
    expect(parse(data)).toEqual({ family: "timeline", invalid: true });
  }
});
test("only explicit epoch seconds use UTC", () => {
  const axis = { label: "Time", min: 0, max: 100 };
  expect(stamp({ ...axis, kind: "number", unit: "epoch_seconds" }, 60)).toBe("60 epoch_seconds");
  expect(stamp({ ...axis, kind: "epoch_seconds" }, 60)).toBe("1970-01-01 00:01:00 UTC");
});
