use std::collections::HashMap;
use std::time::Duration;

use codex_exec_server_protocol::JSONRPCErrorError;
use codex_utils_path_uri::PathUri;
use codex_utils_pty::Child;
use codex_utils_pty::ChildStdin;
use codex_utils_pty::Command;
#[cfg(target_os = "macos")]
use codex_utils_pty::DescriptorPolicy;
use codex_utils_pty::SpawnFallback;
#[cfg(any(windows, test))]
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;

use crate::ExecServerRuntimeOptions;
use crate::FileSystemSandboxContext;
use crate::fs_helper::CODEX_FS_HELPER_ARG1;
use crate::fs_helper::FsHelperPayload;
use crate::fs_helper::FsHelperRequest;
use crate::fs_helper::FsHelperResponse;
use crate::process_sandbox::PreparedCommand;
use crate::rpc::internal_error;
use crate::rpc::invalid_request;

const FS_HELPER_ENV_ALLOWLIST: &[&str] = &["PATH", "TMPDIR", "TMP", "TEMP"];
const FS_HELPER_EXIT_TIMEOUT: Duration = Duration::from_secs(/*secs*/ 2);
const MAX_FS_HELPER_STDERR_BYTES: u64 = 4096;

#[derive(Clone, Debug)]
pub(crate) struct FileSystemSandboxRunner {
    runtime_paths: ExecServerRuntimeOptions,
    helper_env: HashMap<String, String>,
}

impl FileSystemSandboxRunner {
    pub(crate) fn new(runtime_paths: ExecServerRuntimeOptions) -> Self {
        Self {
            runtime_paths,
            helper_env: helper_env(),
        }
    }

    #[tracing::instrument(name = "fs.sandbox_request", skip_all)]
    pub(crate) async fn run(
        &self,
        sandbox: &FileSystemSandboxContext,
        request: FsHelperRequest,
    ) -> Result<FsHelperPayload, JSONRPCErrorError> {
        let command = self.prepare_command(sandbox).await?;
        let request_json = serde_json::to_vec(&request).map_err(json_error)?;
        run_command(command, request_json).await
    }

    pub(crate) async fn prepare_command(
        &self,
        sandbox: &FileSystemSandboxContext,
    ) -> Result<PreparedCommand, JSONRPCErrorError> {
        self.helper_command(sandbox)
    }

    pub(crate) async fn prepare_agent_command(
        &self,
        sandbox: &FileSystemSandboxContext,
    ) -> Result<PreparedCommand, JSONRPCErrorError> {
        self.helper_command(sandbox)
    }

    fn helper_command(
        &self,
        sandbox: &FileSystemSandboxContext,
    ) -> Result<PreparedCommand, JSONRPCErrorError> {
        let helper = &self.runtime_paths.codex_self_exe;
        // Requests use absolute paths. Start at the filesystem root even if the policy cwd was
        // removed, retaining its drive or share on Windows and handling opaque native paths.
        let helper_cwd = sandbox
            .cwd
            .to_abs_path()
            .map_err(|err| invalid_request(err.to_string()))?
            .ancestors()
            .last()
            .ok_or_else(|| invalid_request("filesystem sandbox cwd has no root".to_string()))?;
        PreparedCommand::native(
            vec![
                helper.as_path().to_string_lossy().into_owned(),
                CODEX_FS_HELPER_ARG1.to_string(),
            ],
            PathUri::from_abs_path(&helper_cwd),
            self.helper_env.clone(),
            None,
        )
        .map_err(io_error)
    }
}

fn helper_env() -> HashMap<String, String> {
    helper_env_from_vars(std::env::vars_os())
}

fn helper_env_from_vars(
    vars: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> HashMap<String, String> {
    vars.into_iter()
        .filter_map(|(key, value)| {
            let key = key.to_string_lossy();
            helper_env_key_is_allowed(&key)
                .then(|| (key.into_owned(), value.to_string_lossy().into_owned()))
        })
        .collect()
}

fn helper_env_key_is_allowed(key: &str) -> bool {
    FS_HELPER_ENV_ALLOWLIST.contains(&key)
        // CoreFoundation consults this before falling back to user lookup during helper startup.
        || (cfg!(target_os = "macos") && key == "__CF_USER_TEXT_ENCODING")
        // MXC needs SystemDrive to resolve platform directories, and SystemRoot and
        // LOCALAPPDATA to create the sandboxed helper process.
        || (cfg!(windows)
            && ["PATH", "SystemDrive", "SystemRoot", "LOCALAPPDATA"]
                .iter()
                .any(|allowed| key.eq_ignore_ascii_case(allowed)))
}

#[tracing::instrument(name = "fs.sandbox_execute", skip_all)]
pub(crate) async fn run_command(
    command: PreparedCommand,
    request_json: Vec<u8>,
) -> Result<FsHelperPayload, JSONRPCErrorError> {
    let mut child = spawn_command(command, ChildStdin::Piped)?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| internal_error("failed to open fs sandbox helper stdin".to_string()))?;

    #[cfg(windows)]
    let mut request_json = request_json;
    #[cfg(windows)]
    request_json.push(b'\n');
    stdin.write_all(&request_json).await.map_err(io_error)?;

    #[cfg(windows)]
    let response = {
        stdin.flush().await.map_err(io_error)?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| internal_error("failed to open fs sandbox helper stdout".to_string()))?;
        let stderr = drain_helper_stderr(&mut child);
        let response = read_helper_response(stdout).await;
        drop(stdin);
        reap_helper_after_response(child, stderr).await?;
        response?
    };

    #[cfg(not(windows))]
    let response = {
        stdin.shutdown().await.map_err(io_error)?;
        drop(stdin);
        wait_for_helper_output(child).await?.stdout
    };

    let response = serde_json::from_slice(&response).map_err(json_error)?;
    match response {
        FsHelperResponse::Ok(payload) => Ok(payload),
        FsHelperResponse::Error(error) => Err(error),
    }
}

#[cfg(any(windows, test))]
pub(crate) async fn read_helper_response(
    stdout: impl tokio::io::AsyncRead + Unpin,
) -> Result<Vec<u8>, JSONRPCErrorError> {
    let mut response = Vec::new();
    let bytes_read = tokio::io::BufReader::new(stdout)
        .read_until(b'\n', &mut response)
        .await
        .map_err(io_error)?;
    if bytes_read == 0 {
        return Err(internal_error(
            "fs sandbox helper closed stdout without responding".to_string(),
        ));
    }
    Ok(response)
}

pub(crate) fn drain_helper_stderr(
    child: &mut Child,
) -> tokio::task::JoinHandle<Result<Vec<u8>, std::io::Error>> {
    let stderr_pipe = child.stderr.take();
    tokio::spawn(async move {
        let mut stderr = Vec::new();
        if let Some(mut stderr_pipe) = stderr_pipe {
            (&mut stderr_pipe)
                .take(MAX_FS_HELPER_STDERR_BYTES)
                .read_to_end(&mut stderr)
                .await?;
            tokio::io::copy(&mut stderr_pipe, &mut tokio::io::sink()).await?;
        }
        Ok::<_, std::io::Error>(stderr)
    })
}

pub(crate) async fn reap_helper_after_response(
    mut child: Child,
    stderr: impl std::future::Future<
        Output = Result<Result<Vec<u8>, std::io::Error>, tokio::task::JoinError>,
    >,
) -> Result<(), JSONRPCErrorError> {
    let (status, stderr) = match tokio::time::timeout(FS_HELPER_EXIT_TIMEOUT, async {
        tokio::try_join!(child.wait(), async {
            stderr.await.map_err(std::io::Error::other)?
        })
    })
    .await
    {
        Ok(result) => result.map_err(io_error)?,
        Err(_) => {
            tokio::time::timeout(FS_HELPER_EXIT_TIMEOUT, child.kill())
                .await
                .map_err(|_| {
                    internal_error("fs sandbox helper did not stop after its response".to_string())
                })?
                .map_err(io_error)?;
            return Ok(());
        }
    };
    if status.success() {
        return Ok(());
    }

    Err(internal_error(format!(
        "fs sandbox helper failed with status {status}: {stderr}",
        stderr = String::from_utf8_lossy(&stderr).trim()
    )))
}

#[cfg(not(windows))]
pub(crate) async fn wait_for_helper_output(
    child: Child,
) -> Result<std::process::Output, JSONRPCErrorError> {
    let output = child.wait_with_output().await.map_err(io_error)?;
    if !output.status.success() {
        return Err(internal_error(format!(
            "fs sandbox helper failed with status {status}: {stderr}",
            status = output.status,
            stderr = String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output)
}

pub(crate) fn spawn_command(
    request: PreparedCommand,
    stdin: ChildStdin,
) -> Result<Child, JSONRPCErrorError> {
    let Some((program, args)) = request.program_and_args() else {
        return Err(invalid_request("fs sandbox command was empty".to_string()));
    };
    let mut command = Command::new(program);
    command.args(args);
    #[cfg(unix)]
    if let Some(arg0) = request.arg0 {
        command.arg0(arg0);
    }
    // TODO(anp): Keep PathUri through the filesystem helper launch boundary.
    let cwd = request.cwd.to_abs_path().map_err(io_error)?;
    command.current_dir(cwd.as_path());
    let mut env = request.env;
    env.retain(|name, _| !codex_protocol::shell_environment::is_non_inheritable_tool_env_var(name));
    command.envs(env);
    command.stdin(stdin);
    // A helper is a known executable: native launch errors must not retry through fork.
    command.fallback(SpawnFallback::ReturnError);
    // macOS cannot receive passed fds with close-on-exec set atomically.
    #[cfg(target_os = "macos")]
    command.descriptor_policy(DescriptorPolicy::Explicit);
    command.spawn().map_err(io_error)
}

pub(crate) fn io_error(err: std::io::Error) -> JSONRPCErrorError {
    internal_error(err.to_string())
}

fn json_error(err: serde_json::Error) -> JSONRPCErrorError {
    internal_error(format!(
        "failed to encode or decode fs sandbox helper message: {err}"
    ))
}

#[cfg(test)]
mod tests {
    use codex_protocol::sandbox::SandboxOverride;
    use std::collections::HashMap;
    use std::ffi::OsString;

    use codex_protocol::models::PermissionProfile;
    use codex_protocol::permissions::FileSystemAccessMode;
    use codex_protocol::permissions::FileSystemPath;
    use codex_protocol::permissions::FileSystemSandboxEntry;
    use codex_protocol::permissions::FileSystemSandboxPolicy;
    use codex_protocol::permissions::FileSystemSpecialPath;
    use codex_protocol::permissions::NetworkSandboxPolicy;
    use codex_utils_absolute_path::AbsolutePathBuf;
    use codex_utils_path_uri::PathUri;
    use pretty_assertions::assert_eq;

    use crate::ExecServerRuntimeOptions;

    use super::FileSystemSandboxRunner;
    use super::helper_env;
    use super::helper_env_from_vars;
    use super::helper_env_key_is_allowed;

    #[test]
    fn helper_env_carries_only_allowlisted_runtime_vars() {
        let env = helper_env();

        let expected = std::env::vars_os()
            .filter_map(|(key, value)| {
                let key = key.to_string_lossy();
                helper_env_key_is_allowed(&key)
                    .then(|| (key.into_owned(), value.to_string_lossy().into_owned()))
            })
            .collect::<HashMap<_, _>>();

        assert_eq!(env, expected);
    }

    #[test]
    fn helper_env_preserves_path_for_system_bwrap_discovery_without_leaking_secrets() {
        let env = helper_env_from_vars(
            [
                ("PATH", "/usr/bin:/bin"),
                ("TMPDIR", "/tmp/codex"),
                ("TMP", "/tmp"),
                ("TEMP", "/tmp"),
                ("HOME", "/home/user"),
                ("OPENAI_API_KEY", "secret"),
                ("HTTPS_PROXY", "http://proxy.example"),
            ]
            .map(|(key, value)| (OsString::from(key), OsString::from(value))),
        );

        assert_eq!(
            env,
            HashMap::from([
                ("PATH".to_string(), "/usr/bin:/bin".to_string()),
                ("TMPDIR".to_string(), "/tmp/codex".to_string()),
                ("TMP".to_string(), "/tmp".to_string()),
                ("TEMP".to_string(), "/tmp".to_string()),
            ])
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn helper_env_preserves_corefoundation_text_encoding() {
        let env = helper_env_from_vars(
            [
                ("__CF_USER_TEXT_ENCODING", "0x1F6:0x0:0x0"),
                ("HOME", "/Users/test"),
            ]
            .map(|(key, value)| (OsString::from(key), OsString::from(value))),
        );

        assert_eq!(
            env,
            HashMap::from([(
                "__CF_USER_TEXT_ENCODING".to_string(),
                "0x1F6:0x0:0x0".to_string(),
            )])
        );
    }

    #[cfg(windows)]
    #[test]
    fn helper_env_preserves_windows_runtime_variables_without_leaking_secrets() {
        let env = helper_env_from_vars(
            [
                ("Path", r"C:\Windows\System32"),
                ("LocalAppData", r"C:\Users\test\AppData\Local"),
                ("SystemDrive", "C:"),
                ("systemROOT", r"C:\Windows"),
                ("PATH_INJECTION", "bad"),
                ("OPENAI_API_KEY", "secret"),
            ]
            .map(|(key, value)| (OsString::from(key), OsString::from(value))),
        );

        assert_eq!(
            env,
            HashMap::from([
                ("Path".to_string(), r"C:\Windows\System32".to_string()),
                (
                    "LocalAppData".to_string(),
                    r"C:\Users\test\AppData\Local".to_string()
                ),
                ("SystemDrive".to_string(), "C:".to_string()),
                ("systemROOT".to_string(), r"C:\Windows".to_string()),
            ])
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_helper_binds_executable_and_workspace_grants() {
        const CHILD: &str = "CODEX_TEST_WINDOWS_HELPER_GRANTS_CHILD";
        if std::env::var_os(CHILD).is_none() {
            // Preparing the token wrapper persists capability SIDs under CODEX_HOME.
            let home = tempfile::tempdir().expect("isolated Codex home");
            let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
                .args([
                    "--exact",
                    "fs_sandbox::tests::windows_helper_binds_executable_and_workspace_grants",
                ])
                .env(CHILD, "1")
                .env("CODEX_HOME", home.path())
                .output()
                .expect("run isolated Windows helper test");
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "isolated helper test: {output:?}"
            );
            return;
        }

        let workspace = tempfile::tempdir().expect("workspace");
        let other = tempfile::tempdir().expect("other workspace");
        let roots = [workspace.path(), other.path()].map(|path| {
            AbsolutePathBuf::from_absolute_path(path.canonicalize().expect("canonical workspace"))
                .expect("absolute workspace")
        });
        let drive = roots[0].ancestors().last().expect("workspace drive");
        // An unused drive also avoids resolving a mapped drive back into the workspace.
        let helper = ('D'..='Z')
            .rev()
            .map(|letter| std::path::PathBuf::from(format!(r"{letter}:\")))
            .find(|root| !root.exists())
            .expect("unused drive for the helper policy")
            .join(r"codex-test-runtime\helper.exe");
        let helper = AbsolutePathBuf::from_absolute_path(helper).expect("helper");
        let helper_dir = helper.parent().expect("helper directory");
        let runtime_paths =
            ExecServerRuntimeOptions::new(helper.to_path_buf()).expect("runtime paths");
        let runner = FileSystemSandboxRunner {
            runtime_paths,
            helper_env: HashMap::new(),
        };
        let policy = restricted_policy(vec![
            special_entry(FileSystemSpecialPath::Root, FileSystemAccessMode::Read),
            special_entry(
                FileSystemSpecialPath::project_roots(/*subpath*/ None),
                FileSystemAccessMode::Write,
            ),
        ]);
        for (grants, policy_cwd, wrapper_roots, writable) in [
            (&roots[..], &roots[0], &roots[..], [true, true]),
            // The wrapper encodes the command's drive root when no write roots were granted.
            (
                &roots[..0],
                &roots[0],
                std::slice::from_ref(&drive),
                [false, false],
            ),
            (&roots[1..], &roots[1], &roots[1..], [false, true]),
        ] {
            let sandbox = crate::FileSystemSandboxContext {
                workspace_roots: grants.iter().map(PathUri::from_abs_path).collect(),
                windows_sandbox_selection:
                    codex_file_system::WindowsSandboxSelection::RestrictedToken,
                ..sandbox_context_with_cwd(&policy, PathUri::from_abs_path(policy_cwd))
            };
            let request = runner
                .sandbox_command(&sandbox)
                .expect("prepare Windows helper");
            let args = &request.command;
            assert_eq!(
                args.windows(2)
                    .filter(|pair| pair[0] == "--workspace-root")
                    .map(|pair| std::path::Path::new(&pair[1]))
                    .collect::<Vec<_>>(),
                wrapper_roots
                    .iter()
                    .map(AbsolutePathBuf::as_path)
                    .collect::<Vec<_>>()
            );
            let profile = args
                .windows(2)
                .find(|pair| pair[0] == "--permission-profile")
                .expect("serialized helper policy");
            let profile: PermissionProfile =
                serde_json::from_str(&profile[1]).expect("helper policy");
            let fs = profile.file_system_sandbox_policy();
            assert_eq!(
                roots
                    .each_ref()
                    .map(|root| fs.can_write_local_path_with_cwd(root, policy_cwd)),
                writable
            );
            assert_eq!(
                fs.resolve_access_for_local_path_with_cwd(&helper, policy_cwd),
                FileSystemAccessMode::Read
            );
            assert!(!fs.can_read_local_path_with_cwd(&helper_dir, policy_cwd));
            assert!(
                !fs.can_read_local_path_with_cwd(&helper_dir.join("credentials.json"), policy_cwd)
            );
        }
    }

    fn restricted_policy(entries: Vec<FileSystemSandboxEntry>) -> FileSystemSandboxPolicy {
        FileSystemSandboxPolicy::restricted(entries)
    }

    fn sandbox_context_with_cwd(
        policy: &FileSystemSandboxPolicy,
        cwd: PathUri,
    ) -> crate::FileSystemSandboxContext {
        codex_file_system::FileSystemSandboxContext::from_permission_profile(
            PermissionProfile::from_runtime_permissions(policy, NetworkSandboxPolicy::Restricted),
            cwd,
        )
    }

    fn path_entry(path: AbsolutePathBuf, access: FileSystemAccessMode) -> FileSystemSandboxEntry {
        FileSystemSandboxEntry {
            path: path.into(),
            access,
            missing_path_behavior: None,
        }
    }

    fn special_entry(
        value: FileSystemSpecialPath,
        access: FileSystemAccessMode,
    ) -> FileSystemSandboxEntry {
        FileSystemSandboxEntry {
            path: FileSystemPath::Special { value },
            access,
            missing_path_behavior: None,
        }
    }
}
