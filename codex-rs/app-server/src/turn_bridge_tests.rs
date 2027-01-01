use super::*;
use anyhow::Result;
use codex_code_mode::devbox::Call;
use codex_code_mode::devbox::TurnSocket;
use codex_code_mode::parse_exec_source;
use pretty_assertions::assert_eq;
use reqwest::Client;
use reqwest::RequestBuilder;
use serde_json::Value;

struct Gateway {
    client: Client,
    url: String,
    token: String,
}

impl Gateway {
    fn post(&self, path: &str, args: Value) -> RequestBuilder {
        self.client
            .post(format!("{}{path}", self.url))
            .bearer_auth(&self.token)
            .header("idempotency-key", Uuid::new_v4().simple().to_string())
            .json(&args)
    }
}

async fn with_bridge(test: impl AsyncFnOnce(Gateway) -> Result<()>) -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let token = Uuid::new_v4().simple().to_string();
    let gateway = Gateway {
        client: Client::builder().no_proxy().build()?,
        url: format!("http://{}", listener.local_addr()?),
        token: token.clone(),
    };
    let app = router(token)?;
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let (served, result) = tokio::join!(
        axum::serve(listener, app).with_graceful_shutdown(async {
            let _ = stopped.await;
        }),
        async {
            let result = test(gateway).await;
            drop(stop);
            result
        },
    );
    served?;
    result
}

#[tokio::test]
async fn private_routes_authenticate_and_require_live_tickets() -> Result<()> {
    assert!(router(String::new()).is_err());
    for ip in ["0.0.0.0", "::", "192.0.2.1", "::ffff:192.0.2.1"] {
        assert!(!private_address(ip.parse()?));
    }
    for ip in ["127.0.0.1", "10.0.0.5", "100.64.1.5", "fd00::7"] {
        assert!(private_address(ip.parse()?));
    }
    with_bridge(async |gateway| {
        for route in ["health", "tool-specs"] {
            let get = || gateway.client.get(format!("{}/{route}", gateway.url));
            assert_eq!(get().send().await?.status(), StatusCode::UNAUTHORIZED);
            let response = get()
                .bearer_auth(&gateway.token)
                .send()
                .await?
                .error_for_status()?;
            let result: Value = response.json().await?;
            if route == "health" {
                assert_eq!(result, json!({"status":"ok"}));
            } else {
                let tools = result["tools"].as_array().unwrap();
                assert_eq!(
                    tools
                        .iter()
                        .map(|t| t["name"].as_str().unwrap())
                        .collect::<Vec<_>>(),
                    vec!["exec", "wait", "schedule_wakeup"]
                );
                assert_eq!(tools[0]["inputSchema"]["required"], json!(["code"]));
                let exec = tools[0]["description"].as_str().unwrap();
                let exec = exec
                    .strip_suffix(tools::GEMINI_EXEC_GUIDANCE)
                    .expect("Gemini guidance follows the shared Code Mode catalog");
                assert!(exec.contains("ALL_TOOLS") && exec.contains("receipt"));
                for tool in [
                    codex_code_mode::SEND_MESSAGE_TO_USER_ASYNC_TOOL_NAME,
                    codex_code_mode::REQUEST_USER_INPUT_ASYNC_TOOL_NAME,
                ] {
                    assert!(exec.contains(&format!("### `{tool}`")));
                }
                assert!(!exec.contains("shell waits pause"));
                assert_eq!(
                    tools[1]["inputSchema"]["required"],
                    json!(["cell_id", "ticket"])
                );
                assert_eq!(tools[2]["inputSchema"]["required"], json!(["ticket"]));
            }
        }
        let unknown = Uuid::new_v4().simple().to_string();
        for (route, args) in [
            ("/exec", json!({"code":"text(1)"})),
            (
                "/exec",
                json!({"code":"// @exec: {\"receipt\":\"bad\"}\ntext(1)"}),
            ),
            ("/exec", json!({"code":"text(1)", "box":"default"})),
            ("/wait", json!({"cell_id":"1","ticket":unknown})),
            ("/schedule_wakeup", json!({"after":"5m"})),
            ("/schedule_wakeup", json!({"ticket":unknown, "after":"0s"})),
        ] {
            let response = gateway.post(route, args).send().await?;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
        let url = format!("{}/exec", gateway.url);
        let post = || gateway.client.post(&url).json(&json!({"code":"text(1)"}));
        assert_eq!(
            post().bearer_auth("wrong").send().await?.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            post().bearer_auth(&gateway.token).send().await?.status(),
            StatusCode::BAD_REQUEST
        );
        let expired = TurnSocket::bind()?.ticket().simple().to_string();
        let response = gateway
            .post("/schedule_wakeup", json!({"ticket":expired, "after":"5m"}))
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::GONE);
        assert!(!response.text().await?.contains(&expired));
        Ok(())
    })
    .await
}

#[tokio::test]
async fn yields_bind_to_one_turn_and_retries_do_not_execute_twice() -> Result<()> {
    with_bridge(async |gateway| {
        let turn = TurnSocket::bind()?;
        let other = TurnSocket::bind()?;
        let ticket = turn.ticket().simple().to_string();
        let code =
            format!("// @exec: {{\"receipt\":\"{ticket}\",\"yield_time_ms\":90000}}\ntext(7)");
        let exec = gateway.post("/exec", json!({"code":code, "max_output_tokens":600}));
        let (reply, delivered) = tokio::join!(exec.try_clone().unwrap().send(), async {
            let (call, responder) = turn.accept().await?;
            let Call::Exec { input, .. } = call else {
                panic!("expected exec")
            };
            assert!(!input.contains(&ticket));
            let source = parse_exec_source(&input).unwrap();
            assert_eq!(source.yield_time_ms, Some(20_000));
            assert_eq!(source.max_output_tokens, Some(600));
            assert_eq!(source.code, "text(7)");
            responder
                .respond(Reply {
                    text: "Script running with cell ID 1\nOutput:\nScript running with cell ID 1"
                        .into(),
                    yielded: Some("1".into()),
                    success: true,
                })
                .await
        });
        delivered?;
        let reply: Reply = reply?.error_for_status()?.json().await?;
        let handle = reply.yielded.as_deref().unwrap();
        assert_ne!(handle, "1");
        assert!(!handle.contains(&ticket));
        assert_eq!(
            reply.text,
            format!("Script running with cell ID {handle}\nOutput:\nScript running with cell ID 1")
        );
        for (target, cell) in [
            (other.ticket().simple().to_string(), handle.to_owned()),
            (
                ticket.clone(),
                format!("2.{}", handle.split_once('.').unwrap().1),
            ),
        ] {
            let res = gateway
                .post(
                    "/wait",
                    json!({"ticket":target,"cell_id":cell,"terminate":true}),
                )
                .send()
                .await?;
            assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        }
        let (client, server) = tokio::join!(
            async {
                let replay: Reply = exec.send().await?.error_for_status()?.json().await?;
                assert_eq!(reply, replay);
                gateway
                    .post(
                        "/wait",
                        json!({"ticket":ticket, "cell_id":handle, "yield_time_ms":60000}),
                    )
                    .send()
                    .await?
                    .error_for_status()?
                    .json::<Reply>()
                    .await
            },
            async {
                let (call, responder) = turn.accept().await?;
                let Call::Wait {
                    cell_id,
                    yield_time_ms,
                    ..
                } = call
                else {
                    panic!("unexpected duplicate effect: {call:?}")
                };
                assert_eq!(cell_id, "1");
                assert_eq!(yield_time_ms, 20_000);
                responder
                    .respond(Reply {
                        text: "done".into(),
                        success: true,
                        yielded: None,
                    })
                    .await
            }
        );
        server?;
        assert_eq!(
            client?,
            Reply {
                text: "done".into(),
                success: true,
                yielded: None
            }
        );
        Ok(())
    })
    .await
}

// The time spent uploading the body counts against the admission
// deadline. Hold it until we know the server is waiting for bytes.
#[tokio::test]
async fn slow_upload_cannot_extend_the_turn_deadline() -> Result<()> {
    use tokio::io::AsyncReadExt;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpStream;

    with_bridge(async |gateway| {
        let turn = TurnSocket::bind()?;
        let body = json!({"ticket":turn.ticket().simple().to_string(),"after":"1h"}).to_string();
        let mut stream = TcpStream::connect(gateway.url.strip_prefix("http://").unwrap()).await?;
        let headers = format!(
            "POST /schedule_wakeup HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
             Authorization: Bearer {}\r\nIdempotency-Key: {}\r\n\
             Expect: 100-continue\r\nContent-Length: {}\r\n\r\n",
            gateway.token,
            Uuid::new_v4(),
            body.len()
        );
        stream.write_all(headers.as_bytes()).await?;
        let mut ack = [0; b"HTTP/1.1 100 Continue\r\n\r\n".len()];
        stream.read_exact(&mut ack).await?;
        assert_eq!(&ack, b"HTTP/1.1 100 Continue\r\n\r\n");

        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(23)).await;
        tokio::time::resume();
        stream.write_all(body.as_bytes()).await?;
        let mut reply = String::new();
        tokio::select! {
            result = stream.read_to_string(&mut reply) => {
                result?;
                assert!(reply.contains("Request expired before execution"), "{reply}");
            }
            result = turn.accept() => {
                result?;
                anyhow::bail!("a slow upload reset the turn admission deadline");
            }
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn interruption_releases_the_http_caller_and_stalled_calls_hit_the_deadline() -> Result<()> {
    with_bridge(async |gateway| {
        for interrupted in [true, false] {
            let turn = TurnSocket::bind()?;
            let request = gateway.post("/schedule_wakeup", json!({
                "after":"5m","reason":"check progress","ticket":turn.ticket().simple().to_string(),
            }));
            let (result, observed) = tokio::join!(request.send(), async {
                let (call, responder) = turn.accept().await?;
                let Call::ScheduleWakeup { reason, .. } = call else {
                    panic!("expected a timer")
                };
                assert_eq!(reason.as_deref(), Some("check progress"));
                if !interrupted {
                    tokio::time::pause();
                    tokio::time::advance(Duration::from_secs(25)).await;
                    tokio::time::resume();
                }
                Ok::<_, std::io::Error>((!interrupted).then_some(responder))
            });
            drop(observed?);
            assert_eq!(
                result?.status(),
                if interrupted {
                    StatusCode::GONE
                } else {
                    StatusCode::GATEWAY_TIMEOUT
                }
            );
        }
        Ok(())
    })
    .await
}
