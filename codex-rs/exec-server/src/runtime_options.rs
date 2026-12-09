//! Executor-local paths and startup settings used when preparing execution.

use std::path::PathBuf;

use codex_utils_absolute_path::AbsolutePathBuf;

/// Paths and settings initialized when creating an executor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecServerRuntimeOptions {
    /// Stable path to the Codex executable used to launch hidden helper modes.
    pub codex_self_exe: AbsolutePathBuf,
    /// Trusted startup routing; request policy still controls destination access.
    pub proxy_private_ips_via_upstream: bool,
    /// Mandatory next hop for opaque SOCKS TCP when set by provisioning.
    pub tcp_upstream_proxy: Option<codex_network_proxy::TcpUpstreamProxy>,
}

impl ExecServerRuntimeOptions {
    pub fn from_optional_paths(codex_self_exe: Option<PathBuf>) -> std::io::Result<Self> {
        let codex_self_exe = codex_self_exe.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Codex executable path is not configured",
            )
        })?;
        Self::new(codex_self_exe)
    }

    pub fn new(codex_self_exe: PathBuf) -> std::io::Result<Self> {
        Ok(Self {
            proxy_private_ips_via_upstream: false,
            tcp_upstream_proxy: None,
            codex_self_exe: absolute_path(codex_self_exe)?,
        })
    }

    /// Routes permitted private IPs through the executor's configured upstream proxy.
    pub fn with_proxy_private_ips_via_upstream(mut self, enabled: bool) -> Self {
        self.proxy_private_ips_via_upstream = enabled;
        self
    }
}

fn absolute_path(path: PathBuf) -> std::io::Result<AbsolutePathBuf> {
    AbsolutePathBuf::from_absolute_path(path.as_path())
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))
}
