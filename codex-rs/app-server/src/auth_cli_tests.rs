use super::*;
use pretty_assertions::assert_eq;

#[test]
fn auth_login_methods_are_exclusive() {
    assert!(Auth::try_parse_from(["auth", "login", "--device-auth", "--with-api-key"]).is_err());
    assert!(Auth::try_parse_from(["auth", "login", "--with-api-key", "secret"]).is_err());
}

#[test]
fn auth_browser_opens_only_on_a_local_desktop() {
    assert_eq!(
        browser_opener(|key| matches!(key, "DISPLAY" | "SSH_CLIENT")),
        None
    );
    if cfg!(target_os = "macos") {
        assert_eq!(browser_opener(|_| false), Some("open"));
    } else {
        assert_eq!(browser_opener(|_| false), None);
        assert_eq!(
            browser_opener(|key| key == "WAYLAND_DISPLAY"),
            Some("xdg-open")
        );
    }
}

#[tokio::test]
async fn auth_completion_must_belong_to_this_login() -> Result<()> {
    let (client, mut server) = UnixStream::pair()?;
    let mut rpc = Rpc(BufReader::new(client).lines());
    for (id, success) in [("other", true), ("ours", false)] {
        let event = serde_json::json!({
            "method": "account/login/completed",
            "params": { "loginId": id, "success": success, "error": "expired" }
        });
        server.write_all(format!("{event}\n").as_bytes()).await?;
    }
    drop(server);
    let result = rpc.wait_for_login("ours").await;
    assert_eq!(
        result.err().map(|err| err.to_string()).as_deref(),
        Some("expired")
    );
    Ok(())
}
