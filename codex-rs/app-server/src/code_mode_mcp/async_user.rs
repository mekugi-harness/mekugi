//! Native Mekugi async user communication tool dispatch backed by `codex-core`'s
//! single-source-of-truth specs and validators.

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use std::path::PathBuf;

use codex_core::code_mode_mcp_contract::validate_schedule_wakeup_args;
use codex_core::code_mode_mcp_contract::validate_switch_project_args;
use serde_json::Value;
use serde_json::json;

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
