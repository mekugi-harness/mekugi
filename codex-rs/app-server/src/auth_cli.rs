//! Account CLI for the Mekugi launcher. Only the daemon owns credentials.
//! Source: codex-rs/cli/src/login.rs:123:128,293,343:382,516:579@[fcff6f6317]
//! Adapt the upstream prompts, stdin handling and exit semantics to account v2.

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use clap::Parser;
use codex_app_server_protocol::Account;
use codex_app_server_protocol::CancelLoginAccountParams;
use codex_app_server_protocol::CancelLoginAccountResponse;
use codex_app_server_protocol::CancelLoginAccountStatus;
use codex_app_server_protocol::ClientRequest;
use codex_app_server_protocol::GetAccountResponse;
use codex_app_server_protocol::JSONRPCMessage;
use codex_app_server_protocol::LoginAccountParams;
use codex_app_server_protocol::LoginAccountResponse;
use codex_app_server_protocol::LogoutAccountResponse;
use codex_app_server_protocol::RequestId;
use codex_app_server_protocol::ServerNotification;
use serde::de::DeserializeOwned;
use std::io::IsTerminal;
use std::io::Read;
use std::os::fd::AsFd;
use std::process::Stdio;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::io::Lines;
use tokio::net::UnixStream;
use tokio::signal::unix::SignalKind;
use tokio::signal::unix::signal;

#[derive(Parser)]
#[command(
    name = "mekugi auth",
    bin_name = "mekugi auth",
    disable_help_subcommand = true
)]
enum Auth {
    /// Sign in with ChatGPT in a browser, or choose another method.
    Login {
        /// Show a code for signing in on another device.
        #[arg(long, conflicts_with = "with_api_key")]
        device_auth: bool,
        /// Read an OpenAI API key from stdin.
        #[arg(long)]
        with_api_key: bool,
    },
    /// Show the current account. Exit nonzero when signed out.
    Status,
    /// Sign out of the shared local account.
    Logout,
}

#[tokio::main(flavor = "current_thread")]
pub(super) async fn run() -> Result<()> {
    let auth = match Auth::try_parse_from(std::env::args_os().skip(1)) {
        Ok(auth) => auth,
        Err(err) if !err.use_stderr() => {
            eprint!("{err}");
            return Ok(());
        }
        // Never echo a key accidentally supplied as an argument.
        Err(_) => {
            use clap::CommandFactory;
            eprintln!(
                "Invalid auth command. Pass API keys only on stdin.\n\n{}",
                Auth::command().render_help()
            );
            std::process::exit(2);
        }
    };
    // The launcher gives stdout a private duplex socket, leaving stdin for
    // piped keys and stderr for users. Never send a key to a terminal or log.
    let socket =
        std::os::unix::net::UnixStream::from(std::io::stdout().as_fd().try_clone_to_owned()?);
    socket.peer_addr()?;
    socket.set_nonblocking(true)?;
    let mut rpc = Rpc(BufReader::new(UnixStream::from_std(socket)?).lines());
    let request_id = RequestId::Integer(1);
    match auth {
        Auth::Status => {
            let reply: GetAccountResponse = rpc
                .call(ClientRequest::GetAccount {
                    request_id,
                    params: Default::default(),
                })
                .await?;
            match reply.account {
                Some(Account::Chatgpt {
                    email, plan_type, ..
                }) => {
                    let email = email
                        .map(|value| format!(" as {value}"))
                        .unwrap_or_default();
                    eprintln!("Logged in using ChatGPT{email} (plan: {plan_type:?})");
                }
                Some(Account::ApiKey {}) => eprintln!("API key configured. {KEY_NOTICE}"),
                Some(Account::Gcp {}) => eprintln!("Logged in using Google Cloud"),
                None => bail!("Not logged in"),
            }
        }
        Auth::Logout => {
            let _: LogoutAccountResponse = rpc
                .call(ClientRequest::LogoutAccount {
                    request_id,
                    params: None,
                })
                .await?;
            eprintln!("Successfully logged out");
        }
        Auth::Login {
            device_auth,
            with_api_key,
        } => {
            let params = if with_api_key {
                LoginAccountParams::ApiKey {
                    api_key: read_api_key()?,
                }
            } else if device_auth {
                LoginAccountParams::ChatgptDeviceCode
            } else {
                LoginAccountParams::Chatgpt {
                    codex_streamlined_login: false,
                    use_hosted_login_success_page: false,
                    app_brand: None,
                }
            };
            rpc.login(params).await?;
        }
    }
    Ok(())
}

const KEY_NOTICE: &str = "Authentication is checked when you send a request.";

fn read_api_key() -> Result<String> {
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        bail!("Pipe the key on stdin: printenv OPENAI_API_KEY | mekugi auth login --with-api-key");
    }
    let mut key = String::new();
    stdin
        .read_to_string(&mut key)
        .context("Failed to read stdin")?;
    if key.trim().is_empty() {
        bail!("No API key provided via stdin");
    }
    Ok(key.trim().to_owned())
}

struct Rpc(Lines<BufReader<UnixStream>>);

impl Rpc {
    async fn receive(&mut self) -> Result<JSONRPCMessage> {
        let line = self
            .0
            .next_line()
            .await?
            .context("Lost connection to Mekugi")?;
        Ok(serde_json::from_str(&line)?)
    }

    async fn call<T: DeserializeOwned>(&mut self, request: ClientRequest) -> Result<T> {
        let mut line = serde_json::to_vec(&request)?;
        line.push(b'\n');
        self.0.get_mut().get_mut().write_all(&line).await?;
        loop {
            match self.receive().await? {
                JSONRPCMessage::Response(reply) => {
                    return Ok(serde_json::from_value(reply.result)?);
                }
                JSONRPCMessage::Error(err) => bail!("{}", err.error.message),
                // A completion can race the cancellation reply.
                JSONRPCMessage::Notification(_) => continue,
                JSONRPCMessage::Request(_) => bail!("Unexpected account request"),
            }
        }
    }

    async fn login(&mut self, params: LoginAccountParams) -> Result<()> {
        // Register first: an interrupt during start still needs its login ID.
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut terminate = signal(SignalKind::terminate())?;
        let reply = self
            .call(ClientRequest::LoginAccount {
                request_id: RequestId::Integer(1),
                params,
            })
            .await?;
        let login_id = match reply {
            LoginAccountResponse::ApiKey {} => {
                eprintln!("API key saved. {KEY_NOTICE}");
                return Ok(());
            }
            LoginAccountResponse::Chatgpt { login_id, auth_url } => {
                eprintln!(
                    "Open this URL to sign in with ChatGPT:\n\n{auth_url}\n\nOn a remote machine? Use `mekugi auth login --device-auth` instead."
                );
                open_browser(&auth_url);
                login_id
            }
            LoginAccountResponse::ChatgptDeviceCode {
                login_id,
                verification_url,
                user_code,
            } => {
                eprintln!(
                    "Visit {verification_url} and enter this one-time code: {user_code}\nDo not share this code."
                );
                login_id
            }
            LoginAccountResponse::ChatgptAuthTokens {} => bail!("Unexpected token login"),
        };
        tokio::select! {
            biased;
            _ = interrupt.recv() => {},
            _ = terminate.recv() => {},
            result = self.wait_for_login(&login_id) => return result,
        }
        let reply: CancelLoginAccountResponse = self
            .call(ClientRequest::CancelLoginAccount {
                request_id: RequestId::Integer(2),
                params: CancelLoginAccountParams { login_id },
            })
            .await?;
        match reply.status {
            CancelLoginAccountStatus::Canceled => bail!("Login canceled"),
            CancelLoginAccountStatus::NotFound => {
                bail!("Login no longer active. Check `mekugi auth status`.")
            }
        }
    }

    async fn wait_for_login(&mut self, login_id: &str) -> Result<()> {
        loop {
            if let JSONRPCMessage::Notification(notification) = self.receive().await?
                && let ServerNotification::AccountLoginCompleted(event) = notification.try_into()?
                && event.login_id.as_deref() == Some(login_id)
            {
                if !event.success {
                    bail!("{}", event.error.as_deref().unwrap_or("Login failed"));
                }
                eprintln!("Successfully logged in");
                return Ok(());
            }
        }
    }
}

fn open_browser(url: &str) {
    let Some(opener) = browser_opener(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty()))
    else {
        return;
    };
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return;
    }
    // The URL is also printed, so a missing opener is not fatal.
    if let Ok(mut child) = tokio::process::Command::new(opener)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
    }
}

fn browser_opener(present: impl Fn(&str) -> bool) -> Option<&'static str> {
    if present("SSH_CONNECTION") || present("SSH_CLIENT") || present("SSH_TTY") {
        None
    } else if cfg!(target_os = "macos") {
        Some("open")
    } else if present("DISPLAY") || present("WAYLAND_DISPLAY") {
        Some("xdg-open")
    } else {
        None
    }
}

#[cfg(test)]
#[path = "auth_cli_tests.rs"]
mod tests;
