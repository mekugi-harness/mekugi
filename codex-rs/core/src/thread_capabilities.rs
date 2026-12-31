//! Provider-scoped thread capability queries.

use codex_app_server_protocol::ThreadCapabilities;
use codex_protocol::error::CodexErr;
use codex_protocol::error::Result;

pub fn for_provider(provider: &str) -> Option<ThreadCapabilities> {
    crate::gemini::capabilities(provider)
}

pub fn supports_side_thread(provider: &str) -> bool {
    for_provider(provider).is_none_or(|cap| cap.side_thread)
}

pub fn ensure_side_thread_supported(provider: &str) -> Result<()> {
    if supports_side_thread(provider) {
        return Ok(());
    }
    Err(CodexErr::InvalidRequest(format!(
        "Side threads are not supported for provider `{provider}`."
    )))
}
