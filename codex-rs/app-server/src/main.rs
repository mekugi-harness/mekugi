#![recursion_limit = "256"]

mod answer_ui_worker;
#[cfg(unix)]
mod auth_cli;

use clap::Parser;
use codex_app_server::AppServerCodeModeHostArgs;
use codex_app_server::AppServerRuntimeOptions;
use codex_app_server::AppServerTransport;
use codex_app_server::CODE_MODE_MCP_TOKEN_ENV;
use codex_app_server::CodeModeMcpConfig;
use codex_app_server::PluginMcpLaunchArgs;
#[cfg(debug_assertions)]
use codex_app_server::PluginStartupTasks;
use codex_app_server::run_code_mode_mcp;
use codex_app_server::run_main_with_transport_options;
use codex_arg0::Arg0DispatchPaths;
use codex_arg0::arg0_dispatch_or_else;
use codex_config::LoaderOverrides;
use codex_protocol::protocol::SessionSource;
use codex_utils_cli::CliConfigOverrides;
use codex_websocket_auth::WebsocketAuthArgs;
use std::path::PathBuf;

#[cfg(all(
    target_os = "linux",
    any(target_env = "musl", target_env = "gnu"),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[cfg(all(
    target_os = "linux",
    any(target_env = "musl", target_env = "gnu"),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[unsafe(export_name = "_rjem_malloc_conf")]
pub static MALLOC_CONF: &[u8] = b"background_thread:true,dirty_decay_ms:5000,muzzy_decay_ms:5000\0";

// Debug-only test hook: lets integration tests point the server at a temporary
// managed config file without writing to /etc.
#[cfg(debug_assertions)]
const MANAGED_CONFIG_PATH_ENV_VAR: &str = "CODEX_APP_SERVER_MANAGED_CONFIG_PATH";
#[cfg(debug_assertions)]
const DISABLE_MANAGED_CONFIG_ENV_VAR: &str = "CODEX_APP_SERVER_DISABLE_MANAGED_CONFIG";

#[derive(Debug, Parser)]
#[command(name = "mekugi-app-server", version)]
struct AppServerArgs {
    /// Load frozen cloud skills from a JSON snapshot instead of a live skill service.
    #[arg(long, value_name = "PATH")]
    cloud_skills_snapshot: Option<PathBuf>,
    #[command(flatten)]
    config_overrides: CliConfigOverrides,

    #[command(flatten)]
    code_mode_host: AppServerCodeModeHostArgs,

    /// Transport endpoint URL. Supported values: `stdio://` (default),
    /// `unix://`, `unix://PATH`, `ws://IP:PORT`, `off`.
    #[arg(
        long = "listen",
        value_name = "URL",
        default_value = AppServerTransport::DEFAULT_LISTEN_URL
    )]
    listen: AppServerTransport,

    /// Session source used to derive product restrictions and metadata.
    #[arg(
        long = "session-source",
        value_name = "SOURCE",
        default_value = "vscode",
        value_parser = SessionSource::from_startup_arg
    )]
    session_source: SessionSource,

    #[command(flatten)]
    auth: WebsocketAuthArgs,

    /// Fail if config.toml contains unknown configuration fields.
    #[arg(long = "strict-config", default_value_t = false)]
    strict_config: bool,

    /// Hidden debug-only test hook used by integration tests that spawn the
    /// production app-server binary.
    #[cfg(debug_assertions)]
    #[arg(long = "disable-plugin-startup-tasks-for-tests", hide = true)]
    disable_plugin_startup_tasks_for_tests: bool,

    /// Enable remote control for this app-server process without changing persistence.
    #[arg(long = "remote-control", hide = true)]
    remote_control: bool,

    /// Save loaded threads during managed daemon shutdown.
    #[arg(long, hide = true)]
    managed_daemon: bool,

    #[command(flatten)]
    plugin_mcp_launch: PluginMcpLaunchArgs,

    /// Serve authenticated requests for live Gemini turns on a private address.
    #[cfg(unix)]
    #[arg(long, value_name = "IP:PORT", conflicts_with_all = ["listen", "code_mode_mcp"])]
    turn_bridge_listen: Option<std::net::SocketAddr>,

    /// Run a localhost Streamable HTTP MCP server exposing Mekugi Code Mode
    /// (`exec`, `wait`, `fs`, `utils`, `figure`) backed by sibling `codex-code-mode-host`.
    #[arg(long = "code-mode-mcp", hide = true)]
    code_mode_mcp: bool,

    #[arg(long, hide = true)]
    answer_ui_worker: bool,

    /// Bind address for `--code-mode-mcp` (defaults to `127.0.0.1:0`).
    #[arg(
        long = "code-mode-mcp-listen",
        value_name = "ADDR",
        default_value = "127.0.0.1:0",
        hide = true
    )]
    code_mode_mcp_listen: String,

    /// Directory where `--code-mode-mcp` stores execution receipts.
    #[arg(long = "code-mode-mcp-figure-dir", value_name = "DIR", hide = true)]
    code_mode_mcp_figure_dir: Option<PathBuf>,

    /// Default workspace directory for `--code-mode-mcp` calls.
    #[arg(long = "code-mode-mcp-workdir", value_name = "DIR", hide = true)]
    code_mode_mcp_workdir: Option<PathBuf>,

    /// Maximum per-call `exec`/`wait` yield window in milliseconds for `--code-mode-mcp`.
    #[arg(long = "code-mode-mcp-max-yield-ms", value_name = "MS", hide = true)]
    code_mode_mcp_max_yield_ms: Option<u64>,

    /// Print standalone `<environment_facts>` XML for `--cwd` (or current dir) and exit.
    #[arg(long = "environment-facts", hide = true)]
    environment_facts: bool,

    /// Print the initial Code Mode workspace context for an ACP session.
    #[arg(
        long = "environment-context",
        hide = true,
        conflicts_with = "environment_facts"
    )]
    environment_context: bool,

    /// Working directory for the environment probes (defaults to current directory).
    #[arg(long = "cwd", value_name = "DIR", hide = true)]
    cwd: Option<PathBuf>,

    /// Print the protected daemon socket path for a rendezvous socket and exit.
    #[arg(long = "protected-socket-path", value_name = "PATH", hide = true)]
    protected_socket_path: Option<PathBuf>,
}

fn main() -> anyhow::Result<()> {
    codex_build_info::initialize!();
    #[cfg(unix)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--auth")) {
        return auth_cli::run();
    }
    let remote_control_disabled = codex_app_server::take_remote_control_disabled_env();
    arg0_dispatch_or_else(move |arg0_paths: Arg0DispatchPaths| async move {
        let AppServerArgs {
            cloud_skills_snapshot,
            config_overrides,
            code_mode_host,
            listen,
            session_source,
            auth,
            strict_config,
            #[cfg(debug_assertions)]
            disable_plugin_startup_tasks_for_tests,
            remote_control,
            managed_daemon,
            plugin_mcp_launch,
            #[cfg(unix)]
            turn_bridge_listen,
            code_mode_mcp,
            answer_ui_worker,
            code_mode_mcp_listen,
            code_mode_mcp_figure_dir,
            code_mode_mcp_workdir,
            code_mode_mcp_max_yield_ms,
            environment_facts,
            environment_context,
            cwd,
            protected_socket_path,
        } = AppServerArgs::parse();
        if let Some(rendezvous_path) = protected_socket_path {
            #[cfg(unix)]
            {
                let path = codex_app_server::protected_socket_path(&rendezvous_path)?;
                println!("{}", path.display());
                return Ok(());
            }
            #[cfg(not(unix))]
            {
                let _ = rendezvous_path;
                anyhow::bail!("--protected-socket-path is only supported on Unix");
            }
        }
        #[cfg(unix)]
        if let Some(addr) = turn_bridge_listen {
            return codex_app_server::run_turn_bridge(addr).await;
        }
        if answer_ui_worker {
            return tokio::task::spawn_blocking(answer_ui_worker::run).await?;
        }
        if environment_facts || environment_context {
            let target_cwd = match cwd {
                Some(dir) => dir,
                None => std::env::current_dir()?,
            };
            if environment_context {
                let xml = codex_app_server::acp_environment_context(&target_cwd).await?;
                println!("{xml}");
            } else {
                let xml =
                    codex_core::context::render_standalone_environment_facts(&target_cwd).await?;
                print!("{xml}");
            }
            return Ok(());
        }
        if code_mode_mcp {
            let default_workdir = code_mode_mcp_workdir
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("/tmp"));
            let figure_dir = code_mode_mcp_figure_dir.unwrap_or_else(|| {
                std::env::var_os("XDG_STATE_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| {
                        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state"))
                    })
                    .unwrap_or_else(std::env::temp_dir)
                    .join("mekugi")
                    .join("acp-figures")
            });
            let token = std::env::var(CODE_MODE_MCP_TOKEN_ENV)
                .ok()
                .filter(|v| !v.is_empty());
            return run_code_mode_mcp(CodeModeMcpConfig {
                listen: code_mode_mcp_listen,
                figure_dir,
                default_workdir,
                token,
                host_program: None,
                max_yield_time_ms: code_mode_mcp_max_yield_ms,
            })
            .await;
        }
        let loader_overrides = if disable_managed_config_from_debug_env() {
            LoaderOverrides::without_managed_config_for_tests()
        } else {
            managed_config_path_from_debug_env()
                .map(LoaderOverrides::with_managed_config_path_for_tests)
                .unwrap_or_default()
        };
        let transport = listen;
        let auth = auth.try_into_settings()?;
        let mut runtime_options = AppServerRuntimeOptions {
            cloud_skills_snapshot,
            code_mode_host_transport: code_mode_host.into(),
            managed_daemon,
            plugin_mcp_launch,
            ..Default::default()
        };
        #[cfg(debug_assertions)]
        if disable_plugin_startup_tasks_for_tests {
            runtime_options.plugin_startup_tasks = PluginStartupTasks::Skip;
        }
        runtime_options.remote_control_startup_mode =
            match (remote_control, remote_control_disabled) {
                (true, _) => codex_app_server::RemoteControlStartupMode::EnabledEphemeral,
                (false, true) => codex_app_server::RemoteControlStartupMode::DisabledEphemeral,
                (false, false) => codex_app_server::RemoteControlStartupMode::ResolvePersisted,
            };

        let exit = run_main_with_transport_options(
            arg0_paths,
            config_overrides,
            loader_overrides,
            strict_config,
            /*default_analytics_enabled*/ false,
            transport,
            session_source,
            auth,
            runtime_options,
        )
        .await?;
        if exit == codex_app_server::AppServerExit::Forced {
            // Runtime teardown can wait forever for blocked rollout I/O.
            std::process::exit(0);
        }
        Ok(())
    })
}

fn disable_managed_config_from_debug_env() -> bool {
    #[cfg(debug_assertions)]
    {
        if let Ok(value) = std::env::var(DISABLE_MANAGED_CONFIG_ENV_VAR) {
            return matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "YES");
        }
    }

    false
}

fn managed_config_path_from_debug_env() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    {
        if let Ok(value) = std::env::var(MANAGED_CONFIG_PATH_ENV_VAR) {
            return if value.is_empty() {
                None
            } else {
                Some(PathBuf::from(value))
            };
        }
    }

    None
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;

#[cfg(test)]
mod agy_agent_tests;
