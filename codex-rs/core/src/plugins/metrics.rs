use crate::session::session::Session;
use crate::session::turn_context::TurnContext;
use crate::tools::sandboxing::ToolCtx;
use codex_core_plugins::PluginMetricsSidecar;
use codex_exec_server::Environment;
use codex_protocol::items::ModelInvocationContext;
use codex_utils_path_uri::PathUri;

/// Creates a metrics sidecar for one plugin command.
pub(crate) async fn sidecar_for_command(
    _ctx: &ToolCtx,
    _command: &[String],
    _cwd: &PathUri,
    _environment: &Environment,
) -> Option<PluginMetricsSidecar> {
    None
}

/// Finishes a metrics sidecar and publishes any valid rows.
pub(crate) async fn finish_and_track_measurements(
    metrics_sidecar: Option<PluginMetricsSidecar>,
    exit_code: i32,
    _session: &Session,
    _turn: &TurnContext,
    _model_context: &ModelInvocationContext,
    _item_id: &str,
) {
    let Some(metrics_sidecar) = metrics_sidecar else {
        return;
    };
    let _ = metrics_sidecar.finish(exit_code).await;
}
