//! Non-secret account selection and quota hints for a live Gemini model catalog.
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;
use ts_rs::TS;

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema, TS, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct GeminiAccounts {
    pub selected_id: Option<String>,
    pub accounts: Vec<GeminiAccount>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema, TS, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct GeminiAccount {
    pub id: String,
    pub email: String,
    pub five_hour_remaining: Option<f64>,
    pub weekly_remaining: Option<f64>,
    pub reset_at: Option<String>,
}
