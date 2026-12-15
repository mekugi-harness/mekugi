//! Declarative presentation of an existing edit. The server never evaluates
//! expressions, reads a workspace file, or infers a spec from patch contents.
use crate::JsonSchema;
use crate::TS;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// Flat json-render spec. Children reference keys in `elements`, not nested
/// nodes. State is opaque data; a client that cannot render falls back to text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct UiSpec {
    #[ts(type = "1")]
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    pub root: String,
    pub elements: BTreeMap<String, UiElement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub state: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallback_text: Option<String>,
}

impl UiSpec {
    /// Storage is independent of the API crate. Malformed presentation data
    /// must not make a retained patch or its provenance unreadable.
    pub fn from_retained(value: Value) -> Option<Self> {
        // Keep room for provenance and patch data on a 4 MiB capture page.
        const MAX_INLINE_BYTES: usize = 512 << 10;
        if serde_json::to_vec(&value).ok()?.len() > MAX_INLINE_BYTES {
            return None;
        }
        serde_json::from_value(value).ok()
    }
}

// Keep the producer schema closed while preserving additional element kinds
// from newer records for WebUI registries. Never admit malformed core props
// as an extension with the same name.
macro_rules! ui_catalog {
    ($($kind:ident => $props:ident),+ $(,)?) => {
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
        #[serde(tag = "type", deny_unknown_fields)]
        #[ts(tag = "type", export_to = "v2/")]
        pub enum UiElement {
            $(
                $kind {
                    props: $props,
                    #[serde(default, skip_serializing_if = "Option::is_none")]
                    #[ts(optional)]
                    children: Option<Vec<String>>,
                },
            )+
            #[serde(untagged)]
            #[schemars(skip)]
            #[ts(skip)]
            Unsupported {
                #[serde(rename = "type", deserialize_with = "extension_name")]
                kind: String,
                props: BTreeMap<String, Value>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                children: Option<Vec<String>>,
            },
        }

        fn extension_name<'de, D: serde::Deserializer<'de>>(de: D) -> Result<String, D::Error> {
            let name = String::deserialize(de)?;
            if matches!(name.as_str(), $(stringify!($kind))|+) {
                return Err(serde::de::Error::custom("invalid core UI element"));
            }
            Ok(name)
        }
    };
}

ui_catalog! {
    Card => UiCardProps,
    Stack => UiStackProps,
    Collapsible => UiCollapsibleProps,
    Checklist => UiChecklistProps,
    CheckItem => UiCheckItemProps,
    Text => UiTextProps,
    Badge => UiBadgeProps,
    Callout => UiCalloutProps,
    KeyValue => UiKeyValueProps,
    Table => UiTableProps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub enum UiStatus {
    Pending,
    Active,
    Blocked,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub enum UiTone {
    Neutral,
    Info,
    Success,
    Warn,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub enum UiDirection {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub enum UiCalloutTone {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct UiCardProps {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status: Option<UiStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tone: Option<UiTone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub badge: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct UiStackProps {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub direction: Option<UiDirection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gap: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct UiCollapsibleProps {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_open: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct UiChecklistProps {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct UiCheckItemProps {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub index: Option<u32>,
    pub label: String,
    pub status: UiStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct UiTextProps {
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub muted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mono: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct UiBadgeProps {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tone: Option<UiTone>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct UiCalloutProps {
    pub tone: UiCalloutTone,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct UiKeyValueProps {
    pub rows: Vec<UiKeyValueRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct UiKeyValueRow {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct UiTableProps {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[cfg(test)]
#[path = "ui_spec_tests.rs"]
mod tests;
