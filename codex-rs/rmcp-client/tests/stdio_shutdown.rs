//! Verify that local stdio clients own the server even after its launcher exits.
#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use codex_rmcp_client::LocalStdioServerLauncher;
use codex_rmcp_client::McpProtocolMode;
use codex_rmcp_client::RmcpClient;
use futures::FutureExt;
use pretty_assertions::assert_eq;
use rmcp::model::ClientCapabilities;
use rmcp::model::Implementation;
use rmcp::model::InitializeRequestParams;
use rmcp::model::ProtocolVersion;
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::time::timeout;

const LAUNCHER: &str = r#"
import json, os, signal, socket, sys
reader, writer = os.pipe()
if os.fork():
    os._exit(0)
os.close(writer)
os.read(reader, 1)  # Wait for the original launcher to exit.
os.close(reader)
connection = socket.create_connection(("127.0.0.1", int(sys.argv[1])))
mode = sys.argv[2]
signal.signal(signal.SIGTERM, signal.SIG_IGN)
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    response = {"jsonrpc": "2.0", "id": request["id"]}
    if request["method"] == "initialize" and mode != "reject":
        response["result"] = {"protocolVersion": request["params"]["protocolVersion"],
                              "capabilities": {}, "serverInfo": {"name": "test", "version": "1"}}
    else:
        response["error"] = {"code": -32601, "message": "method not found"}
    print(json.dumps(response), flush=True)
connection.sendall(b"drained")
if mode != "graceful":
    connection.recv(1)  # Stay alive until terminated or the test drops its socket.
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_stdio_reaps_descendants_after_shutdown_and_failed_handshake() -> anyhow::Result<()> {
    for mode in ["graceful", "stubborn", "reject"] {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut client = RmcpClient::new_stdio_client_with_protocol_mode(
            "python3".into(),
            vec![
                "-c".into(),
                LAUNCHER.into(),
                listener.local_addr()?.port().to_string().into(),
                mode.into(),
            ],
            None,
            &[],
            None,
            Arc::new(LocalStdioServerLauncher::new(std::env::current_dir()?)),
            McpProtocolMode::Legacy,
        )
        .await?;
        assert!(client.needs_startup_cleanup());
        let initialized = client
            .initialize(
                InitializeRequestParams::new(
                    ClientCapabilities::default(),
                    Implementation::new("stdio-cleanup-test", "1.0.0"),
                )
                .with_protocol_version(ProtocolVersion::V_2025_06_18),
                Some(Duration::from_secs(10)),
                Box::new(|_, _| async { anyhow::bail!("unexpected elicitation") }.boxed()),
            )
            .await;
        let (mut peer, _) = timeout(Duration::from_secs(5), listener.accept()).await??;
        if mode == "reject" {
            assert!(initialized.is_err());
            client.shutdown_before_retry().await?;
        } else {
            initialized?;
            client.shutdown().await;
        }
        let mut cleanup = String::new();
        timeout(
            Duration::from_millis(500),
            peer.read_to_string(&mut cleanup),
        )
        .await??;
        assert_eq!(cleanup, "drained", "mode: {mode}");
    }
    Ok(())
}
