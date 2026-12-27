use crate::away_mode::AwayModeState;
use crate::elicitation::ElicitationRegistration;
use crate::elicitation::ElicitationService;
use crate::session::session::Session;
use crate::session::turn_context::TurnContext;
use codex_features::Feature;
use codex_protocol::protocol::Event;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::ItemApproval;
use codex_protocol::protocol::SessionSource;
use codex_protocol::shell_guard::ShellGuardApprovalDecision;
use codex_protocol::shell_guard::ShellGuardApprovalKind;
use codex_protocol::shell_guard::ShellGuardApprovalRequestEvent;
use codex_protocol::shell_guard::ShellGuardRequestResolvedReason;
use codex_protocol::shell_guard::ShellGuardSecretDecision;
use codex_protocol::shell_guard::ShellGuardSecretKind;
use codex_protocol::shell_guard::ShellGuardSecretRequestEvent;
use codex_protocol::shell_guard::ShellGuardSecretValue;
use codex_shell_guard::GuardKind;
use codex_shell_guard::SecretString;
use codex_shell_guard::ShellGuardBroker;
use codex_shell_guard::ShellGuardBrokerConfig;
use codex_shell_guard::ShellGuardBrokerDecision;
use codex_shell_guard::ShellGuardHandler;
use codex_shell_guard::ShellGuardResolvedReason;
use codex_shell_guard::ShimRequest;
use std::collections::HashMap;
use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Weak;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;
use tokio::sync::Mutex;
use tokio::sync::oneshot;
use tokio::sync::watch;

pub(crate) fn active(turn: &TurnContext, environment_is_remote: bool) -> bool {
    !environment_is_remote
        && available(
            &turn.session_source,
            turn.config.features.get().enabled(Feature::ShellGuard),
        )
}

pub(crate) fn available(source: &SessionSource, enabled: bool) -> bool {
    cfg!(unix) && enabled && !matches!(source, SessionSource::Exec | SessionSource::Internal(_))
}

/// The aliases are staged together by arg0 before the runtime starts. Keep
/// their pinned executable identity for absolute and nested shell rewrites too.
pub(crate) struct GuardLaunch {
    pub(crate) socket: PathBuf,
    pub(crate) vcs_dir: PathBuf,
    pub(crate) sudo_dir: PathBuf,
    pub(crate) helper: PathBuf,
}

impl GuardLaunch {
    pub(crate) async fn prepare(
        session: &Arc<Session>,
        alias_dir: Option<&Path>,
    ) -> io::Result<Self> {
        let alias_dir =
            alias_dir.ok_or_else(|| io::Error::other("shell guard aliases unavailable"))?;
        Ok(Self {
            socket: session
                .services
                .shell_guard
                .ensure_socket(session, alias_dir)
                .await?,
            vcs_dir: alias_dir.join(codex_shell_guard::VCS_DIR_NAME),
            sudo_dir: alias_dir.join(codex_shell_guard::SUDO_DIR_NAME),
            helper: alias_dir.join(codex_shell_guard::PINNED_EXE_NAME),
        })
    }

    pub(crate) fn set_environment(&self, env: &mut HashMap<String, String>) {
        for (key, path) in [
            (codex_shell_guard::SOCKET_ENV_VAR, &self.socket),
            (codex_shell_guard::VCS_DIR_ENV_VAR, &self.vcs_dir),
            (codex_shell_guard::SUDO_DIR_ENV_VAR, &self.sudo_dir),
        ] {
            env.insert(key.to_owned(), path.to_string_lossy().into_owned());
        }
    }

    pub(crate) fn rewrite(
        &self,
        script: &str,
        thread_id: &str,
        item_id: &str,
        login: bool,
        skill_read_receipt: Option<&Path>,
    ) -> String {
        let script = codex_shell_guard::rewrite_script(
            script,
            &codex_shell_guard::RewriteConfig {
                helper_exe: &self.helper,
                socket_path: Some(&self.socket),
                skill_read_receipt,
                vcs_dir: Some(&self.vcs_dir),
                sudo_dir: Some(&self.sudo_dir),
                thread_id,
                item_id,
                force_rewrite_bare: false,
            },
        );
        if !login {
            return script;
        }
        // Login startup may put system binaries before our inherited aliases.
        // Restore precedence inside the chosen shell, after startup/snapshot,
        // including when the user configured a PATH of their own.
        let dirs = codex_shell_guard::protocol::shell_single_quote(&format!(
            "{}:{}",
            self.vcs_dir.display(),
            self.sudo_dir.display()
        ));
        format!(
            "case \"$PATH:\" in {dirs}:*) ;; *) export PATH={dirs}${{PATH:+:\"$PATH\"}} || exit 1 ;; esac; {script}"
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SessionApprovalKey {
    kind: GuardKind,
    executable: String,
    action_prefix: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ItemApprovalKey {
    item_id: String,
    kind: GuardKind,
    executable: String,
    argv: Vec<String>,
}

fn normalized_executable_name(executable: &str) -> String {
    Path::new(executable)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(executable)
        .to_owned()
}

fn extract_action_prefix(kind: GuardKind, executable: &str, argv: &[String]) -> Vec<String> {
    let args = match argv.first() {
        Some(first) if normalized_executable_name(first) == executable => &argv[1..],
        _ => argv,
    };
    match kind {
        GuardKind::RemoteWrite => match executable {
            "gh" | "glab" | "tea" => {
                let mut tokens = Vec::new();
                let mut skip_next = false;
                for arg in args {
                    if skip_next {
                        skip_next = false;
                        continue;
                    }
                    if arg == "--" {
                        break;
                    }
                    if arg.starts_with('-') {
                        if matches!(arg.as_str(), "-R" | "--repo" | "-h" | "--hostname" | "-C") {
                            skip_next = true;
                        }
                        continue;
                    }
                    tokens.push(arg.clone());
                    if tokens.len() >= 2 || tokens[0] == "api" {
                        break;
                    }
                }
                tokens
            }
            "git" => {
                let mut skip_next = false;
                for arg in args {
                    if skip_next {
                        skip_next = false;
                        continue;
                    }
                    if arg == "--" {
                        break;
                    }
                    if arg.starts_with('-') {
                        if matches!(
                            arg.as_str(),
                            "-C" | "-c"
                                | "--git-dir"
                                | "--work-tree"
                                | "--namespace"
                                | "--super-prefix"
                                | "--config-env"
                        ) {
                            skip_next = true;
                        }
                        continue;
                    }
                    return vec![arg.clone()];
                }
                Vec::new()
            }
            _ => args
                .iter()
                .find(|arg| !arg.starts_with('-'))
                .cloned()
                .into_iter()
                .collect(),
        },
        GuardKind::Sudo => {
            let mut skip_next = false;
            for arg in args {
                if skip_next {
                    skip_next = false;
                    continue;
                }
                if arg == "--" {
                    continue;
                }
                if arg.starts_with('-') {
                    if matches!(
                        arg.as_str(),
                        "-u" | "--user"
                            | "-g"
                            | "--group"
                            | "-C"
                            | "--close-from"
                            | "-D"
                            | "--chdir"
                            | "-p"
                            | "--prompt"
                            | "-T"
                            | "--command-timeout"
                    ) {
                        skip_next = true;
                    }
                    continue;
                }
                return vec![normalized_executable_name(arg)];
            }
            Vec::new()
        }
        GuardKind::SudoPassword | GuardKind::GpgPassphrase => Vec::new(),
    }
}

fn session_approval_key(request: &ShimRequest) -> Option<SessionApprovalKey> {
    if request.kind.is_secret() {
        return None;
    }
    let executable = normalized_executable_name(&request.executable);
    let action_prefix = extract_action_prefix(request.kind, &executable, &request.argv);
    Some(SessionApprovalKey {
        kind: request.kind,
        executable,
        action_prefix,
    })
}

struct PendingShellGuardEntry {
    sender: oneshot::Sender<ShellGuardBrokerDecision>,
    is_secret: bool,
    item: Option<(String, String)>,
    approval_key: Option<SessionApprovalKey>,
    item_approval_key: Option<ItemApprovalKey>,
    initial_pause: Option<ElicitationRegistration>,
}

/// Session-scoped owner of the local Unix socket broker and pending shell-guard
/// approval/secret channels.
#[derive(Default)]
pub(crate) struct ShellGuardService {
    broker: Mutex<Option<ShellGuardBroker>>,
    pending: Arc<Mutex<HashMap<String, PendingShellGuardEntry>>>,
    session_approvals: Arc<Mutex<HashSet<SessionApprovalKey>>>,
    item_approvals: Arc<Mutex<HashSet<ItemApprovalKey>>>,
    next_id: Arc<AtomicU64>,
}

struct SessionShellGuardRouter {
    session: Weak<Session>,
    pending: Arc<Mutex<HashMap<String, PendingShellGuardEntry>>>,
    session_approvals: Arc<Mutex<HashSet<SessionApprovalKey>>>,
    item_approvals: Arc<Mutex<HashSet<ItemApprovalKey>>>,
    next_id: Arc<AtomicU64>,
}

impl ShellGuardHandler for SessionShellGuardRouter {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn wait_for_timeout(&self, request_id: &str, remaining: Duration) {
        let Some(session) = self.session.upgrade() else {
            return;
        };
        let away = session.services.local_agent_runtime.away_mode.subscribe();
        let elicitations = session.services.elicitations.clone();
        drop(session);
        let initial_pause = self
            .pending
            .lock()
            .await
            .get_mut(request_id)
            .and_then(|entry| entry.initial_pause.take());
        wait_for_decision_timeout(away, elicitations, initial_pause, remaining).await;
    }

    async fn handle_request(
        &self,
        request: ShimRequest,
    ) -> Option<(String, oneshot::Receiver<ShellGuardBrokerDecision>)> {
        let session = self.session.upgrade()?;
        let approval_key = session_approval_key(&request);
        let item_id = (!request.item_id.is_empty()).then_some(request.item_id);
        let item_approval_key = if request.kind == GuardKind::RemoteWrite {
            item_id.as_ref().map(|item| ItemApprovalKey {
                item_id: item.clone(),
                kind: request.kind,
                executable: request.executable.clone(),
                argv: request.argv.clone(),
            })
        } else {
            None
        };
        // Once unified exec has yielded, its owner can differ from the active turn.
        let origin = match item_id.as_deref() {
            Some(item) => {
                session
                    .services
                    .unified_exec_manager
                    .command_turn(item)
                    .await
            }
            None => None,
        };
        let turn_id = match origin {
            Some(turn_id) => turn_id,
            None => session.last_started_turn_id().await,
        };
        let request_id = format!("sg-{}", self.next_id.fetch_add(1, Ordering::Relaxed) + 1);
        let started_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis() as i64)
            .unwrap_or_default();
        let is_secret = request.kind.is_secret();
        let allowed_for_session = match approval_key.as_ref() {
            Some(key) => self.session_approvals.lock().await.contains(key),
            None => false,
        };
        let allowed_for_item = if allowed_for_session {
            false
        } else {
            match item_approval_key.as_ref() {
                Some(key) => self.item_approvals.lock().await.contains(key),
                None => false,
            }
        };
        if allowed_for_session
            || allowed_for_item
            || (request.kind == GuardKind::RemoteWrite
                && session.remote_write_guard_disabled().await)
        {
            let (tx, rx) = oneshot::channel();
            let _ = tx.send(ShellGuardBrokerDecision::Allow);
            return Some((request_id, rx));
        }

        let (tx, rx) = oneshot::channel();
        let initial_pause = session
            .services
            .local_agent_runtime
            .away_mode
            .state()
            .enabled
            .then(|| session.services.elicitations.register());
        self.pending.lock().await.insert(
            request_id.clone(),
            PendingShellGuardEntry {
                sender: tx,
                is_secret,
                item: if is_secret {
                    None
                } else {
                    item_id.clone().map(|item| (turn_id.clone(), item))
                },
                approval_key,
                item_approval_key,
                initial_pause,
            },
        );

        let msg = match request.kind {
            GuardKind::RemoteWrite => {
                EventMsg::ShellGuardApprovalRequest(ShellGuardApprovalRequestEvent {
                    request_id: request_id.clone(),
                    turn_id: turn_id.clone(),
                    item_id,
                    started_at_ms,
                    kind: ShellGuardApprovalKind::RemoteWrite,
                    cwd: request.cwd,
                    executable: request.executable,
                    argv: request.argv,
                })
            }
            GuardKind::Sudo => {
                EventMsg::ShellGuardApprovalRequest(ShellGuardApprovalRequestEvent {
                    request_id: request_id.clone(),
                    turn_id: turn_id.clone(),
                    item_id,
                    started_at_ms,
                    kind: ShellGuardApprovalKind::Sudo,
                    cwd: request.cwd,
                    executable: request.executable,
                    argv: request.argv,
                })
            }
            GuardKind::SudoPassword => {
                EventMsg::ShellGuardSecretRequest(ShellGuardSecretRequestEvent {
                    request_id: request_id.clone(),
                    turn_id: turn_id.clone(),
                    item_id,
                    started_at_ms,
                    kind: ShellGuardSecretKind::SudoPassword,
                    cwd: request.cwd,
                    executable: request.executable,
                    argv: request.argv,
                })
            }
            GuardKind::GpgPassphrase => {
                EventMsg::ShellGuardSecretRequest(ShellGuardSecretRequestEvent {
                    request_id: request_id.clone(),
                    turn_id: turn_id.clone(),
                    item_id,
                    started_at_ms,
                    kind: ShellGuardSecretKind::GpgPassphrase,
                    cwd: request.cwd,
                    executable: request.executable,
                    argv: request.argv,
                })
            }
        };

        session
            .send_event_raw_without_materializing_rollout(Event { id: turn_id, msg })
            .await;

        Some((request_id, rx))
    }

    async fn handle_resolved(&self, request_id: String, reason: ShellGuardResolvedReason) {
        self.pending.lock().await.remove(&request_id);
        let Some(session) = self.session.upgrade() else {
            return;
        };
        let turn_id = session.last_started_turn_id().await;
        let mapped = match reason {
            ShellGuardResolvedReason::Withdrawn => ShellGuardRequestResolvedReason::Withdrawn,
            ShellGuardResolvedReason::TimedOut => ShellGuardRequestResolvedReason::TimedOut,
        };
        session
            .send_event_raw_without_materializing_rollout(Event {
                id: turn_id,
                msg: EventMsg::ShellGuardRequestResolved {
                    request_id,
                    reason: mapped,
                },
            })
            .await;
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn wait_for_decision_timeout(
    mut away: watch::Receiver<AwayModeState>,
    elicitations: ElicitationService,
    mut pause: Option<ElicitationRegistration>,
    mut remaining: Duration,
) {
    loop {
        if away.borrow_and_update().enabled {
            pause.get_or_insert_with(|| elicitations.register());
            if away.wait_for(|state| !state.enabled).await.is_err() {
                return;
            }
        } else {
            drop(pause.take());
            let start = tokio::time::Instant::now();
            tokio::select! {
                biased;
                change = away.changed() => {
                    if change.is_err() {
                        return;
                    }
                    remaining = remaining.saturating_sub(start.elapsed());
                }
                () = tokio::time::sleep(remaining) => return,
            }
        }
    }
}

impl ShellGuardService {
    /// Lazily starts the per-session local Unix socket broker and returns its path.
    #[expect(
        clippy::await_holding_invalid_type,
        reason = "serialize lazy broker startup across concurrent shell invocations"
    )]
    #[tracing::instrument(level = "debug", skip(self, session))]
    async fn ensure_socket(&self, session: &Arc<Session>, alias_dir: &Path) -> io::Result<PathBuf> {
        let mut guard = self.broker.lock().await;
        if let Some(broker) = guard.as_ref() {
            return Ok(broker.socket_path().to_path_buf());
        }
        #[cfg(unix)]
        {
            let alias_dir = alias_dir.to_path_buf();
            tokio::task::spawn_blocking(move || codex_shell_guard::stage_aliases(&alias_dir))
                .await
                .map_err(io::Error::other)??;
        }
        let router = Arc::new(SessionShellGuardRouter {
            session: Arc::downgrade(session),
            pending: Arc::clone(&self.pending),
            session_approvals: Arc::clone(&self.session_approvals),
            item_approvals: Arc::clone(&self.item_approvals),
            next_id: Arc::clone(&self.next_id),
        });
        let broker = ShellGuardBroker::start(router, ShellGuardBrokerConfig::default()).await?;
        let socket_path = broker.socket_path().to_path_buf();
        *guard = Some(broker);
        Ok(socket_path)
    }

    pub(crate) async fn resolve_approval(
        &self,
        session: &Session,
        id: &str,
        decision: ShellGuardApprovalDecision,
        reason: Option<String>,
        answered: bool,
    ) {
        let Some(entry) = self.pending.lock().await.remove(id) else {
            return;
        };
        if entry.is_secret {
            let _ = entry.sender.send(ShellGuardBrokerDecision::Deny(
                "invalid response type".to_owned(),
            ));
            return;
        }
        let item_approval_key = entry.item_approval_key;
        if answered
            && let Some((turn_id, item_id)) = entry.item
            && !entry.sender.is_closed()
        {
            let approval = match decision {
                ShellGuardApprovalDecision::Accept => ItemApproval::Approved,
                ShellGuardApprovalDecision::AcceptForSession => ItemApproval::ApprovedForSession,
                ShellGuardApprovalDecision::Decline => ItemApproval::Denied,
            };
            session
                .record_item_approval(&turn_id, item_id, approval)
                .await;
        }
        match decision {
            ShellGuardApprovalDecision::AcceptForSession => {
                if let Some(key) = entry.approval_key {
                    self.session_approvals.lock().await.insert(key);
                }
            }
            ShellGuardApprovalDecision::Accept => {
                if let Some(key) = item_approval_key {
                    self.item_approvals.lock().await.insert(key);
                }
            }
            _ => {}
        }
        let broker_decision = match decision {
            ShellGuardApprovalDecision::Accept | ShellGuardApprovalDecision::AcceptForSession => {
                ShellGuardBrokerDecision::Allow
            }
            ShellGuardApprovalDecision::Decline => ShellGuardBrokerDecision::Deny(
                reason.unwrap_or_else(|| "user denied this command without a reason".to_owned()),
            ),
        };
        let _ = entry.sender.send(broker_decision);
    }

    pub(crate) async fn resolve_secret(
        &self,
        id: &str,
        decision: ShellGuardSecretDecision,
        secret: Option<ShellGuardSecretValue>,
        reason: Option<String>,
    ) {
        let Some(entry) = self.pending.lock().await.remove(id) else {
            return;
        };
        if !entry.is_secret {
            let _ = entry.sender.send(ShellGuardBrokerDecision::Deny(
                "invalid response type".to_owned(),
            ));
            return;
        }
        let broker_decision = match (decision, secret) {
            (ShellGuardSecretDecision::Provide, Some(secret)) => {
                ShellGuardBrokerDecision::ProvideSecret(SecretString::new(secret.into_inner()))
            }
            _ => ShellGuardBrokerDecision::Deny(
                reason.unwrap_or_else(|| "authentication denied".to_owned()),
            ),
        };
        let _ = entry.sender.send(broker_decision);
    }

    pub(crate) async fn shutdown(&self) {
        let pending = std::mem::take(&mut *self.pending.lock().await);
        for (_, entry) in pending {
            let _ = entry
                .sender
                .send(ShellGuardBrokerDecision::Deny("session closed".to_owned()));
        }
        let broker = self.broker.lock().await.take();
        if let Some(broker) = broker {
            broker.shutdown().await;
        }
    }
}

#[cfg(test)]
#[path = "shell_guard_tests.rs"]
mod tests;
