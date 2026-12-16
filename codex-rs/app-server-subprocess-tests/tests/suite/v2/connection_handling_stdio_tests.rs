//! Stdio shutdown cleans up owned commands and bounds teardown when I/O stalls.

use anyhow::Context;
use anyhow::Result;
use app_test_support::DEFAULT_APP_SERVER_TEST_ARGS;
use app_test_support::TestAppServer;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use codex_app_server_protocol::CommandExecParams;
use codex_app_server_protocol::FsReadFileParams;
use codex_app_server_protocol::FsWriteFileParams;
use codex_app_server_protocol::JSONRPCMessage;
use codex_app_server_protocol::RequestId;
use codex_app_server_transport::TransportEvent;
use codex_app_server_transport::start_stdio_connection;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_cargo_bin::cargo_bin;
use core_test_support::skip_if_remote;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::process::Command;
use std::process::Stdio;
use std::time::Instant;
use tempfile::TempDir;
use test_case::test_case;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::net::unix::pipe;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio::time::Duration;
use tokio::time::sleep;
use tokio::time::timeout;

#[tokio::test]
async fn stdio_sigterm_exits_with_open_pipes() -> Result<()> {
    let mut app = TestAppServer::builder().build_initialized().await?;

    app.send_sigterm()?;
    // wait_for_exit leaves both pipes open and does not drain stdout. Success catches an
    // unhandled SIGTERM, which exits before any cleanup can run.
    let status = timeout(Duration::from_secs(10), app.wait_for_exit())
        .await
        .context("app-server did not exit after SIGTERM")??;
    assert!(
        status.success(),
        "app-server did not exit cleanly: {status}"
    );
    Ok(())
}

#[tokio::test]
async fn stdio_sigterm_times_out_with_blocked_stderr() -> Result<()> {
    // TestAppServer drains stderr, so keep this subprocess's stderr pipe unread.
    let codex_home = TempDir::new()?;
    let mut process = tokio::process::Command::new(cargo_bin("mekugi-app-server")?)
        .args(DEFAULT_APP_SERVER_TEST_ARGS)
        .env("CODEX_HOME", codex_home.path())
        .env(
            "CODEX_APP_SERVER_MANAGED_CONFIG_PATH",
            codex_home.path().join("managed_config.toml"),
        )
        .env("RUST_LOG", "codex_app_server_transport=error")
        .current_dir(codex_home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = process.stdin.take().context("app-server has no stdin")?;
    let mut stdout =
        BufReader::new(process.stdout.take().context("app-server has no stdout")?).lines();
    let initialize = json!({
        "id": 1,
        "method": "initialize",
        "params": { "clientInfo": { "name": "stdio-stderr-test", "version": "1" } }
    });
    stdin
        .write_all(format!("{initialize}\n").as_bytes())
        .await?;
    let response = timeout(Duration::from_secs(10), stdout.next_line())
        .await??
        .context("app-server did not initialize")?;
    assert!(matches!(
        serde_json::from_str::<JSONRPCMessage>(&response)?,
        JSONRPCMessage::Response(_)
    ));

    // Invalid JSON logs synchronously in the reader. Fill stderr until the
    // transport stops consuming stdin, then keep all three pipes open.
    let invalid_input = b"{\n".repeat(1024 * 1024);
    assert!(
        timeout(Duration::from_secs(2), stdin.write_all(&invalid_input))
            .await
            .is_err(),
        "expected unread stderr to block the transport"
    );
    let signalled_at = Instant::now();
    let status = Command::new("kill")
        .arg("-TERM")
        .arg(process.id().context("app-server has no pid")?.to_string())
        .status()?;
    assert!(status.success(), "failed to signal app-server: {status}");
    let status = timeout(Duration::from_secs(55), process.wait())
        .await
        .context("blocked stderr prevented SIGTERM shutdown")??;
    assert_eq!(status.code(), Some(1));
    assert!(signalled_at.elapsed() >= Duration::from_secs(45));
    drop(stdin);
    Ok(())
}

#[test_case(Shutdown::Sigterm; "sigterm")]
#[test_case(Shutdown::Eof; "eof")]
#[tokio::test]
async fn stdio_shutdown_after_rejected_fifo_write(shutdown: Shutdown) -> Result<()> {
    let codex_home = TempDir::new()?;
    let path = codex_home.path().join("named-pipe");
    let status = Command::new("mkfifo").arg(&path).status()?;
    assert!(status.success(), "failed to create FIFO: {status}");
    // Keep a receiver open so the write is refused for its file type rather than for lack of a reader.
    let _reader = pipe::OpenOptions::new().open_receiver(&path)?;
    let mut app = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .without_auto_env()
        .build_initialized()
        .await?;
    let id = app
        .send_fs_write_file_request(FsWriteFileParams {
            path: AbsolutePathBuf::try_from(path)?,
            data_base64: STANDARD.encode(b"x"),
        })
        .await?;
    let error = timeout(
        Duration::from_secs(10),
        app.read_stream_until_error_message(RequestId::Integer(id)),
    )
    .await??;
    assert!(error.error.message.contains("is not a file"), "{error:?}");

    let status = match shutdown {
        Shutdown::Eof => timeout(Duration::from_secs(10), app.shutdown_gracefully()).await??,
        Shutdown::Sigterm => {
            app.send_sigterm()?;
            timeout(Duration::from_secs(10), app.wait_for_exit()).await??
        }
    };
    assert!(
        status.success(),
        "app-server did not exit cleanly: {status}"
    );
    Ok(())
}

#[tokio::test]
async fn stdio_sigterm_preserves_the_deadline_started_by_eof() -> Result<()> {
    let (_, module) = module_path!()
        .split_once("::")
        .context("missing test module")?;
    let fixture = format!("{module}::stdio_watchdog_fixture");
    let mut child = tokio::process::Command::new(std::env::current_exe()?)
        .args(["--exact", &fixture, "--ignored", "--nocapture"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut output = BufReader::new(child.stderr.take().context("fixture has no stderr")?).lines();
    wait_for_fixture_marker(&mut output, "watchdog fixture connected").await?;
    let eof_at = Instant::now();
    drop(child.stdin.take().context("fixture has no stdin")?);
    wait_for_fixture_marker(&mut output, "watchdog fixture observed EOF").await?;
    sleep(Duration::from_secs(10)).await;
    let status = Command::new("kill")
        .arg("-TERM")
        .arg(child.id().context("fixture has no pid")?.to_string())
        .status()?;
    assert!(
        status.success(),
        "failed to signal watchdog fixture: {status}"
    );
    wait_for_fixture_marker(&mut output, "watchdog fixture observed SIGTERM").await?;

    let remaining = Duration::from_secs(52).saturating_sub(eof_at.elapsed());
    let status = timeout(remaining, child.wait())
        .await
        .context("SIGTERM extended the deadline already started by EOF")??;
    assert_eq!(status.code(), Some(1));
    assert!(eof_at.elapsed() >= Duration::from_secs(45));
    Ok(())
}

async fn wait_for_fixture_marker(
    output: &mut tokio::io::Lines<BufReader<tokio::process::ChildStderr>>,
    marker: &str,
) -> Result<()> {
    timeout(Duration::from_secs(5), async {
        while let Some(line) = output.next_line().await? {
            if line == marker {
                return Ok(());
            }
        }
        anyhow::bail!("fixture exited before {marker}")
    })
    .await
    .with_context(|| format!("waiting for {marker}"))?
}

#[tokio::test]
#[ignore = "child fixture launched by stdio_sigterm_preserves_the_deadline_started_by_eof"]
async fn stdio_watchdog_fixture() -> Result<()> {
    let (events_tx, mut events_rx) = mpsc::channel(4);
    let (initialize_tx, _initialize_rx) = oneshot::channel();
    let _transport = start_stdio_connection(events_tx, initialize_tx, true).await?;
    let Some(TransportEvent::ConnectionOpened { writer, .. }) = events_rx.recv().await else {
        anyhow::bail!("expected stdio connection");
    };
    // Stdio transport holds stdout open. Use the independent test marker stream.
    eprintln!("watchdog fixture connected");
    for trigger in ["EOF", "SIGTERM"] {
        let Some(TransportEvent::ConnectionClosed { .. }) = events_rx.recv().await else {
            anyhow::bail!("expected stdio shutdown");
        };
        eprintln!("watchdog fixture observed {trigger}");
    }
    // Keep the transport open without blocked I/O or a production test switch.
    sleep(Duration::from_secs(55)).await;
    drop(writer);
    anyhow::bail!("stdio watchdog did not exit")
}

#[derive(Clone, Copy)]
enum Shutdown {
    Eof,
    Sigterm,
}

#[test_case(Shutdown::Eof; "eof")]
#[test_case(Shutdown::Sigterm; "sigterm")]
#[tokio::test]
async fn stdio_shutdown_terminates_commands_and_children(shutdown: Shutdown) -> Result<()> {
    skip_if_remote!(
        Ok(()),
        "asserts that processes owned by the local app-server exit"
    );
    let workspace = TempDir::new()?;
    let mut app = TestAppServer::builder().build_initialized().await?;

    let script = r#"sleep 120 & child=$!; printf '%s %s\n' "$$" "$child" > pids; wait "$child""#;
    app.send_command_exec_request(CommandExecParams {
        command: vec!["/bin/sh".to_string(), "-c".to_string(), script.to_string()],
        process_id: Some("shutdown-test".to_string()),
        tty: false,
        stream_stdin: false,
        stream_stdout_stderr: true,
        output_bytes_cap: None,
        disable_output_cap: false,
        disable_timeout: true,
        timeout_ms: None,
        cwd: Some(workspace.path().to_path_buf()),
        env: None,
        size: None,
    })
    .await?;

    let mut children = ProcessCleanup(Vec::new());
    timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(pids) = tokio::fs::read_to_string(workspace.path().join("pids")).await {
                let pids = pids
                    .split_whitespace()
                    .map(str::parse::<u32>)
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                if pids.len() == 2 {
                    children.0 = pids;
                    break;
                }
            }
            sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("command did not start")??;
    children.0.sort_unstable();
    assert_eq!(running_process_ids(&children.0)?, children.0);

    if matches!(shutdown, Shutdown::Sigterm) {
        let path = workspace.path().join("large-response");
        std::fs::write(&path, vec![b'x'; 1024 * 1024])?;
        app.send_fs_read_file_request(FsReadFileParams {
            path: AbsolutePathBuf::try_from(path)?,
        })
        .await?;
        timeout(Duration::from_secs(10), async {
            while !String::from_utf8_lossy(app.peek_stdout().await?).contains("dataBase64") {
                app.read_next_message().await?;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await
        .context("large response did not start")??;
        // Leave the response unread so stdout remains blocked during shutdown.
    }

    let status = match shutdown {
        Shutdown::Eof => timeout(Duration::from_secs(10), app.shutdown_gracefully()).await??,
        Shutdown::Sigterm => {
            app.send_sigterm()?;
            timeout(Duration::from_secs(10), app.wait_for_exit())
                .await
                .context("app-server did not exit after SIGTERM")??
        }
    };
    assert!(
        status.success(),
        "app-server did not exit cleanly: {status}"
    );

    timeout(Duration::from_secs(5), async {
        loop {
            if running_process_ids(&children.0)?.is_empty() {
                children.0.clear();
                return Ok::<_, anyhow::Error>(());
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("command or its child survived app-server shutdown")??;
    Ok(())
}

fn running_process_ids(pids: &[u32]) -> Result<Vec<u32>> {
    let output = Command::new("ps")
        .args(["-o", "pid=,stat=", "-p"])
        .arg(
            pids.iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(","),
        )
        .output()?;
    anyhow::ensure!(
        output.status.success() || output.status.code() == Some(1),
        "ps failed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let mut running = Vec::new();
    for line in String::from_utf8(output.stdout)?.lines() {
        let mut fields = line.split_whitespace();
        let pid = fields.next().context("missing process id")?.parse()?;
        let state = fields.next().context("missing process state")?;
        // An orphaned zombie has exited but may not yet have been reaped
        // by init (notably in Linux test containers).
        if !state.starts_with('Z') {
            running.push(pid);
        }
    }
    running.sort_unstable();
    Ok(running)
}

struct ProcessCleanup(Vec<u32>);

impl Drop for ProcessCleanup {
    fn drop(&mut self) {
        for pid in &self.0 {
            let _ = Command::new("kill")
                .arg("-KILL")
                .arg(pid.to_string())
                .output();
        }
    }
}
