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
pub use discovery::FigureHelpKind;
pub use discovery::figure_help;
pub use discovery::figure_help_lookup;
pub use legacy::BarFigure;
pub use legacy::BarItem;
pub use legacy::FigureSpec;
pub use legacy::TableCell;
pub use legacy::TableFigure;
pub use legacy::validate_figure_spec;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

pub const FIGURE_SCHEMA_VERSION: u32 = 1;
const INVALID: &str = "Invalid component data. See text(ui.help()).";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedFigure {
    pub json: String,
    pub version: u8,
    pub is_report: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct CodeModeFigureUsage {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub invocations: std::collections::BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub help_index: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub help_by_type: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub help_unknown: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub valid: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rejected: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub retained: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub omitted: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub receipts_omitted: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reports: u64,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "Serde passes a reference to skip_serializing_if predicates"
)]
fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl CodeModeFigureUsage {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn has_help(&self) -> bool {
        self.help_index > 0 || self.help_by_type > 0 || self.help_unknown > 0
    }

    pub fn has_figures(&self) -> bool {
        self.valid > 0
            || self.rejected > 0
            || self.retained > 0
            || self.omitted > 0
            || self.receipts_omitted > 0
            || self.reports > 0
    }

    pub fn merge(&mut self, other: Self) {
        for (key, n) in other.invocations {
            *self.invocations.entry(key).or_default() += n;
        }
        self.help_index = self.help_index.saturating_add(other.help_index);
        self.help_by_type = self.help_by_type.saturating_add(other.help_by_type);
        self.help_unknown = self.help_unknown.saturating_add(other.help_unknown);
        self.valid = self.valid.saturating_add(other.valid);
        self.rejected = self.rejected.saturating_add(other.rejected);
        self.retained = self.retained.saturating_add(other.retained);
        self.omitted = self.omitted.saturating_add(other.omitted);
        self.receipts_omitted = self.receipts_omitted.saturating_add(other.receipts_omitted);
        self.reports = self.reports.saturating_add(other.reports);
    }
}

// Each owner ships help and normalization together.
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
    validate_figure_json_with_meta(raw).map(|figure| figure.json)
}

pub fn validate_figure_json_with_meta(raw: &str) -> Result<ValidatedFigure, String> {
    size_check(raw)?;
    let mut data: Value = serde_json::from_str(raw).map_err(|_| INVALID.to_owned())?;
    common::validate_tree(&data, 0)?;
    let kind = data["type"].as_str().ok_or(INVALID)?;
    let is_report = kind == "report";
    let owner = family(kind).ok_or(INVALID)?;
    let original = matches!(kind, "table" | "bar" | "trend" | "diagram");
    let version = match data.get("version").map(Value::as_u64) {
        None => None,
        Some(Some(1)) => Some(1),
        _ => return Err("figure.version must be 1".into()),
    };
    if original && data.get("sources").is_none() {
        let legacy_input = if owner.normalize.is_none() {
            data.take()
        } else {
            data.clone()
        };
        match legacy::normalize(legacy_input) {
            Ok(spec) => {
                let json = serde_json::to_string(&spec).map_err(|_| INVALID)?;
                size_check(&json)?;
                return Ok(ValidatedFigure {
                    json,
                    version: 1,
                    is_report: false,
                });
            }
            Err(err) if owner.normalize.is_none() => return Err(err),
            Err(_) => {}
        }
    }
    let _ = version;
    let frozen = normalize_v1(data, owner.normalize.ok_or(INVALID)?)?;
    let json = serde_json::to_string(&frozen).map_err(|_| INVALID)?;
    size_check(&json)?;
    Ok(ValidatedFigure {
        json,
        version: 1,
        is_report,
    })
}

pub(crate) fn freeze_component(data: Value) -> Result<Value, String> {
    common::validate_tree(&data, 0)?;
    let normalize = data["type"]
        .as_str()
        .and_then(family)
        .and_then(|owner| owner.normalize)
        .ok_or(INVALID)?;
    normalize_v1(data, normalize)
}

fn normalize_v1(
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
        Some(kind) if kind == "ui" || family(kind).is_some() => receipt(kind),
        _ => INVALID.into(),
    }
}

fn receipt(kind: &str) -> String {
    format!("[figure: {kind}]")
}
