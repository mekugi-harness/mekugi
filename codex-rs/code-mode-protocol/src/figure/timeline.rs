use super::Family;
use super::INVALID;
use super::common::State;
use serde::Deserialize;
use serde_json::Value;

pub(super) const FAMILY: Family = Family {
    types: &["timeline"],
    pages: &[(
        "timeline",
        r#"timeline Concurrent work and milestones
Required title, axis {label,min,max}, lanes [{label,spans:[{start,end}]}]
Optional axis kind number (default, optional unit) or epoch_seconds (nonnegative integer UTC, no unit), span label and state (passed/failed/running/pending/blocked/skipped/cancelled/unknown), markers [{at,label,tone?}] (neutral/info/success/warning/danger), note, sources
Limits 1-16 lanes, 128 spans, 16 markers. Inside axis bounds, order positive spans without overlap per lane.
figure({"type":"timeline","title":"Release","axis":{"label":"Time","min":0,"max":5,"unit":"min"},"lanes":[{"label":"Deploy","spans":[{"start":1,"end":4,"state":"blocked"}]}],"markers":[{"at":4,"label":"Approval"}]})"#,
    )],
    normalize: Some(normalize),
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Timeline {
    version: u32,
    r#type: String,
    title: String,
    #[serde(default, deserialize_with = "present")]
    note: Option<String>,
    axis: Axis,
    lanes: Vec<Lane>,
    #[serde(default)]
    markers: Vec<Marker>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Axis {
    #[serde(default, deserialize_with = "present")]
    kind: Option<String>,
    label: String,
    min: f64,
    max: f64,
    #[serde(default, deserialize_with = "present")]
    unit: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lane {
    label: String,
    spans: Vec<Span>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Span {
    start: f64,
    end: f64,
    #[serde(default, deserialize_with = "present")]
    label: Option<String>,
    #[serde(default, deserialize_with = "present")]
    state: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    at: f64,
    label: String,
    #[serde(default, deserialize_with = "present")]
    tone: Option<String>,
}

fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn object_list(value: &Value) -> Result<&[Value], String> {
    let items = value.as_array().ok_or(INVALID)?;
    if !items.iter().all(Value::is_object) {
        return Err(INVALID.into());
    }
    Ok(items)
}

fn normalize(mut data: Value) -> Result<Value, String> {
    // Serde also accepts positional structs, but clients read the original JSON by field name.
    if !data["axis"].is_object() {
        return Err(INVALID.into());
    }
    for lane in object_list(&data["lanes"])? {
        object_list(&lane["spans"])?;
    }
    if let Some(markers) = data.get("markers") {
        object_list(markers)?;
    }

    let t = Timeline::deserialize(&data).map_err(|_| INVALID)?;
    let a = t.axis;
    let epoch = match a.kind.as_deref() {
        None => {
            data["axis"]["kind"] = "number".into();
            false
        }
        Some("number") => false,
        Some("epoch_seconds") if a.unit.is_none() => true,
        _ => return Err(INVALID.into()),
    };
    let valid = |n: f64| n.is_finite() && (!epoch || (n >= 0. && n.fract() == 0.));
    let blank = |s: &String| s.trim().is_empty() || s.chars().any(char::is_control);
    if t.version != 2
        || t.r#type != "timeline"
        || blank(&t.title)
        || t.note.as_ref().is_some_and(blank)
        || blank(&a.label)
        || a.unit.as_ref().is_some_and(blank)
        || !valid(a.min)
        || !valid(a.max)
        || a.min >= a.max
        || !(1..=16).contains(&t.lanes.len())
        || t.markers.len() > 16
        || t.lanes.iter().map(|l| l.spans.len()).sum::<usize>() > 128
    {
        return Err(INVALID.into());
    }
    for lane in t.lanes {
        if blank(&lane.label) {
            return Err(INVALID.into());
        }
        let mut previous = a.min;
        for s in lane.spans {
            if let Some(state) = s.state {
                State::deserialize(Value::String(state)).map_err(|_| INVALID)?;
            }
            if !valid(s.start)
                || !valid(s.end)
                || s.start < previous
                || s.start >= s.end
                || s.end > a.max
                || s.label.as_ref().is_some_and(blank)
            {
                return Err(
                    "timeline spans must be ordered, non-overlapping and within axis bounds".into(),
                );
            }
            previous = s.end;
        }
    }
    for m in t.markers {
        if blank(&m.label)
            || !valid(m.at)
            || m.at < a.min
            || m.at > a.max
            || !matches!(
                m.tone.as_deref(),
                None | Some("neutral" | "info" | "success" | "warning" | "danger")
            )
        {
            return Err(INVALID.into());
        }
    }
    Ok(data)
}

#[cfg(test)]
#[path = "timeline_tests.rs"]
mod tests;
