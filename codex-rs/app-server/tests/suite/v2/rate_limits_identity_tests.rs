//! Account readiness is verified after an in-flight backend read, including concurrent login.

use anyhow::Result;
use app_test_support::ChatGptAuthFixture;
use app_test_support::ChatGptIdTokenClaims;
use app_test_support::TestAppServer;
use app_test_support::encode_id_token;
use app_test_support::write_chatgpt_auth;
use axum::Json;
use axum::Router;
use axum::http::HeaderMap;
use axum::routing::get;
use codex_app_server_protocol::GetAccountRateLimitsResponse;
use codex_app_server_protocol::LoginAccountResponse;
use codex_app_server_protocol::RequestId;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::ThreadStartResponse;
use codex_config::types::AuthCredentialsStoreMode;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use test_case::test_case;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::time::timeout;

const READ_TIMEOUT: Duration = Duration::from_secs(/*secs*/ 10);

#[tokio::test]
async fn rate_limits_read_uses_the_threads_provider_route() -> Result<()> {
    use wiremock::Mock;
    use wiremock::MockServer;
    use wiremock::ResponseTemplate;
    use wiremock::matchers::header;
    use wiremock::matchers::method;
    use wiremock::matchers::path;

    let backend = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/codex/usage"))
        .and(header("authorization", "Bearer codex-access-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "plan_type": "team",
            "rate_limit": {"allowed": true, "limit_reached": false,
                "secondary_window": {"used_percent": 21, "limit_window_seconds": 604800,
                    "reset_after_seconds": 120, "reset_at": 2000000000}}
        })))
        .expect(1)
        .mount(&backend)
        .await;

    let home = TempDir::new()?;
    let catalog = home.path().join("models.json");
    std::fs::write(
        &catalog,
        serde_json::to_vec(&codex_models_manager::bundled_models_response()?)?,
    )?;
    let uri = backend.uri();
    std::fs::write(
        home.path().join("config.toml"),
        format!(
            r#"
chatgpt_base_url = "{uri}"
model_catalog_json = {catalog}
[model_providers.custom]
name = "Custom"
base_url = "{uri}/custom/v1"
requires_openai_auth = false
"#,
            catalog = serde_json::to_string(&catalog)?
        ),
    )?;
    write_chatgpt_auth(
        home.path(),
        ChatGptAuthFixture::new("codex-access-token").plan_type("team"),
        AuthCredentialsStoreMode::File,
    )?;
    let mut app = TestAppServer::builder()
        .with_codex_home(home.path())
        .without_auto_env()
        .with_env_overrides(&[("OPENAI_API_KEY", None), ("CODEX_API_KEY", None)])
        .build_initialized()
        .await?;

    for (provider, config, has_weekly_limit) in [
        ("openai", None, true),
        ("custom", None, false),
        (
            "openai",
            Some(
                [(
                    "openai_base_url".to_string(),
                    json!(format!("{uri}/backend-api/codex")),
                )]
                .into(),
            ),
            false,
        ),
    ] {
        let id = app
            .send_thread_start_request(ThreadStartParams {
                model_provider: Some(provider.into()),
                model: Some("gpt-5.4".into()),
                ephemeral: Some(true),
                config,
                ..Default::default()
            })
            .await?;
        let started: ThreadStartResponse = app.read_response(id).await?;
        let id = app
            .send_request(
                "account/rateLimits/read",
                Some(json!({
                    "threadId": started.thread.id,
                    "excludeResetCreditDetails": true,
                })),
            )
            .await?;
        let quota: GetAccountRateLimitsResponse = app.read_response(id).await?;
        assert_eq!(
            quota
                .rate_limits
                .secondary
                .map(|window| window.window_duration_mins),
            has_weekly_limit.then_some(Some(10080)),
            "{provider}"
        );
    }
    Ok(())
}

#[test_case("workspace-a", "user-b", /*verified*/ false; "user_switch")]
#[test_case("workspace-b", "user-a", /*verified*/ false; "workspace_switch")]
#[test_case("workspace-a", "user-a", /*verified*/ true; "same_identity_token_refresh")]
#[tokio::test]
async fn identity_is_rechecked_after_backend_response(
    account: &str,
    user: &str,
    verified: bool,
) -> Result<()> {
    let old_token = encode_id_token(
        &ChatGptIdTokenClaims::new()
            .chatgpt_account_id("workspace-a")
            .chatgpt_user_id("user-a"),
    )?;
    let home = TempDir::new()?;
    write_chatgpt_auth(
        home.path(),
        ChatGptAuthFixture::new(&old_token)
            .account_id("workspace-a")
            .chatgpt_user_id("user-a")
            .plan_type("team"),
        AuthCredentialsStoreMode::File,
    )?;
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let request_entered = Arc::clone(&entered);
    let response_release = Arc::clone(&release);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    std::fs::write(
        home.path().join("config.toml"),
        format!("chatgpt_base_url = \"http://{}\"\n", listener.local_addr()?),
    )?;
    let expected_authorization = format!("Bearer {old_token}");
    let router = Router::new().route(
        "/api/codex/usage",
        get(move |headers: HeaderMap| {
            let expected_authorization = expected_authorization.clone();
            let entered = Arc::clone(&request_entered);
            let release = Arc::clone(&response_release);
            async move {
                assert_eq!(headers["authorization"], expected_authorization);
                assert_eq!(headers["chatgpt-account-id"], "workspace-a");
                entered.notify_one();
                release.notified().await;
                Json(json!({
                    "account_id": "workspace-a", "user_id": "user-a", "plan_type": "team",
                    "rate_limit": {"allowed": true, "limit_reached": false,
                        "primary_window": {"used_percent": 42, "limit_window_seconds": 3600,
                            "reset_after_seconds": 120, "reset_at": 2000000000}}
                }))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let mut app = TestAppServer::builder()
        .with_codex_home(home.path())
        .with_env_overrides(&[("OPENAI_API_KEY", None)])
        .build_initialized_with_timeout(READ_TIMEOUT)
        .await?;
    let initial_login = app
        .send_chatgpt_auth_tokens_login_request(
            old_token,
            "workspace-a".into(),
            Some("team".into()),
        )
        .await?;
    let _: LoginAccountResponse = app.read_response(initial_login).await?;
    let request = app
        .send_request(
            "account/rateLimits/read",
            Some(json!({"excludeResetCreditDetails": true})),
        )
        .await?;
    timeout(READ_TIMEOUT, entered.notified()).await?;
    let token = encode_id_token(
        &ChatGptIdTokenClaims::new()
            .chatgpt_account_id(account)
            .chatgpt_user_id(user)
            .plan_type("team"),
    )?;
    let login = app
        .send_chatgpt_auth_tokens_login_request(token, account.into(), Some("team".into()))
        .await?;
    let response: LoginAccountResponse = timeout(READ_TIMEOUT, app.read_response(login)).await??;
    assert_eq!(response, LoginAccountResponse::ChatgptAuthTokens {});
    release.notify_one();
    if !verified {
        let error = timeout(
            READ_TIMEOUT,
            app.read_stream_until_error_message(RequestId::Integer(request)),
        )
        .await??;
        server.abort();
        assert_eq!(
            error.error.message,
            "failed to fetch codex rate limits: application network permission was revoked"
        );
        return Ok(());
    }
    let response: GetAccountRateLimitsResponse =
        timeout(READ_TIMEOUT, app.read_response(request)).await??;
    server.abort();
    let snapshot = json!({
        "limitId": "codex", "planType": "team",
        "primary": {"usedPercent": 42, "windowDurationMins": 60, "resetsAt": 2000000000}
    });
    let expected: GetAccountRateLimitsResponse = serde_json::from_value(json!({
        "ordinaryUsageAllowed": if verified { Some(true) } else { None },
        "accountId": "workspace-a",
        "rateLimits": snapshot, "rateLimitsByLimitId": {"codex": snapshot}
    }))?;
    assert_eq!(response, expected);
    Ok(())
}

#[test_case(false; "same_login")]
#[test_case(true; "same_user_external_login")]
#[tokio::test]
async fn security_setup_rechecks_login_mode_after_backend_response(
    change_login: bool,
) -> Result<()> {
    use codex_app_server_protocol::GetAccountSecuritySetupResponse;

    let token = encode_id_token(
        &ChatGptIdTokenClaims::new()
            .chatgpt_account_id("workspace-a")
            .chatgpt_user_id("user-a"),
    )?;
    let home = TempDir::new()?;
    write_chatgpt_auth(
        home.path(),
        ChatGptAuthFixture::new(&token)
            .account_id("workspace-a")
            .chatgpt_user_id("user-a")
            .plan_type("team"),
        AuthCredentialsStoreMode::File,
    )?;
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let request_entered = Arc::clone(&entered);
    let response_release = Arc::clone(&release);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    std::fs::write(
        home.path().join("config.toml"),
        format!(
            "chatgpt_base_url = \"http://{}/backend-api\"\n",
            listener.local_addr()?
        ),
    )?;
    let expected_authorization = format!("Bearer {token}");
    let router = Router::new().route(
        "/backend-api/wham/security-setup",
        get(move |headers: HeaderMap| {
            let expected_authorization = expected_authorization.clone();
            let entered = Arc::clone(&request_entered);
            let release = Arc::clone(&response_release);
            async move {
                assert_eq!(headers["authorization"], expected_authorization);
                assert_eq!(headers["chatgpt-account-id"], "workspace-a");
                entered.notify_one();
                release.notified().await;
                Json(json!({"notice": {
                    "title": "Set up security",
                    "description": "Account security reminder",
                    "action": {"label": "Settings", "url": "https://chatgpt.com/cyber"}
                }}))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let mut app = TestAppServer::builder()
        .with_codex_home(home.path())
        .without_auto_env()
        .with_env_overrides(&[("OPENAI_API_KEY", None)])
        .build_initialized_with_timeout(READ_TIMEOUT)
        .await?;
    let request = app
        .send_request("account/securitySetup/read", /*params*/ None)
        .await?;
    timeout(READ_TIMEOUT, entered.notified()).await?;
    if change_login {
        let login = app
            .send_chatgpt_auth_tokens_login_request(
                token,
                "workspace-a".into(),
                Some("team".into()),
            )
            .await?;
        let response: LoginAccountResponse =
            timeout(READ_TIMEOUT, app.read_response(login)).await??;
        assert_eq!(response, LoginAccountResponse::ChatgptAuthTokens {});
    }
    release.notify_one();
    let response: GetAccountSecuritySetupResponse =
        timeout(READ_TIMEOUT, app.read_response(request)).await??;
    server.abort();
    if change_login {
        assert_eq!(response.notice, None);
    } else {
        let notice = response
            .notice
            .expect("unchanged saved login gets its notice");
        assert_eq!(notice.account_id, "workspace-a");
        assert_eq!(notice.user_id, "user-a");
        assert_eq!(notice.title, "Set up security");
    }
    Ok(())
}

#[tokio::test]
async fn account_read_uses_the_threads_provider_auth_requirements() -> Result<()> {
    use codex_app_server_protocol::Account;
    use codex_app_server_protocol::GetAccountParams;
    use codex_app_server_protocol::GetAccountResponse;
    use codex_protocol::account::PlanType;
    use wiremock::MockServer;

    let backend = MockServer::start().await;
    let home = TempDir::new()?;
    let catalog = home.path().join("models.json");
    std::fs::write(
        &catalog,
        serde_json::to_vec(&codex_models_manager::bundled_models_response()?)?,
    )?;
    let uri = backend.uri();
    std::fs::write(
        home.path().join("config.toml"),
        format!(
            r#"
chatgpt_base_url = "{uri}"
model_catalog_json = {catalog}
[model_providers.custom]
name = "Custom"
base_url = "{uri}/custom/v1"
requires_openai_auth = false
[model_providers.custom_auth]
name = "Custom Auth"
base_url = "{uri}/custom-auth/v1"
requires_openai_auth = true
"#,
            catalog = serde_json::to_string(&catalog)?
        ),
    )?;
    write_chatgpt_auth(
        home.path(),
        ChatGptAuthFixture::new("codex-access-token")
            .email("dev@example.com")
            .plan_type("team"),
        AuthCredentialsStoreMode::File,
    )?;
    let mut app = TestAppServer::builder()
        .with_codex_home(home.path())
        .without_auto_env()
        .with_env_overrides(&[("OPENAI_API_KEY", None), ("CODEX_API_KEY", None)])
        .build_initialized()
        .await?;

    let expected_chatgpt = Some(Account::Chatgpt {
        email: Some("dev@example.com".to_string()),
        plan_type: PlanType::Team,
        workspace_name: None,
    });

    for (provider, expected_account, expected_requires_openai_auth) in [
        ("openai", expected_chatgpt.clone(), true),
        ("custom", None, false),
        ("custom_auth", expected_chatgpt.clone(), true),
    ] {
        let id = app
            .send_thread_start_request(ThreadStartParams {
                model_provider: Some(provider.into()),
                model: Some("gpt-5.4".into()),
                ephemeral: Some(true),
                ..Default::default()
            })
            .await?;
        let started: ThreadStartResponse = app.read_response(id).await?;
        let id = app
            .send_get_account_request(GetAccountParams {
                thread_id: Some(started.thread.id),
                refresh_token: false,
            })
            .await?;
        let response: GetAccountResponse = app.read_response(id).await?;
        assert_eq!(
            response,
            GetAccountResponse {
                account: expected_account,
                user_id: None,
                requires_openai_auth: expected_requires_openai_auth,
                workspace_routing: None,
            },
            "{provider}"
        );
    }

    // Un-scoped account/read retains the server's non-project default behavior.
    let id = app
        .send_get_account_request(GetAccountParams {
            refresh_token: false,
            ..Default::default()
        })
        .await?;
    let global: GetAccountResponse = app.read_response(id).await?;
    assert_eq!(
        global,
        GetAccountResponse {
            account: expected_chatgpt,
            user_id: None,
            requires_openai_auth: true,
            workspace_routing: None,
        }
    );

    // Unknown thread ID fails with an invalid-request error.
    let id = app
        .send_get_account_request(GetAccountParams {
            thread_id: Some("00000000-0000-0000-0000-000000000000".to_string()),
            refresh_token: false,
        })
        .await?;
    let error = app
        .read_stream_until_error_message(RequestId::Integer(id))
        .await?;
    assert_eq!(error.error.code, -32600);
    Ok(())
}
