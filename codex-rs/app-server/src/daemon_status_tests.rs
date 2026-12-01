use super::*;
use pretty_assertions::assert_eq;
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

#[test]
fn captured_identities_stay_pinned_after_atomic_binary_replacement() {
    let temp = tempfile::tempdir().expect("create tempdir");
    let server_path = temp.path().join("mekugi-app-server");
    let host_path = temp.path().join(CODE_MODE_HOST_EXECUTABLE_NAME);
    std::fs::write(&server_path, b"server-v1").expect("write server v1");
    std::fs::write(&host_path, b"host-v1").expect("write host v1");

    let status = DaemonRuntimeStatus::capture_from_executable(
        /*managed_daemon*/ true,
        Some(&server_path),
    );
    let initial = status.snapshot();
    assert_eq!(initial.pid, std::process::id());
    assert!(initial.managed_daemon);
    assert!(!initial.draining);
    assert_eq!(initial.connections, 0);
    assert_eq!(initial.running_turns, 0);
    assert_eq!(initial.active_admissions, 0);

    let initial_server = initial
        .server_executable
        .clone()
        .expect("server executable identity");
    let initial_host = initial
        .code_mode_host_executable
        .clone()
        .expect("code-mode host executable identity");
    assert_eq!(initial_server.size, 9);
    assert_eq!(initial_host.size, 7);

    // Atomically replace both binaries on disk; the running daemon must retain
    // its startup identities so callers detect staleness.
    let server_next = temp.path().join("mekugi-app-server.next");
    let host_next = temp.path().join("codex-code-mode-host.next");
    std::fs::write(&server_next, b"server-v2-longer").expect("write server v2");
    std::fs::write(&host_next, b"host-v2-longer").expect("write host v2");
    std::fs::rename(&server_next, &server_path).expect("replace server");
    std::fs::rename(&host_next, &host_path).expect("replace host");

    let after_replace = status.snapshot();
    assert_eq!(after_replace.server_executable, Some(initial_server));
    assert_eq!(after_replace.code_mode_host_executable, Some(initial_host));
    assert_ne!(
        DaemonExecutableIdentity::from_path(&server_path),
        after_replace.server_executable
    );
    assert_ne!(
        DaemonExecutableIdentity::from_path(&host_path),
        after_replace.code_mode_host_executable
    );
}

#[cfg(unix)]
#[tokio::test]
async fn unix_control_socket_serves_daemon_status_without_counting_probe() {
    let temp = tempfile::tempdir().expect("create tempdir");
    let server_path = temp.path().join("mekugi-app-server");
    std::fs::write(&server_path, b"server").expect("write server");

    let socket_dir = temp.path().join("control");
    std::fs::create_dir_all(&socket_dir).expect("create control dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&socket_dir, std::fs::Permissions::from_mode(0o700))
            .expect("chmod control dir");
    }
    let socket_path = codex_utils_absolute_path::AbsolutePathBuf::from_absolute_path(
        socket_dir.join("app-server-control.sock"),
    )
    .expect("socket path");

    let status = Arc::new(DaemonRuntimeStatus::capture_from_executable(
        /*managed_daemon*/ true,
        Some(&server_path),
    ));
    let (turns_tx, turns_rx) = watch::channel(0_usize);
    let (admissions_tx, admissions_rx) = watch::channel(0_usize);
    status.attach_turn_watchers(turns_rx, admissions_rx);

    let (transport_tx, mut transport_rx) = mpsc::channel(8);
    let shutdown = CancellationToken::new();
    let handle = crate::transport::start_control_socket_acceptor_with_http_router(
        socket_path.clone(),
        transport_tx,
        shutdown.clone(),
        crate::transport::DaemonShutdownAccess::Disabled,
        codex_app_server_transport::WebSocketCompression::Plain,
        Some(crate::http_resources::router(
            Arc::new(OnceLock::new()),
            Arc::clone(&status),
        )),
    )
    .await
    .expect("start unix control socket");

    async fn fetch_status(path: &Path) -> DaemonStatusSnapshot {
        let mut stream = codex_uds::UnixStream::connect(path)
            .await
            .expect("connect unix control socket");
        stream
            .write_all(
                b"GET /daemon/status HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            )
            .await
            .expect("write HTTP request");
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.expect("read response");
        let response = String::from_utf8(raw).expect("utf8 response");
        assert!(
            response.starts_with("HTTP/1.1 200 OK\r\n"),
            "unexpected status line: {response}"
        );
        let (_, body) = response
            .split_once("\r\n\r\n")
            .expect("HTTP header/body separator");
        serde_json::from_str(body).expect("parse DaemonStatusSnapshot")
    }

    let idle = fetch_status(socket_path.as_path()).await;
    assert_eq!(idle.pid, std::process::id());
    assert!(idle.managed_daemon);
    assert!(!idle.draining);
    assert_eq!(idle.connections, 0);
    assert_eq!(idle.running_turns, 0);
    assert_eq!(idle.active_admissions, 0);
    // HTTP status probe must not emit ConnectionOpened on the transport channel.
    assert!(transport_rx.try_recv().is_err());

    status.set_connections(2);
    turns_tx.send(1).expect("send running turns");
    admissions_tx.send(3).expect("send active admissions");
    status.mark_draining();

    let busy = fetch_status(socket_path.as_path()).await;
    assert_eq!(busy.connections, 2);
    assert_eq!(busy.running_turns, 1);
    assert_eq!(busy.active_admissions, 3);
    assert!(busy.draining);

    shutdown.cancel();
    handle.await.expect("shutdown control socket acceptor");
}
