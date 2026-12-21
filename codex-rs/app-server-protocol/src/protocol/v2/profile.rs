use crate::JsonSchema;
use crate::TS;
use serde::Deserialize;
use serde::Serialize;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProfileListParams {}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProfileSummary {
    /// Plain profile name matching `$CODEX_HOME/<id>.config.toml`, or null for
    /// the base `config.toml` / default OpenAI fallback entry.
    pub id: Option<String>,
    /// Effective `model_provider` key for this profile (defaults to `openai`).
    pub provider_id: String,
    /// Provider base URL when configured or defined by the provider.
    pub base_url: Option<String>,
    /// True for the entry matching `config.toml`'s provider (or fallback).
    pub is_default: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProfileListResponse {
    pub data: Vec<ProfileSummary>,
}
