//! Resource limits shared by the code-mode host, client, and runtime.

/// Maximum encoded gRPC message size.
pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

/// A speculative operation exceeding this budget defers to real execution.
pub const MAX_PREVIEW_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// Wall time includes cold worker and sandbox helper startup. V8 separately
/// limits active evaluation time, excluding waits for overlay reads.
pub const PREVIEW_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Maximum number of unresolved delegate callbacks allowed per host connection.
pub const MAX_PENDING_DELEGATE_CALLS: usize = 4_096;

/// Callback capacity of clients that do not advertise the larger budget.
pub const LEGACY_MAX_PENDING_DELEGATE_CALLS: usize = 1_024;

/// Maximum aggregate text bytes retained per server-truncated observation.
pub const BOUNDED_OUTPUT_MAX_BYTES: usize = 1024 * 1024;

/// Maximum aggregate inline image bytes retained per server-truncated observation.
pub const BOUNDED_OUTPUT_MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

/// Maximum aggregate encoded audio URL bytes retained per server-truncated observation.
/// Count the whole URL, including the data URL prefix and any base64 payload.
/// This leaves heuristic transport headroom but does not bound the complete response.
pub const BOUNDED_OUTPUT_MAX_AUDIO_BYTES: usize = 62 * 1024 * 1024;

/// Maximum aggregate validated figure JSON bytes retained per observation.
pub const BOUNDED_OUTPUT_MAX_FIGURE_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FigureAdmission {
    count: usize,
    bytes: usize,
}

impl FigureAdmission {
    pub fn admit(&mut self, json: &str) -> bool {
        if self.count >= 16
            || json.len() > crate::MAX_FIGURE_JSON_BYTES
            || json.len() > BOUNDED_OUTPUT_MAX_FIGURE_BYTES - self.bytes
        {
            return false;
        }
        self.count += 1;
        self.bytes += json.len();
        true
    }

    pub fn release(&mut self, json: &str) {
        self.count -= 1;
        self.bytes -= json.len();
    }
}
