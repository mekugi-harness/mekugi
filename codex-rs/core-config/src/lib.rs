pub mod config;
pub mod managed_developer_instructions_validation;
pub mod responses_metadata_validation;
pub mod runtime_auth;
pub mod windows_sandbox;

#[cfg(test)]
pub(crate) mod test_support;

pub const MIN_FOREGROUND_WAIT_MS: u64 = 5_000;
pub const DEFAULT_MAX_BACKGROUND_TERMINAL_TIMEOUT_MS: u64 = 300_000;
