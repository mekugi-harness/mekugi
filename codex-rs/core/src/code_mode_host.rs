//! Selects the built-in server output mode for local code-mode sessions.

use std::sync::Arc;

use codex_code_mode::CodeModeOutputTruncation;
use codex_code_mode::CodeModePreviewFs;
use codex_code_mode::CodeModeProcessMetricsSample;
use codex_code_mode::CodeModeSessionCellExecutionLimits;
use codex_code_mode::CodeModeSessionOptions;
use codex_code_mode::CodeModeSessionProvider;
use codex_code_mode::CodeModeSessionProviderFuture;
use codex_code_mode::CodeModeSessionResultFuture;
pub use codex_code_mode::ProcessOwnedGrpcCodeModeSessionProvider;

/// Only wraps Core's built-in providers; injected providers own their session settings.
pub(crate) struct LocalServerOutputProvider {
    pub(crate) inner: Arc<dyn CodeModeSessionProvider>,
}

impl CodeModeSessionProvider for LocalServerOutputProvider {
    fn preview<'a>(
        &'a self,
        source: String,
        stored_values: Option<codex_code_mode::grpc::StoredValuesSnapshot>,
        fs: &'a mut dyn CodeModePreviewFs,
    ) -> CodeModeSessionResultFuture<'a, ()> {
        self.inner.preview(source, stored_values, fs)
    }

    fn availability(&self) -> Result<(), String> {
        self.inner.availability()
    }

    fn sample_process_metrics(
        &self,
    ) -> CodeModeSessionResultFuture<'_, CodeModeProcessMetricsSample> {
        self.inner.sample_process_metrics()
    }

    fn create_session(&self) -> CodeModeSessionProviderFuture<'_> {
        self.create_session_with_limits(CodeModeSessionCellExecutionLimits::default())
    }

    fn default_session_options(&self) -> CodeModeSessionOptions {
        CodeModeSessionOptions {
            report_helpers: true,
            output_truncation: CodeModeOutputTruncation::Server,
            ..CodeModeSessionOptions::default()
        }
    }

    fn create_session_with_limits<'a>(
        &'a self,
        limits: CodeModeSessionCellExecutionLimits,
    ) -> CodeModeSessionProviderFuture<'a> {
        self.inner
            .create_session_with_options(CodeModeSessionOptions {
                cell_execution_limits: limits,
                ..self.default_session_options()
            })
    }

    fn create_session_with_options<'a>(
        &'a self,
        options: CodeModeSessionOptions,
    ) -> CodeModeSessionProviderFuture<'a> {
        self.inner.create_session_with_options(options)
    }
}

#[cfg(test)]
#[path = "code_mode_host_tests.rs"]
mod tests;
