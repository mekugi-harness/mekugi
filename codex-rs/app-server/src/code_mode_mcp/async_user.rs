//! Native Mekugi async user communication tool dispatch backed by `codex-core`'s
//! single-source-of-truth specs and validators.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use std::path::PathBuf;

use codex_core::code_mode_mcp_contract::validate_request_user_input_async_args;
use codex_core::code_mode_mcp_contract::validate_schedule_wakeup_args;
use codex_core::code_mode_mcp_contract::validate_send_message_to_user_async_args;
use codex_core::code_mode_mcp_contract::validate_switch_project_args;
use serde_json::Value;
use serde_json::json;

pub(crate) fn handle_request_user_input_async(
    args: &Value,
    next_question_id: &AtomicU64,
) -> Result<(String, bool), String> {
    let validated = validate_request_user_input_async_args(args.clone())?;
    let mut ids = Vec::with_capacity(validated.len());
    let mut preview_figures: BTreeMap<String, String> = BTreeMap::new();
    for question in validated {
        let num = next_question_id.fetch_add(1, Ordering::Relaxed);
        let qid = format!("q{num}");
        for (opt_idx, frozen) in question.preview_figures {
            preview_figures.insert(format!("{qid}:{opt_idx}"), frozen);
        }
        ids.push(qid);
    }

    let payload = if preview_figures.is_empty() {
        json!({ "ids": ids })
    } else {
        json!({
            "ids": ids,
            "preview_figures": preview_figures,
        })
    };
    Ok((payload.to_string(), false))
}

pub(crate) fn handle_send_message_to_user_async(args: &Value) -> Result<(String, bool), String> {
    let _message = validate_send_message_to_user_async_args(args.clone())?;
    Ok((r#"{"accepted":true}"#.to_string(), false))
}

pub(crate) fn handle_schedule_wakeup(
    args: &Value,
    next_wakeup_id: &AtomicU64,
) -> Result<(String, bool), String> {
    let (at, _reason) = validate_schedule_wakeup_args(args.clone())?;
    let num = next_wakeup_id.fetch_add(1, Ordering::Relaxed);
    let id = format!("w{num}");
    Ok((json!({ "id": id, "at": at }).to_string(), false))
}

pub(crate) fn handle_switch_project(args: &Value) -> Result<(PathBuf, String, bool), String> {
    let cwd = validate_switch_project_args(args.clone())?;
    let text = format!("Project: {}", cwd.display());
    Ok((cwd, text, false))
}
