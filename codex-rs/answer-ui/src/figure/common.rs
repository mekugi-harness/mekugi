//! Shared limits and native semantic facts.
use super::INVALID;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use url::Url;

pub const MAX_FIGURE_JSON_BYTES: usize = 65536;
pub const MAX_TITLE_CHARS: usize = 200;
pub const MAX_LABEL_CHARS: usize = 100;
pub const MAX_ID_CHARS: usize = 64;
pub const MAX_UNIT_CHARS: usize = 32;
pub const MAX_DISPLAY_CHARS: usize = 100;
pub const MAX_DETAIL_CHARS: usize = 200;
pub const MAX_NOTE_CHARS: usize = 500;
pub const MAX_DESCRIPTION_CHARS: usize = 1000;
pub const MAX_REPORT_TEXT_CHARS: usize = 2000;
pub const MAX_COMMAND_CHARS: usize = 2048;
pub const MAX_URL_CHARS: usize = 2048;
pub const MAX_REPORT_BLOCKS: usize = 12;
pub const MAX_REPRESENTATION_BLOCKS: usize = 8;
pub const MAX_DEPTH: usize = 8;
pub const MAX_SOURCES: usize = 8;

pub(super) fn check_text(
    field: &str,
    value: &str,
    max_chars: usize,
    required: bool,
) -> Result<(), String> {
    let trimmed = value.trim();
    if required && trimmed.is_empty() {
        return Err(format!("figure.{field} must be a non-empty string"));
    }
    if value.chars().count() > max_chars {
        return Err(format!("figure.{field} exceeds {max_chars} characters"));
    }
    Ok(())
}

pub(super) fn validate_tree(value: &Value, depth: usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("figure.payload exceeds depth 8".into());
    }
    match value {
        Value::Array(values) => {
            for v in values {
                validate_tree(v, depth + 1)?;
            }
        }
        Value::Object(fields) => {
            for (field, v) in fields {
                let max = match field.as_str() {
                    "interpretation" | "interpretations" | "counts" | "checkCounts" => {
                        return Err(INVALID.into());
                    }
                    "title" => MAX_TITLE_CHARS,
                    "label" => MAX_LABEL_CHARS,
                    "id" => MAX_ID_CHARS,
                    "unit" => MAX_UNIT_CHARS,
                    "display" => MAX_DISPLAY_CHARS,
                    "detail" => MAX_DETAIL_CHARS,
                    "note" => MAX_NOTE_CHARS,
                    "description" => MAX_DESCRIPTION_CHARS,
                    "command" => MAX_COMMAND_CHARS,
                    "text" => MAX_REPORT_TEXT_CHARS,
                    "blocks" => {
                        if let Some(blocks) = v.as_array()
                            && (blocks.len() > MAX_REPORT_BLOCKS
                                || blocks
                                    .iter()
                                    .filter(|b| {
                                        !matches!(b["type"].as_str(), Some("text" | "heading"))
                                    })
                                    .count()
                                    > MAX_REPRESENTATION_BLOCKS
                                || blocks
                                    .iter()
                                    .any(|b| b.get("version").is_some() || b["type"] == "report"))
                        {
                            return Err(INVALID.into());
                        }
                        0
                    }
                    _ => 0,
                };
                if max != 0
                    && let Some(s) = v.as_str()
                {
                    check_text(field, s, max, matches!(field.as_str(), "title" | "id"))?;
                }
                validate_tree(v, depth + 1)?;
            }
        }
        Value::Number(n) if n.as_f64().is_none() => return Err(INVALID.into()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub label: String,
    pub url: String,
}

impl Link {
    pub fn canonical(mut self) -> Result<Self, String> {
        self.label = self.label.trim().to_owned();
        check_text("label", &self.label, MAX_LABEL_CHARS, true)?;
        let error = "figure.url must be absolute HTTPS without credentials";
        let raw = &self.url;
        check_text("url", raw, MAX_URL_CHARS, true)?;
        let authority = raw
            .split_once("://")
            .and_then(|(_, s)| s.split(['/', '?', '#']).next())
            .ok_or(error)?;
        if raw.trim() != raw
            || raw.contains('\\')
            || raw.chars().any(char::is_control)
            || authority.is_empty()
            || authority.contains('@')
        {
            return Err(error.into());
        }
        let url = Url::parse(raw).map_err(|_| error)?;
        if url.scheme() != "https"
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(error.into());
        }
        self.url = url.into();
        check_text("url", &self.url, MAX_URL_CHARS, true)?;
        Ok(self)
    }
}

pub(crate) fn sources(value: Value) -> Result<Value, String> {
    let links: Vec<Link> = serde_json::from_value(value).map_err(|_| INVALID)?;
    if links.len() > MAX_SOURCES {
        return Err("figure.sources exceeds 8 links".into());
    }
    let mut result: Vec<Link> = Vec::new();
    for link in links {
        let link = link.canonical()?;
        if !result.iter().any(|l| l.url == link.url) {
            result.push(link);
        }
    }
    serde_json::to_value(result).map_err(|_| INVALID.into())
}

#[derive(Deserialize, Serialize, Default, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Better {
    Higher,
    Lower,
    #[default]
    Neutral,
}
#[derive(Serialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Interpretation {
    Favorable,
    Unfavorable,
    Neutral,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Measurement {
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub better: Option<Better>,
}

#[derive(Serialize)]
pub struct FrozenMeasurement {
    #[serde(flatten)]
    measurement: Measurement,
    interpretation: Interpretation,
}

impl Measurement {
    pub fn freeze(self) -> FrozenMeasurement {
        FrozenMeasurement {
            interpretation: interpretation(
                self.value,
                self.delta.unwrap_or_default(),
                self.better.unwrap_or_default(),
            ),
            measurement: self,
        }
    }
}

pub fn interpretation(value: f64, delta: bool, better: Better) -> Interpretation {
    if !delta || value == 0.0 || matches!(better, Better::Neutral) {
        Interpretation::Neutral
    } else if (value > 0.0) == matches!(better, Better::Higher) {
        Interpretation::Favorable
    } else {
        Interpretation::Unfavorable
    }
}

#[derive(Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Passed,
    Failed,
    Running,
    Pending,
    Blocked,
    Skipped,
    Cancelled,
    Unknown,
}
#[derive(Serialize, Default)]
pub struct Counts {
    total: usize,
    passed: usize,
    failed: usize,
    running: usize,
    pending: usize,
    blocked: usize,
    skipped: usize,
    cancelled: usize,
    unknown: usize,
}
impl State {
    pub(crate) const PRIORITY: [State; 8] = [
        State::Failed,
        State::Blocked,
        State::Running,
        State::Pending,
        State::Cancelled,
        State::Unknown,
        State::Skipped,
        State::Passed,
    ];
}

impl FromIterator<State> for Counts {
    fn from_iter<T: IntoIterator<Item = State>>(states: T) -> Self {
        let mut counts = Self::default();
        for state in states {
            counts.total += 1;
            match state {
                State::Passed => counts.passed += 1,
                State::Failed => counts.failed += 1,
                State::Running => counts.running += 1,
                State::Pending => counts.pending += 1,
                State::Blocked => counts.blocked += 1,
                State::Skipped => counts.skipped += 1,
                State::Cancelled => counts.cancelled += 1,
                State::Unknown => counts.unknown += 1,
            }
        }
        counts
    }
}

impl Counts {
    pub fn aggregate(&self) -> State {
        State::PRIORITY
            .into_iter()
            .find(|state| {
                let count = match state {
                    State::Failed => self.failed,
                    State::Blocked => self.blocked,
                    State::Running => self.running,
                    State::Pending => self.pending,
                    State::Cancelled => self.cancelled,
                    State::Unknown => self.unknown,
                    State::Skipped => self.skipped,
                    State::Passed => self.passed,
                };
                count != 0
            })
            .unwrap_or(State::Unknown)
    }
}
