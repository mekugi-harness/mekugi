//! Session admission and metrics use the cell host. The preview RPC uses an
//! independently owned child that runs no sessions.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;

use codex_code_mode_protocol::CodeModePreviewFs;
use codex_code_mode_protocol::CodeModeProcessMetricsSample;
use codex_code_mode_protocol::CodeModeSessionCellExecutionLimits;
use codex_code_mode_protocol::CodeModeSessionOptions;
use codex_code_mode_protocol::CodeModeSessionProvider;
use codex_code_mode_protocol::CodeModeSessionProviderFuture;
use codex_code_mode_protocol::CodeModeSessionResultFuture;
use codex_code_mode_protocol::grpc::HostProcess;
use codex_code_mode_protocol::grpc::HostRole;
use codex_code_mode_protocol::grpc::PREVIEW_RPC_PATH;
use tonic::body::Body;
use tonic::codegen::http::Request;
use tower::service_fn;

use crate::GrpcCodeModeSessionProvider;

const MAX_DISPLAYED_HOST_PROGRAM_BYTES: usize = 512;

pub struct ProcessOwnedGrpcCodeModeSessionProvider {
    host_program: PathBuf,
    provider: OnceLock<GrpcCodeModeSessionProvider>,
    transport: Arc<HostProcess>,
}

impl ProcessOwnedGrpcCodeModeSessionProvider {
    pub fn with_host_program(host_program: PathBuf) -> Self {
        Self {
            transport: Arc::new(HostProcess::new(host_program.clone(), HostRole::Execution)),
            host_program,
            provider: OnceLock::new(),
        }
    }

    fn provider(&self) -> &GrpcCodeModeSessionProvider {
        self.provider.get_or_init(|| {
            let execution = Arc::clone(&self.transport);
            let preview = Arc::new(HostProcess::new(
                self.host_program.clone(),
                HostRole::Preview,
            ));
            GrpcCodeModeSessionProvider::with_transport(service_fn(
                move |request: Request<Body>| {
                    if request.uri().path() == PREVIEW_RPC_PATH {
                        preview.send(request)
                    } else {
                        execution.send(request)
                    }
                },
            ))
        })
    }
}

impl CodeModeSessionProvider for ProcessOwnedGrpcCodeModeSessionProvider {
    fn preview<'a>(
        &'a self,
        source: String,
        stored_values: Option<codex_code_mode_protocol::grpc::StoredValuesSnapshot>,
        fs: &'a mut dyn CodeModePreviewFs,
    ) -> CodeModeSessionResultFuture<'a, ()> {
        self.provider().preview(source, stored_values, fs)
    }

    fn availability(&self) -> Result<(), String> {
        if self.host_program.is_file() {
            return Ok(());
        }
        // Spawn errors reach tool output. Keep the executable-bearing suffix of long paths.
        let path = self.host_program.to_string_lossy();
        let path = if path.len() > MAX_DISPLAYED_HOST_PROGRAM_BYTES {
            let suffix_bytes = MAX_DISPLAYED_HOST_PROGRAM_BYTES - "...".len();
            let start = path.ceil_char_boundary(path.len() - suffix_bytes);
            format!("...{}", &path[start..])
        } else {
            path.into_owned()
        };
        Err(format!(
            "failed to spawn code-mode host {path}: host executable was not found"
        ))
    }

    fn sample_process_metrics(
        &self,
    ) -> CodeModeSessionResultFuture<'_, CodeModeProcessMetricsSample> {
        // Absence is local lifecycle state, not a meaning assigned to any remote
        // gRPC error. A child dying after this observation produces a failed sample.
        if !self.transport.is_running() {
            return Box::pin(async { Ok(CodeModeProcessMetricsSample::NotRunning) });
        }
        match self.provider.get() {
            Some(provider) => provider.sample_process_metrics(),
            None => Box::pin(async { Ok(CodeModeProcessMetricsSample::NotRunning) }),
        }
    }

    fn create_session(&self) -> CodeModeSessionProviderFuture<'_> {
        self.create_session_with_options(CodeModeSessionOptions::default())
    }

    fn create_session_with_limits<'a>(
        &'a self,
        limits: CodeModeSessionCellExecutionLimits,
    ) -> CodeModeSessionProviderFuture<'a> {
        self.create_session_with_options(CodeModeSessionOptions {
            cell_execution_limits: limits,
            ..CodeModeSessionOptions::default()
        })
    }

    fn create_session_with_options<'a>(
        &'a self,
        options: CodeModeSessionOptions,
    ) -> CodeModeSessionProviderFuture<'a> {
        Box::pin(async move {
            self.availability()?;
            self.provider().create_session_with_options(options).await
        })
    }
}
