//! Author admission and frozen transcript receipts.
mod cards;
pub mod common;
#[cfg(test)]
mod common_tests;
mod diagram;
mod discovery;
mod legacy;
#[cfg(test)]
mod legacy_tests;
mod measurements;
mod pr;
mod report;
mod status;
mod steps;
mod timeline;

pub use common as figure_contract;
pub use common::MAX_FIGURE_JSON_BYTES;
pub use discovery::figure_help;
pub use legacy::BarFigure;
pub use legacy::BarItem;
pub use legacy::FigureSpec;
pub use legacy::TableCell;
pub use legacy::TableFigure;
pub use legacy::validate_figure_spec;
use serde_json::Value;

pub const FIGURE_SCHEMA_VERSION: u32 = 2;
const INVALID: &str = "Invalid figure. Use text(figure.help()).";

// Each owner ships help and normalization together. None leaves v1 and
// its source-bearing v2 equivalent available for the original types.
struct Family {
    types: &'static [&'static str],
    pages: &'static [(&'static str, &'static str)],
    normalize: Option<fn(Value) -> Result<Value, String>>,
}

const FAMILIES: &[Family] = &[
    measurements::FAMILY,
    cards::FAMILY,
    status::FAMILY,
    diagram::FAMILY,
    steps::FAMILY,
    pr::FAMILY,
    timeline::FAMILY,
    report::FAMILY,
];

fn family(kind: &str) -> Option<&'static Family> {
    FAMILIES.iter().find(|f| f.types.contains(&kind))
}

fn size_check(json: &str) -> Result<(), String> {
    if json.len() > MAX_FIGURE_JSON_BYTES {
        return Err(format!(
            "figure.payload exceeds {MAX_FIGURE_JSON_BYTES} bytes"
        ));
    }
    Ok(())
}

pub fn validate_figure_json(raw: &str) -> Result<String, String> {
    size_check(raw)?;
    let mut data: Value = serde_json::from_str(raw).map_err(|_| INVALID.to_owned())?;
    common::validate_tree(&data, 0)?;
    let kind = data["type"].as_str().ok_or(INVALID)?;
    let owner = family(kind).ok_or(INVALID)?;
    let original = matches!(kind, "table" | "bar" | "trend" | "diagram");
    let version = match data.get("version").map(Value::as_u64) {
        None => None,
        Some(Some(n @ (1 | 2))) => Some(n),
        _ => return Err("figure.version must be 1 or 2".into()),
    };
    if version != Some(2) && original && data.get("sources").is_none() {
        let legacy_input = if owner.normalize.is_none() || version == Some(1) {
            data.take()
        } else {
            data.clone()
        };
        match legacy::normalize(legacy_input) {
            Ok(spec) => {
                let json = serde_json::to_string(&spec).map_err(|_| INVALID)?;
                size_check(&json)?;
                return Ok(json);
            }
            Err(err) if version == Some(1) || owner.normalize.is_none() => return Err(err),
            Err(_) => {}
        }
    }
    if version == Some(1) {
        return Err("figure.version must be 2 for this shape".into());
    }
    let frozen = normalize_v2(data, owner.normalize.ok_or(INVALID)?)?;
    let json = serde_json::to_string(&frozen).map_err(|_| INVALID)?;
    size_check(&json)?;
    Ok(json)
}

fn normalize_v2(
    mut data: Value,
    normalize: impl FnOnce(Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let sources = data
        .as_object_mut()
        .ok_or(INVALID)?
        .remove("sources")
        .map(common::sources)
        .transpose()?;
    data["version"] = FIGURE_SCHEMA_VERSION.into();
    let mut frozen = normalize(data)?;
    if let Some(sources) = sources {
        frozen["sources"] = sources;
    }
    Ok(frozen)
}

pub fn format_figure_receipt(json: &str) -> String {
    let Ok(data) = serde_json::from_str::<Value>(json) else {
        return INVALID.into();
    };
    match data["type"].as_str() {
        Some(kind) if discovery::page(kind).is_some() && kind != "shared" => receipt(kind),
        _ => INVALID.into(),
    }
}

fn receipt(kind: &str) -> String {
    format!("[figure: {kind}]")
}
