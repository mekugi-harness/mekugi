//! Control socket startup, guarded rendezvous paths, and WebSocket acceptance.

use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::io::Result as IoResult;
use std::path::Path;

use super::ConnectionOrigin;
use super::TransportEvent;
use crate::transport::websocket::MAX_DECOMPRESSED_MESSAGE_SIZE;
use crate::transport::websocket::run_websocket_connection_with_origin;
use crate::websocket_compression::WEBSOCKET_COMPRESSION_HEADER;
use crate::websocket_compression::WebSocketCompression;
use crate::websocket_compression::ZSTD_STREAM_PROTOCOL;
use axum::Router;
use axum::extract::State;
use axum::extract::ws::Message as AxumWebSocketMessage;
use axum::extract::ws::WebSocket as AxumWebSocket;
use axum::extract::ws::WebSocketUpgrade;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::any;
use axum::routing::get;
use axum::routing::post;
use codex_uds::UnixListener;
use codex_uds::UnixStream;
use codex_utils_absolute_path::AbsolutePathBuf;
use futures::StreamExt;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Duration;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_util::sync::CancellationToken;
use tracing::error;
use tracing::info;
use tracing::warn;

#[cfg(unix)]
const CONTROL_SOCKET_MODE: u32 = 0o600;
// Advertise the effective incoming cap for single-frame messages so clients can
// reject oversized requests before the socket closes.
const MAX_UNFRAGMENTED_MESSAGE_BYTES_HEADER: &str =
    "x-codex-websocket-max-unfragmented-message-bytes";
/// Restricted remote-human WebSocket control endpoint served on the private Unix socket.
pub const REMOTE_HUMAN_CONTROL_PATH: &str = "/api/control";
/// WebSocket subprotocol negotiated with the remote-human connector and browser UI.
pub const REMOTE_HUMAN_SUBPROTOCOL: &str = "mekugi.control.v9";

#[derive(Clone, Copy)]
pub enum DaemonShutdownAccess {
    Disabled,
    Managed,
}

pub async fn start_control_socket_acceptor(
    socket_path: AbsolutePathBuf,
    transport_event_tx: mpsc::Sender<TransportEvent>,
    shutdown_token: CancellationToken,
    daemon_shutdown_access: DaemonShutdownAccess,
    compression: WebSocketCompression,
) -> IoResult<JoinHandle<()>> {
    start_control_socket_acceptor_with_http_router(
        socket_path,
        transport_event_tx,
        shutdown_token,
        daemon_shutdown_access,
        compression,
        /*http_router*/ None,
    )
    .await
}

pub async fn start_control_socket_acceptor_with_http_router(
    socket_path: AbsolutePathBuf,
    transport_event_tx: mpsc::Sender<TransportEvent>,
    shutdown_token: CancellationToken,
    daemon_shutdown_access: DaemonShutdownAccess,
    compression: WebSocketCompression,
    http_router: Option<Router>,
) -> IoResult<JoinHandle<()>> {
    let (listener, socket_guard) = bind_private_daemon_socket(socket_path.as_path()).await?;
    info!(
        socket_path = %socket_guard.socket_path.display(),
        "app-server control socket listening"
    );

    Ok(tokio::spawn(run_control_socket_acceptor(
        listener,
        transport_event_tx,
        shutdown_token,
        socket_guard,
        daemon_shutdown_access,
        compression,
        http_router,
    )))
}

/// Binds a private daemon socket, retaining its advertised path as a rendezvous
/// alias on Unix. Keep the guard alive for as long as the listener is in use.
pub async fn bind_private_daemon_socket(
    socket_path: &Path,
) -> IoResult<(UnixListener, DaemonSocketFileGuard)> {
    let socket_path = AbsolutePathBuf::from_absolute_path(socket_path)?;
    #[cfg(unix)]
    let (socket_path, rendezvous_path, mut startup_lock) = {
        use std::os::unix::fs::MetadataExt;

        if let Some(parent) = socket_path.as_path().parent() {
            // The advertised path is only an alias; preserve existing parents.
            match tokio::fs::DirBuilder::new()
                .mode(0o700)
                .create(parent)
                .await
            {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            let metadata = std::fs::metadata(parent)?;
            if !metadata.is_dir()
                || (metadata.uid() != 0 && metadata.uid() != unsafe { libc::geteuid() })
                || (metadata.mode() & 0o022 != 0 && metadata.mode() & 0o1000 == 0)
            {
                return Err(std::io::Error::new(
                    ErrorKind::PermissionDenied,
                    "socket parent must be owned by the user or root and prevent other users from replacing socket entries",
                ));
            }
        }
        codex_uds::prepare_shared_daemon_socket_directory()?;
        let physical_path = protected_socket_path(socket_path.as_path())?;
        let lock = acquire_removable_app_server_startup_lock(
            AbsolutePathBuf::from_absolute_path_checked(physical_path.with_extension("lock"))?,
        )
        .await?;
        prepare_control_socket_path(socket_path.as_path()).await?;
        (
            AbsolutePathBuf::from_absolute_path_checked(physical_path)?,
            socket_path,
            lock,
        )
    };
    #[cfg(windows)]
    let (socket_path, directory_guard) = {
        if let Some(parent) = socket_path.as_path().parent() {
            codex_uds::prepare_private_socket_directory(parent).await?;
        }
        let (path, guard) = codex_uds::validate_private_socket_path(socket_path.as_path())?;
        (AbsolutePathBuf::from_absolute_path_checked(path)?, guard)
    };
    prepare_control_socket_path(socket_path.as_path()).await?;
    let listener = UnixListener::bind(socket_path.as_path()).await?;
    #[cfg(unix)]
    {
        startup_lock.remove_on_drop = true;
    }
    let socket_guard = DaemonSocketFileGuard {
        socket_path,
        #[cfg(unix)]
        rendezvous_path,
        #[cfg(unix)]
        _startup_lock: startup_lock,
        #[cfg(windows)]
        _directory_guard: directory_guard,
    };
    set_control_socket_permissions(socket_guard.socket_path.as_path()).await?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        socket_guard.socket_path.as_path(),
        socket_guard.rendezvous_path.as_path(),
    )?;
    #[cfg(unix)]
    socket_guard._startup_lock._file.unlock()?;
    Ok((listener, socket_guard))
}

#[derive(Clone)]
struct ControlSocketState {
    transport_event_tx: mpsc::Sender<TransportEvent>,
    daemon_shutdown_access: DaemonShutdownAccess,
    compression: WebSocketCompression,
}

struct ControlSocketListener(UnixListener);

impl axum::serve::Listener for ControlSocketListener {
    type Io = UnixStream;
    type Addr = ();

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.0.accept().await {
                Ok(stream) => return (stream, ()),
                Err(err) => {
                    if matches!(
                        err.kind(),
                        ErrorKind::ConnectionAborted
                            | ErrorKind::ConnectionReset
                            | ErrorKind::Interrupted
                    ) {
                        warn!("recoverable control socket accept error: {err}");
                        continue;
                    }
                    error!("control socket accept error: {err}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> IoResult<Self::Addr> {
        Ok(())
    }
}

fn default_max_unfragmented_message_bytes() -> Option<usize> {
    let websocket_config = WebSocketConfig::default();
    [
        websocket_config.max_frame_size,
        websocket_config.max_message_size,
    ]
    .into_iter()
    .flatten()
    .min()
}

async fn daemon_shutdown_handler(
    websocket: WebSocketUpgrade,
    State(state): State<ControlSocketState>,
) -> impl IntoResponse {
    if !matches!(state.daemon_shutdown_access, DaemonShutdownAccess::Managed) {
        return (StatusCode::FORBIDDEN, "unmanaged server").into_response();
    }
    websocket
        .on_upgrade(move |stream| run_daemon_shutdown(stream, state.transport_event_tx))
        .into_response()
}

#[tracing::instrument(skip_all)]
async fn drain_if_idle_handler(
    axum::extract::Path(pid): axum::extract::Path<u32>,
    State(state): State<ControlSocketState>,
) -> StatusCode {
    if pid != std::process::id() {
        return StatusCode::CONFLICT;
    }
    let (reply, result) = tokio::sync::oneshot::channel();
    if state
        .transport_event_tx
        .send(TransportEvent::DrainIfIdle { reply })
        .await
        .is_err()
    {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    match result.await {
        Ok(true) => StatusCode::NO_CONTENT,
        Ok(false) => StatusCode::CONFLICT,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

fn negotiate_compression(
    configured: WebSocketCompression,
    headers: &HeaderMap,
) -> WebSocketCompression {
    if configured == WebSocketCompression::Zstd
        && headers
            .get(WEBSOCKET_COMPRESSION_HEADER)
            .is_some_and(|value| value == ZSTD_STREAM_PROTOCOL)
    {
        WebSocketCompression::Zstd
    } else {
        WebSocketCompression::Plain
    }
}

fn apply_websocket_headers(
    response: &mut axum::response::Response,
    compression: WebSocketCompression,
    max_unfragmented_message_bytes: Option<usize>,
) {
    if compression == WebSocketCompression::Zstd {
        response.headers_mut().insert(
            WEBSOCKET_COMPRESSION_HEADER,
            HeaderValue::from_static(ZSTD_STREAM_PROTOCOL),
        );
    }
    if let Some(max_bytes) = max_unfragmented_message_bytes {
        response.headers_mut().insert(
            MAX_UNFRAGMENTED_MESSAGE_BYTES_HEADER,
            HeaderValue::from(max_bytes),
        );
    }
}

async fn remote_human_websocket_handler(
    websocket: WebSocketUpgrade,
    State(state): State<ControlSocketState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let compression = negotiate_compression(state.compression, &headers);
    let mut response = websocket
        .protocols([REMOTE_HUMAN_SUBPROTOCOL])
        .max_frame_size(MAX_DECOMPRESSED_MESSAGE_SIZE)
        .max_message_size(MAX_DECOMPRESSED_MESSAGE_SIZE)
        .on_upgrade(move |stream| async move {
            let (websocket_writer, websocket_reader) = stream.split();
            run_websocket_connection_with_origin(
                websocket_writer,
                websocket_reader,
                state.transport_event_tx,
                ConnectionOrigin::RemoteHuman,
                compression,
            )
            .await;
        })
        .into_response();
    apply_websocket_headers(
        &mut response,
        compression,
        Some(MAX_DECOMPRESSED_MESSAGE_SIZE),
    );
    response
}

async fn local_control_websocket_handler(
    websocket: WebSocketUpgrade,
    State(state): State<ControlSocketState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let compression = negotiate_compression(state.compression, &headers);
    let mut response = websocket
        .on_upgrade(move |stream| async move {
            let (websocket_writer, websocket_reader) = stream.split();
            run_websocket_connection_with_origin(
                websocket_writer,
                websocket_reader,
                state.transport_event_tx,
                ConnectionOrigin::WebSocket,
                compression,
            )
            .await;
        })
        .into_response();
    apply_websocket_headers(
        &mut response,
        compression,
        default_max_unfragmented_message_bytes(),
    );
    response
}

async fn run_control_socket_acceptor(
    listener: UnixListener,
    transport_event_tx: mpsc::Sender<TransportEvent>,
    shutdown_token: CancellationToken,
    socket_guard: DaemonSocketFileGuard,
    daemon_shutdown_access: DaemonShutdownAccess,
    compression: WebSocketCompression,
    http_router: Option<Router>,
) {
    let _socket_guard = socket_guard;
    let state = ControlSocketState {
        transport_event_tx,
        daemon_shutdown_access,
        compression,
    };
    let mut router = Router::new()
        .route("/daemon/shutdown", get(daemon_shutdown_handler))
        .route("/daemon/drain-if-idle/{pid}", post(drain_if_idle_handler))
        .route(
            REMOTE_HUMAN_CONTROL_PATH,
            get(remote_human_websocket_handler),
        )
        .fallback(any(local_control_websocket_handler))
        .with_state(state);
    if let Some(extra) = http_router {
        router = router.merge(extra);
    }
    let server =
        axum::serve(ControlSocketListener(listener), router).with_graceful_shutdown(async move {
            shutdown_token.cancelled().await;
        });
    if let Err(err) = server.await {
        error!("control socket acceptor failed: {err}");
    }
    info!("control socket acceptor shutting down");
}

async fn run_daemon_shutdown(
    mut websocket: AxumWebSocket,
    transport_event_tx: mpsc::Sender<TransportEvent>,
) {
    let pid = std::process::id().to_string();
    if !matches!(websocket.next().await, Some(Ok(AxumWebSocketMessage::Text(request))) if request == pid)
    {
        return;
    }
    if websocket
        .send(AxumWebSocketMessage::Text(pid.into()))
        .await
        .is_err()
    {
        return;
    }
    // Let the manager receive the acknowledgment before the main loop closes connections.
    let _ = tokio::time::timeout(Duration::from_secs(2), websocket.next()).await;
    let _ = transport_event_tx
        .send(TransportEvent::DaemonShutdown)
        .await;
}

// Unix callers hold the physical socket's startup lock through bind and publication.
async fn prepare_control_socket_path(socket_path: &Path) -> IoResult<()> {
    #[cfg(windows)]
    let (socket_path, _directory_guard) = codex_uds::validate_private_socket_path(socket_path)?;
    #[cfg(windows)]
    let socket_path = AbsolutePathBuf::from_absolute_path_checked(socket_path)?;
    #[cfg(windows)]
    let socket_path = socket_path.as_path();

    match UnixStream::connect(socket_path).await {
        Ok(_stream) => {
            return Err(std::io::Error::new(
                ErrorKind::AddrInUse,
                format!(
                    "app-server control socket is already in use at {}",
                    socket_path.display()
                ),
            ));
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) if err.kind() == ErrorKind::ConnectionRefused => {}
        Err(err) => {
            if !socket_path.exists() {
                return Ok(());
            }
            return Err(err);
        }
    }

    // A crashed daemon can leave a dangling rendezvous symlink. Only recognize
    // our own deterministic alias; never remove an arbitrary symlink target.
    #[cfg(unix)]
    if std::fs::read_link(socket_path).ok().as_deref()
        == Some(protected_socket_path(socket_path)?.as_path())
    {
        return tokio::fs::remove_file(socket_path).await;
    }

    if !socket_path.try_exists()? {
        return Ok(());
    }

    if !codex_uds::is_stale_socket_path(socket_path).await? {
        return Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            format!(
                "app-server control socket path exists and is not a socket: {}",
                socket_path.display()
            ),
        ));
    }
    tokio::fs::remove_file(socket_path).await
}

/// Return a verified local socket endpoint, independent of the advertised Unix alias.
/// A socket bound directly at the advertised path (e.g. SSH forwarding) is not ours on Unix.
pub fn verified_local_daemon_socket(socket_path: &Path) -> IoResult<Option<AbsolutePathBuf>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let protected = protected_socket_path(socket_path)?;
        if std::fs::read_link(socket_path).ok().as_deref() != Some(protected.as_path()) {
            return Ok(None);
        }
        let directory = std::fs::symlink_metadata(codex_uds::shared_daemon_socket_directory()?)?;
        // Match the daemon's bind-time check without creating or repairing the directory.
        if directory.is_dir()
            && directory.uid() == unsafe { libc::geteuid() }
            && directory.mode() & 0o777 == 0o700
        {
            return AbsolutePathBuf::from_absolute_path(protected).map(Some);
        }
        Ok(None)
    }
    #[cfg(windows)]
    {
        // The TUI revalidates this directory and verifies the peer at connection time,
        // using the same connect_local_daemon path as implicit startup.
        let (path, _directory) = codex_uds::validate_private_socket_path(socket_path)?;
        AbsolutePathBuf::from_absolute_path_checked(path).map(Some)
    }
}

#[cfg(unix)]
pub fn protected_socket_path(rendezvous_path: &Path) -> IoResult<std::path::PathBuf> {
    let path = super::canonical_rendezvous_path(rendezvous_path)?;
    Ok(codex_uds::shared_daemon_socket_directory()?.join(super::socket_identity(&path)))
}

pub struct AppServerStartupLock {
    _file: std::fs::File,
    #[cfg(unix)]
    removable_path: Option<AbsolutePathBuf>,
    #[cfg(unix)]
    remove_on_drop: bool,
}

pub async fn acquire_app_server_startup_lock(
    startup_lock_path: AbsolutePathBuf,
) -> IoResult<AppServerStartupLock> {
    if let Some(parent) = startup_lock_path.as_path().parent() {
        codex_uds::prepare_private_socket_directory(parent).await?;
    }
    tokio::task::spawn_blocking(move || {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(startup_lock_path.as_path())?;
        file.lock()?;
        Ok(AppServerStartupLock {
            _file: file,
            #[cfg(unix)]
            removable_path: None,
            #[cfg(unix)]
            remove_on_drop: false,
        })
    })
    .await
    .map_err(|err| std::io::Error::other(format!("startup lock task failed: {err}")))?
}

#[cfg(unix)]
pub(super) async fn acquire_removable_app_server_startup_lock(
    startup_lock_path: AbsolutePathBuf,
) -> IoResult<AppServerStartupLock> {
    let parent = startup_lock_path.as_path().parent().ok_or_else(|| {
        std::io::Error::new(ErrorKind::InvalidInput, "startup lock must have a parent")
    })?;
    codex_uds::prepare_private_socket_directory(parent).await?;
    loop {
        let startup_lock_path = startup_lock_path.clone();
        let attempt = tokio::task::spawn_blocking(move || {
            try_acquire_removable_app_server_startup_lock(startup_lock_path)
        })
        .await
        .map_err(|err| std::io::Error::other(format!("startup lock task failed: {err}")))?;
        match attempt {
            Ok(lock) => return Ok(lock),
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(unix)]
impl AppServerStartupLock {
    fn remove_file(&self) -> IoResult<()> {
        let Some(path) = self.removable_path.as_ref() else {
            return Ok(());
        };
        match self._file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
            Err(std::fs::TryLockError::Error(err)) => return Err(err),
        }
        startup_lock_file_matches_path(&self._file, path.as_path())?
            .then(|| std::fs::remove_file(path.as_path()))
            .transpose()
            .map(|_| ())
    }
}

#[cfg(unix)]
pub(super) fn try_acquire_removable_app_server_startup_lock(
    startup_lock_path: AbsolutePathBuf,
) -> IoResult<AppServerStartupLock> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(startup_lock_path.as_path())?;
    file.try_lock()?;
    if !startup_lock_file_matches_path(&file, startup_lock_path.as_path())? {
        return Err(ErrorKind::WouldBlock.into());
    }
    Ok(AppServerStartupLock {
        _file: file,
        removable_path: Some(startup_lock_path),
        remove_on_drop: false,
    })
}

#[cfg(unix)]
impl Drop for AppServerStartupLock {
    fn drop(&mut self) {
        if self.remove_on_drop
            && let Err(err) = self.remove_file()
        {
            warn!(
                lock_path = ?self.removable_path,
                %err,
                "failed to remove app-server startup lock file"
            );
        }
    }
}

#[cfg(unix)]
fn startup_lock_file_matches_path(file: &std::fs::File, path: &Path) -> IoResult<bool> {
    use std::os::unix::fs::MetadataExt;

    let locked_metadata = file.metadata()?;
    match std::fs::metadata(path) {
        Ok(path_metadata) => Ok(locked_metadata.dev() == path_metadata.dev()
            && locked_metadata.ino() == path_metadata.ino()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(unix)]
async fn set_control_socket_permissions(socket_path: &Path) -> IoResult<()> {
    use std::os::unix::fs::PermissionsExt;

    tokio::fs::set_permissions(
        socket_path,
        std::fs::Permissions::from_mode(CONTROL_SOCKET_MODE),
    )
    .await
}

#[cfg(not(unix))]
async fn set_control_socket_permissions(_socket_path: &Path) -> IoResult<()> {
    Ok(())
}

/// Owns the socket files and startup lock until the listener is shut down.
pub struct DaemonSocketFileGuard {
    socket_path: AbsolutePathBuf,
    #[cfg(unix)]
    rendezvous_path: AbsolutePathBuf,
    #[cfg(unix)]
    _startup_lock: AppServerStartupLock,
    // Keep the directory pinned until after the socket file is removed in Drop.
    #[cfg(windows)]
    _directory_guard: std::os::windows::io::OwnedHandle,
}

impl Drop for DaemonSocketFileGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if std::fs::read_link(self.rendezvous_path.as_path())
            .ok()
            .as_deref()
            == Some(self.socket_path.as_path())
        {
            let _ = std::fs::remove_file(self.rendezvous_path.as_path());
        }
        if let Err(err) = std::fs::remove_file(self.socket_path.as_path())
            && err.kind() != ErrorKind::NotFound
        {
            warn!(
                socket_path = %self.socket_path.display(),
                %err,
                "failed to remove app-server control socket file"
            );
        }
    }
}
