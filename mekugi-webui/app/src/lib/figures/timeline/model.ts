export type Span = { start: number; end: number; label?: string; state?: string };
type Lane = { label: string; spans: Span[] };
type Marker = { at: number; label: string; tone?: string };
type Axis = {
  kind: "number" | "epoch_seconds";
  min: number;
  max: number;
  label: string;
  unit?: string;
};
export type Model =
  | { family: "timeline"; axis: Axis; lanes: Lane[]; markers: Marker[] }
  | { family: "timeline"; invalid: true };

const invalid: Model = { family: "timeline", invalid: true };
const label = (s: unknown) => typeof s === "string" && s.trim().length > 0 && [...s].length <= 100;
export function parse(data: Record<string, unknown>): Model {
  const {
    axis,
    lanes,
    markers = [],
  } = data as Partial<{ axis: Axis; lanes: Lane[]; markers: Marker[] }>;
  if (
    !axis ||
    !label(axis.label) ||
    !Array.isArray(lanes) ||
    !lanes.length ||
    lanes.length > 16 ||
    !Array.isArray(markers) ||
    markers.length > 16
  )
    return invalid;
  const epoch = axis.kind === "epoch_seconds";
  if (
    epoch
      ? axis.unit !== undefined
      : axis.kind !== "number" || (axis.unit !== undefined && !label(axis.unit))
  )
    return invalid;
  const valid = (n: number) => Number.isFinite(n) && (!epoch || (Number.isInteger(n) && n >= 0));
  if (!valid(axis.min) || !valid(axis.max) || axis.min >= axis.max) return invalid;
  let count = 0;
  for (const lane of lanes) {
    if (!label(lane?.label) || !Array.isArray(lane.spans)) return invalid;
    let last = axis.min;
    for (const s of lane.spans) {
      if (
        ++count > 128 ||
        !valid(s?.start) ||
        !valid(s.end) ||
        s.start < last ||
        s.end <= s.start ||
        s.end > axis.max ||
        (s.label !== undefined && !label(s.label)) ||
        (s.state !== undefined &&
          ![
            "passed",
            "failed",
            "running",
            "pending",
            "blocked",
            "skipped",
            "cancelled",
            "unknown",
          ].includes(s.state))
      )
        return invalid;
      last = s.end;
    }
  }
  for (const m of markers) {
    if (
      !valid(m?.at) ||
      m.at < axis.min ||
      m.at > axis.max ||
      !label(m.label) ||
      (m.tone !== undefined &&
        !["neutral", "info", "warning", "success", "danger"].includes(m.tone))
    )
      return invalid;
  }
  return { family: "timeline", axis, lanes, markers };
}

export function stamp(axis: Axis, n: number) {
  if (axis.kind === "number") return [n, axis.unit].filter((v) => v !== undefined).join(" ");
  if (n > 8640000000000) return n + " s UTC";
  return new Date(n * 1000).toISOString().replace("T", " ").replace(".000Z", " UTC");
}

export function interval(axis: Axis, lane: string, s: Span) {
  const duration = s.end - s.start;
  return [
    lane,
    s.label,
    s.state,
    stamp(axis, s.start) + " → " + stamp(axis, s.end),
    "Duration " + duration + " " + (axis.kind === "epoch_seconds" ? "s" : (axis.unit ?? "")),
  ]
    .filter(Boolean)
    .join(" · ")
    .trim();
}
