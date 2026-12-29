//! End-to-end thread and turn lifecycle handlers for native external backends
//! (ADR-0005, currently gemini-web).
//!
//! External-backed threads live in the same codex-state SQLite DB and standard
//! rollout-*.jsonl files as native Codex threads, and broadcast standard
//! ServerNotifications (ThreadStarted, ThreadStatusChanged, TurnStarted,
//! ItemStarted, AgentMessageDelta, ReasoningTextDelta, ItemCompleted,
//! TurnCompleted) so every UI projection works with zero parallel state.

use crate::error_code::INTERNAL_ERROR_CODE;
use crate::error_code::INVALID_REQUEST_ERROR_CODE;
use crate::external_backend::ExternalBackendManager;
use crate::external_backend::ExternalRunnerEvent;
use crate::external_backend::ExternalTurnAttachment;
use crate::external_backend::RolloverPreloadPayload;
use crate::external_backend::apply_thread_capabilities;
use crate::outgoing_message::ConnectionRequestId;
use crate::outgoing_message::OutgoingMessageSender;
use base64::Engine as _;
use chrono::Utc;
use codex_app_server_protocol::AgentMessageDeltaNotification;
use codex_app_server_protocol::ApprovalsReviewer;
use codex_app_server_protocol::AskForApproval;
use codex_app_server_protocol::ImageReference;
use codex_app_server_protocol::ItemCompletedNotification;
use codex_app_server_protocol::ItemStartedNotification;
use codex_app_server_protocol::JSONRPCErrorError;
use codex_app_server_protocol::ReasoningTextDeltaNotification;
use codex_app_server_protocol::SandboxPolicy;
use codex_app_server_protocol::ServerNotification;
use codex_app_server_protocol::Thread;
use codex_app_server_protocol::ThreadItemPayload;
use codex_app_server_protocol::ThreadResumeResponse;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::ThreadStartResponse;
use codex_app_server_protocol::ThreadStartedNotification;
use codex_app_server_protocol::ThreadStatus;
use codex_app_server_protocol::ThreadStatusChangedNotification;
use codex_app_server_protocol::Turn;
use codex_app_server_protocol::TurnCompletedNotification;
use codex_app_server_protocol::TurnError;
use codex_app_server_protocol::TurnItemsView;
use codex_app_server_protocol::TurnStartParams;
use codex_app_server_protocol::TurnStartResponse;
use codex_app_server_protocol::TurnStartedNotification;
use codex_app_server_protocol::TurnStatus;
use codex_app_server_protocol::UserInput;
use codex_core::ThreadManager;
use codex_core::config::Config;
use codex_model_provider_info::GEMINI_WEB_PROVIDER_ID;
use codex_protocol::ThreadId;
use codex_protocol::config_types::MultiAgentMode;
use codex_protocol::protocol::AgentMessageEvent;
use codex_protocol::protocol::AgentReasoningEvent;
use codex_protocol::protocol::ContextCompactedEvent;
use codex_protocol::protocol::ErrorEvent;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::SessionMeta;
use codex_protocol::protocol::SessionMetaLine;
use codex_protocol::protocol::SessionSource;
use codex_protocol::protocol::TurnCompleteEvent;
use codex_protocol::protocol::TurnStartedEvent;
use codex_protocol::protocol::UserMessageEvent;
use codex_rollout::RolloutItem;
use codex_rollout::append_rollout_item_to_path;
use codex_skills::SkillMetadata;
use codex_state::StateRuntime;
use codex_state::ThreadExternalBackend;
use codex_state::ThreadMetadataBuilder;
use codex_thread_store::ReadThreadParams as StoreReadThreadParams;
use codex_thread_store::ThreadStore;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path_uri::LegacyAppPathString;
use codex_utils_path_uri::PathUri;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::warn;

fn internal_error(message: String) -> JSONRPCErrorError {
    JSONRPCErrorError {
        code: INTERNAL_ERROR_CODE,
        message,
        data: None,
    }
}

fn invalid_request(message: String) -> JSONRPCErrorError {
    JSONRPCErrorError {
        code: INVALID_REQUEST_ERROR_CODE,
        message,
        data: None,
    }
}

/// Computes the canonical sessions/YYYY/MM/DD/rollout-<ts>-<id>.jsonl path
/// under codex_home.
pub(crate) fn allocate_external_rollout_path(
    codex_home: &Path,
    thread_id: ThreadId,
    now: chrono::DateTime<Utc>,
) -> PathBuf {
    let dir = codex_home
        .join("sessions")
        .join(now.format("%Y").to_string())
        .join(now.format("%m").to_string())
        .join(now.format("%d").to_string());
    let filename = format!(
        "rollout-{}-{thread_id}.jsonl",
        now.format("%Y-%m-%dT%H-%M-%S")
    );
    dir.join(filename)
}

/// Initializes a new rollout file with a SessionMeta line and returns its path.
pub(crate) async fn init_external_rollout(
    codex_home: &Path,
    thread_id: ThreadId,
    cwd: &Path,
    now: chrono::DateTime<Utc>,
) -> anyhow::Result<PathBuf> {
    let rollout_path = allocate_external_rollout_path(codex_home, thread_id, now);
    if let Some(parent) = rollout_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::File::create(&rollout_path).await?;
    let meta_item = RolloutItem::SessionMeta(Box::new(SessionMetaLine {
        meta: SessionMeta {
            id: thread_id,
            session_id: thread_id.into(),
            timestamp: now.to_rfc3339(),
            cwd: cwd.to_path_buf(),
            originator: "mekugi-app-server".to_string(),
            cli_version: env!("CARGO_PKG_VERSION").to_string(),
            source: SessionSource::Exec,
            model_provider: Some(GEMINI_WEB_PROVIDER_ID.to_string()),
            ..SessionMeta::default()
        },
        git: None,
    }));
    append_rollout_item_to_path(&rollout_path, &meta_item).await?;
    Ok(rollout_path)
}

/// Handles thread/start when modelProvider == gemini-web.
pub(crate) async fn start_gemini_web_thread(
    config: &Config,
    state_db: &StateRuntime,
    thread_store: &dyn ThreadStore,
    outgoing: &OutgoingMessageSender,
    request_id: ConnectionRequestId,
    params: &ThreadStartParams,
) -> Result<(), JSONRPCErrorError> {
    let thread_id = ThreadId::new();
    let now = Utc::now();
    let cwd: AbsolutePathBuf = match params.cwd.as_deref() {
        Some(raw) if !raw.is_empty() => AbsolutePathBuf::from_absolute_path(PathBuf::from(raw))
            .map_err(|err| invalid_request(format!("invalid cwd {raw}: {err}")))?,
        _ => config.cwd.clone(),
    };
    let model = params
        .model
        .clone()
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| "gemini-web".to_string());

    let rollout_path = init_external_rollout(&config.codex_home, thread_id, cwd.as_path(), now)
        .await
        .map_err(|err| internal_error(format!("failed to create gemini-web rollout: {err}")))?;

    let metadata =
        ThreadMetadataBuilder::new(thread_id, rollout_path.clone(), now, SessionSource::Exec)
            .with_model_provider(Some(GEMINI_WEB_PROVIDER_ID.to_string()))
            .with_cwd(cwd.to_path_buf())
            .with_cli_version(env!("CARGO_PKG_VERSION").to_string())
            .build(GEMINI_WEB_PROVIDER_ID);

    state_db
        .upsert_thread(&metadata)
        .await
        .map_err(|err| internal_error(format!("failed to persist gemini-web thread: {err}")))?;

    state_db
        .upsert_thread_external_backend(&ThreadExternalBackend {
            thread_id,
            backend_kind: GEMINI_WEB_PROVIDER_ID.to_string(),
            remote_session_id: None,
            remote_response_id: None,
            remote_choice_id: None,
            account_id: None,
            pending_preload_json: None,
            backend_metadata_json: Some(serde_json::json!({ "model": model }).to_string()),
            updated_at: now.timestamp(),
        })
        .await
        .map_err(|err| {
            internal_error(format!(
                "failed to persist gemini-web external backend row: {err}"
            ))
        })?;

    let mut thread = read_external_thread(thread_store, thread_id, false, &cwd).await?;
    thread.status = ThreadStatus::Idle;
    apply_thread_capabilities(&mut thread);

    let cwd_api = LegacyAppPathString::from(cwd.clone());
    let response = ThreadStartResponse {
        thread: thread.clone(),
        disabled_plugin_ids: Vec::new(),
        remote_write_guard: None,
        model,
        model_provider: GEMINI_WEB_PROVIDER_ID.to_string(),
        service_tier: None,
        cwd: cwd_api,
        runtime_workspace_roots: Vec::new(),
        instruction_sources: Vec::new(),
        approval_policy: AskForApproval::Never,
        approvals_reviewer: ApprovalsReviewer::User,
        sandbox: SandboxPolicy::ReadOnly {
            network_access: false,
        },
        active_permission_profile: None,
        reasoning_effort: None,
        multi_agent_mode: MultiAgentMode::ExplicitRequestOnly,
    };

    let mut notif_thread = thread;
    notif_thread.turns.clear();
    outgoing.send_response(request_id, response).await;
    outgoing
        .send_server_notification(ServerNotification::ThreadStarted(
            ThreadStartedNotification {
                thread: notif_thread,
            },
        ))
        .await;
    Ok(())
}

/// Handles thread/resume for an existing gemini-web thread.
pub(crate) async fn resume_gemini_web_thread(
    config: &Config,
    state_db: &StateRuntime,
    thread_store: &dyn ThreadStore,
    outgoing: &OutgoingMessageSender,
    request_id: Option<ConnectionRequestId>,
    thread_id: ThreadId,
) -> Result<(), JSONRPCErrorError> {
    let ext = state_db
        .get_thread_external_backend(thread_id)
        .await
        .map_err(|err| internal_error(format!("failed to read external backend row: {err}")))?
        .ok_or_else(|| invalid_request(format!("external backend row missing for {thread_id}")))?;

    let mut thread = read_external_thread(thread_store, thread_id, true, &config.cwd).await?;
    thread.status = ThreadStatus::Idle;
    apply_thread_capabilities(&mut thread);

    let Some(request_id) = request_id else {
        return Ok(());
    };

    let model = extract_remote_model(&ext).unwrap_or_else(|| "gemini-web".to_string());
    let response = ThreadResumeResponse {
        cwd: thread.cwd.clone(),
        thread,
        disabled_plugin_ids: Vec::new(),
        remote_write_guard: None,
        model,
        model_provider: GEMINI_WEB_PROVIDER_ID.to_string(),
        service_tier: None,
        runtime_workspace_roots: Vec::new(),
        instruction_sources: Vec::new(),
        approval_policy: AskForApproval::Never,
        approvals_reviewer: ApprovalsReviewer::User,
        sandbox: SandboxPolicy::ReadOnly {
            network_access: false,
        },
        active_permission_profile: None,
        reasoning_effort: None,
        multi_agent_mode: MultiAgentMode::ExplicitRequestOnly,
        initial_turns_page: None,
        turns_backwards_cursor: None,
        items_backwards_cursor: None,
        items_revision: None,
    };
    outgoing.send_response(request_id, response).await;
    Ok(())
}

async fn read_external_thread(
    thread_store: &dyn ThreadStore,
    thread_id: ThreadId,
    include_history: bool,
    fallback_cwd: &AbsolutePathBuf,
) -> Result<Thread, JSONRPCErrorError> {
    let stored = thread_store
        .read_thread(StoreReadThreadParams {
            thread_id,
            include_archived: true,
            include_history,
        })
        .await
        .map_err(|err| internal_error(format!("failed to read gemini-web thread: {err}")))?;
    let (mut thread, _) = crate::request_processors::thread_processor::thread_from_stored_thread(
        stored,
        GEMINI_WEB_PROVIDER_ID,
        fallback_cwd,
    )?;
    if thread.model_provider.is_empty() {
        thread.model_provider = GEMINI_WEB_PROVIDER_ID.to_string();
    }
    Ok(thread)
}

fn extract_remote_model(ext: &ThreadExternalBackend) -> Option<String> {
    ext.backend_metadata_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|v| v.get("model").and_then(|m| m.as_str()).map(str::to_string))
}

const MAX_INLINED_TEXT_FILE_BYTES: usize = 512 * 1024;

/// Output of preparing a UserInput list for an external turn runner while
/// keeping the rollout representation intact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreparedExternalTurnInput {
    /// Plain user text persisted to rollout UserMessageEvent.
    pub(crate) rollout_message: String,
    /// Effective prompt sent to the runner (user text + attached skills & text files).
    pub(crate) prompt_for_runner: String,
    /// Binary/media attachments forwarded to the runner for upload.
    pub(crate) attachments: Vec<ExternalTurnAttachment>,
}

fn infer_mime_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("pdf") => "application/pdf",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        _ => "application/octet-stream",
    }
}

fn is_binary_media_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some(
            "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "pdf"
                | "mp3"
                | "wav"
                | "ogg"
                | "mp4"
                | "webm"
        )
    )
}

fn parse_base64_data_url(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    if !meta.ends_with(";base64") {
        return None;
    }
    let mime = meta
        .strip_suffix(";base64")
        .unwrap_or("application/octet-stream");
    let mime = if mime.is_empty() {
        "application/octet-stream"
    } else {
        mime
    };
    Some((mime.to_string(), data.to_string()))
}

fn is_text_mime(mime: &str) -> bool {
    mime.starts_with("text/")
        || matches!(
            mime,
            "application/json" | "application/xml" | "application/javascript"
        )
}

fn resolve_skill_markdown_path(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join("SKILL.md")
    } else {
        path.to_path_buf()
    }
}

async fn read_regular_utf8_file(path: &Path) -> Option<String> {
    let meta = tokio::fs::symlink_metadata(path).await.ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let text = tokio::fs::read_to_string(path).await.ok()?;
    if text.trim().is_empty() {
        return None;
    }
    Some(text)
}

/// Collects standing instruction files (CORE.md, INDEX.md, ~/.codex/AGENTS.md,
/// <cwd>/AGENTS.md) matching Codex / Gemini ACP conventions.
pub(crate) async fn collect_standing_instructions(
    home_dir: Option<&Path>,
    codex_home: &Path,
    cwd: &Path,
) -> Option<String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(home) = home_dir {
        candidates.push(home.join(".agents").join("memories").join("CORE.md"));
        candidates.push(home.join(".agents").join("memories").join("INDEX.md"));
        candidates.push(home.join(".codex").join("AGENTS.md"));
    }
    let codex_agents = codex_home.join("AGENTS.md");
    if !candidates.contains(&codex_agents) {
        candidates.push(codex_agents);
    }
    if cwd.is_absolute() {
        let cwd_agents = cwd.join("AGENTS.md");
        if !candidates.contains(&cwd_agents) {
            candidates.push(cwd_agents);
        }
    }

    let mut seen = HashSet::new();
    let mut sections = Vec::new();
    for path in candidates {
        let canonical = tokio::fs::canonicalize(&path)
            .await
            .unwrap_or_else(|_| path.clone());
        if !seen.insert(canonical) {
            continue;
        }
        if let Some(text) = read_regular_utf8_file(&path).await {
            sections.push(format!("### {}\n\n{}", path.display(), text.trim()));
        }
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

/// Renders the discovered Codex skill catalog into a concise prompt section.
pub(crate) fn render_skill_catalog_section(
    skills: &[SkillMetadata],
    disabled_paths: &HashSet<PathUri>,
) -> Option<String> {
    let mut lines = Vec::new();
    for skill in skills {
        if disabled_paths.contains(&skill.path_to_skills_md) {
            continue;
        }
        let path_str = skill.path_to_skills_md.to_string();
        let desc = skill
            .short_description
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(skill.description.as_str())
            .trim();
        if desc.is_empty() {
            lines.push(format!("- {}: (file: {})", skill.name, path_str));
        } else {
            lines.push(format!("- {}: {} (file: {})", skill.name, desc, path_str));
        }
    }
    if lines.is_empty() {
        None
    } else {
        Some(format!(
            "## Skills\nA skill is a set of local instructions stored in a SKILL.md file.\n### Available skills\n{}",
            lines.join("\n")
        ))
    }
}

/// Gemini-only operational guidance injected into native gemini-web threads.
pub(crate) const GEMINI_WEB_TREATMENT: &str = "Never dump base64 or binary blobs via text() in Devbox exec scripts; reference local file paths instead.";

/// Builds the first-turn / rollover instruction bundle for a native gemini-web
/// thread: config base instructions + standing instruction files + Codex skill
/// catalog + Gemini-only treatment loaded through codex-skills-extension.
pub(crate) async fn build_first_turn_context(
    config: &Config,
    thread_manager: &ThreadManager,
    cwd: &AbsolutePathBuf,
) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(base) = config.base_instructions.as_deref() {
        let trimmed = base.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_string());
        }
    }

    let home_dir = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(standing) =
        collect_standing_instructions(home_dir.as_deref(), &config.codex_home, cwd.as_path()).await
    {
        parts.push(standing);
    }

    let skills_service = thread_manager.skills_service();
    let plugins_manager = thread_manager.plugins_manager();
    let fs = thread_manager
        .environment_manager()
        .default_environment()
        .map(|environment| environment.get_filesystem());
    let plugins_input = config.plugins_config_input();
    let plugins = plugins_manager.plugins_for_config(&plugins_input).await;
    let plugin_skill_snapshots = plugins_manager.plugin_skill_snapshots_for_config(&plugins_input);
    let mut skills_input = codex_skills_extension::HostSkillsLoadInput::new(
        cwd.clone(),
        plugins.effective_plugin_skill_roots(),
        config.config_layer_stack.clone(),
    )
    .with_plugin_skill_snapshots(plugin_skill_snapshots);
    if let Some(environment_id) = thread_manager
        .environment_manager()
        .default_environment_id()
    {
        skills_input = skills_input.with_environment_id(environment_id);
    }
    let skills_request = skills_service.for_request();
    let snapshot = skills_request
        .snapshot_for_cwd(&skills_input, false, fs)
        .await;
    let outcome = snapshot.outcome();
    if let Some(catalog) = render_skill_catalog_section(&outcome.skills, &outcome.disabled_paths) {
        parts.push(catalog);
    }

    parts.push(GEMINI_WEB_TREATMENT.to_string());

    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n"))
    }
}

/// Resolves UserInput items (Text, Skill, Mention, LocalImage, Image, File,
/// LocalFile) into the prompt + media attachments sent to native-runner.ts
/// while keeping the plain user text intact for rollout persistence.
pub(crate) async fn prepare_external_turn_input(
    input: &[UserInput],
    cwd: &Path,
) -> PreparedExternalTurnInput {
    let mut text_parts: Vec<String> = Vec::new();
    let mut extra_sections: Vec<String> = Vec::new();
    let mut attachments: Vec<ExternalTurnAttachment> = Vec::new();
    let mut seen_skills: HashSet<PathBuf> = HashSet::new();
    let mut seen_files: HashSet<PathBuf> = HashSet::new();

    for item in input {
        match item {
            UserInput::Text { text, .. } => {
                text_parts.push(text.clone());
            }
            UserInput::Skill { name, path } => {
                let skill_path = resolve_skill_markdown_path(path);
                let canonical = tokio::fs::canonicalize(&skill_path)
                    .await
                    .unwrap_or_else(|_| skill_path.clone());
                if !seen_skills.insert(canonical) {
                    continue;
                }
                match tokio::fs::read_to_string(&skill_path).await {
                    Ok(contents) => {
                        extra_sections.push(format!(
                            "<skill>\n<name>{name}</name>\n<path>{}</path>\n{}\n</skill>",
                            skill_path.display(),
                            contents.trim()
                        ));
                    }
                    Err(err) => {
                        warn!(skill = %name, path = %skill_path.display(), error = %err, "failed to read selected skill for gemini-web turn");
                    }
                }
            }
            UserInput::LocalImage { path, .. } => {
                let resolved = if path.is_absolute() {
                    path.clone()
                } else {
                    cwd.join(path)
                };
                if let Ok(bytes) = tokio::fs::read(&resolved).await {
                    let name = resolved
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("image.png")
                        .to_string();
                    attachments.push(ExternalTurnAttachment {
                        name,
                        mime_type: infer_mime_type(&resolved).to_string(),
                        data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
                    });
                }
            }
            UserInput::Image { image, .. } => match image {
                ImageReference::Inline { url } => {
                    if let Some((mime_type, data_base64)) = parse_base64_data_url(url) {
                        let ext = mime_type.strip_prefix("image/").unwrap_or("png");
                        attachments.push(ExternalTurnAttachment {
                            name: format!("image.{ext}"),
                            mime_type,
                            data_base64,
                        });
                    } else {
                        extra_sections.push(format!("[Attached image: {url}]"));
                    }
                }
                ImageReference::File { file_id } => {
                    extra_sections.push(format!("[Attached image file: {file_id}]"));
                }
            },
            UserInput::File { name, url } => {
                if let Some((mime_type, data_base64)) = parse_base64_data_url(url) {
                    if is_text_mime(&mime_type)
                        && let Ok(bytes) =
                            base64::engine::general_purpose::STANDARD.decode(&data_base64)
                        && let Ok(text) = String::from_utf8(bytes)
                    {
                        extra_sections.push(format!("<file path=\"{name}\">\n{text}\n</file>"));
                    } else {
                        attachments.push(ExternalTurnAttachment {
                            name: name.clone(),
                            mime_type,
                            data_base64,
                        });
                    }
                }
            }
            UserInput::LocalFile { path } => {
                attach_local_file_path(
                    path,
                    cwd,
                    &mut seen_files,
                    &mut extra_sections,
                    &mut attachments,
                )
                .await;
            }
            UserInput::Mention { path, .. } => {
                let candidate = Path::new(path);
                attach_local_file_path(
                    candidate,
                    cwd,
                    &mut seen_files,
                    &mut extra_sections,
                    &mut attachments,
                )
                .await;
            }
            UserInput::Audio { .. } | UserInput::LocalAudio { .. } => {}
        }
    }

    let rollout_message = text_parts.join("\n");
    let prompt_for_runner = if extra_sections.is_empty() {
        rollout_message.clone()
    } else if rollout_message.trim().is_empty() {
        extra_sections.join("\n\n")
    } else {
        format!("{}\n\n{}", rollout_message, extra_sections.join("\n\n"))
    };

    PreparedExternalTurnInput {
        rollout_message,
        prompt_for_runner,
        attachments,
    }
}

async fn attach_local_file_path(
    raw_path: &Path,
    cwd: &Path,
    seen_files: &mut HashSet<PathBuf>,
    extra_sections: &mut Vec<String>,
    attachments: &mut Vec<ExternalTurnAttachment>,
) {
    let resolved = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        cwd.join(raw_path)
    };
    let canonical = tokio::fs::canonicalize(&resolved)
        .await
        .unwrap_or_else(|_| resolved.clone());
    if !seen_files.insert(canonical) {
        return;
    }
    let Ok(bytes) = tokio::fs::read(&resolved).await else {
        return;
    };
    if is_binary_media_path(&resolved) {
        let name = resolved
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment.bin")
            .to_string();
        attachments.push(ExternalTurnAttachment {
            name,
            mime_type: infer_mime_type(&resolved).to_string(),
            data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        });
        return;
    }
    match String::from_utf8(bytes) {
        Ok(mut text) => {
            if text.len() > MAX_INLINED_TEXT_FILE_BYTES {
                let mut end = MAX_INLINED_TEXT_FILE_BYTES;
                while !text.is_char_boundary(end) && end > 0 {
                    end -= 1;
                }
                text.truncate(end);
                text.push_str("\n... [truncated]");
            }
            extra_sections.push(format!(
                "<file path=\"{}\">\n{text}\n</file>",
                raw_path.display()
            ));
        }
        Err(err) => {
            let bytes = err.into_bytes();
            let name = resolved
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("attachment.bin")
                .to_string();
            attachments.push(ExternalTurnAttachment {
                name,
                mime_type: infer_mime_type(&resolved).to_string(),
                data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            });
        }
    }
}

/// Appends a ContextCompacted marker to the rollout file and broadcasts a
/// ContextCompaction item completion notification after a Gemini Web rollover.
pub(crate) async fn record_gemini_web_context_reset(
    state_db: &StateRuntime,
    outgoing: &OutgoingMessageSender,
    thread_id: ThreadId,
) {
    let now_ms = Utc::now().timestamp_millis();
    let item_id = format!("compact-{}", uuid::Uuid::now_v7());
    let turn_id = format!("compact-turn-{}", uuid::Uuid::now_v7());
    if let Ok(Some(meta)) = state_db.get_thread(thread_id).await {
        let item = RolloutItem::EventMsg(EventMsg::ContextCompacted(ContextCompactedEvent));
        if let Err(err) = append_rollout_item_to_path(&meta.rollout_path, &item).await {
            warn!(%thread_id, error = %err, "failed to append gemini-web context reset marker");
        }
    }
    outgoing
        .send_server_notification(ServerNotification::ItemCompleted(
            ItemCompletedNotification::new(
                thread_id.to_string(),
                turn_id,
                ThreadItemPayload::ContextCompaction {
                    id: item_id,
                    summary_free: true,
                    context_tokens: None,
                    context_window: None,
                    summary: None,
                    source_acquisition: None,
                },
                Some(now_ms),
                now_ms,
            ),
        ))
        .await;
}

/// Handles turn/start for a gemini-web thread.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn start_gemini_web_turn(
    config: Arc<Config>,
    thread_manager: Arc<ThreadManager>,
    external_backend: Arc<ExternalBackendManager>,
    state_db: Arc<StateRuntime>,
    outgoing: Arc<OutgoingMessageSender>,
    thread_id: ThreadId,
    params: TurnStartParams,
) -> Result<TurnStartResponse, JSONRPCErrorError> {
    let ext = state_db
        .get_thread_external_backend(thread_id)
        .await
        .map_err(|err| internal_error(format!("failed to read external backend row: {err}")))?
        .ok_or_else(|| invalid_request(format!("external backend row missing for {thread_id}")))?;
    let meta = state_db
        .get_thread(thread_id)
        .await
        .map_err(|err| internal_error(format!("failed to read thread metadata: {err}")))?
        .ok_or_else(|| invalid_request(format!("thread metadata missing for {thread_id}")))?;

    let prepared = prepare_external_turn_input(&params.input, &meta.cwd).await;
    let first_turn_preload =
        if ext.remote_session_id.is_none() && ext.pending_preload_json.is_none() {
            let thread_cwd = AbsolutePathBuf::from_absolute_path(meta.cwd.clone())
                .unwrap_or_else(|_| config.cwd.clone());
            build_first_turn_context(config.as_ref(), thread_manager.as_ref(), &thread_cwd)
                .await
                .map(|instructions| RolloverPreloadPayload {
                    instructions: Some(instructions),
                    sources: Vec::new(),
                    previous_preload_source: None,
                })
        } else {
            None
        };
    let rollout_message = prepared.rollout_message;
    let prompt_for_runner = prepared.prompt_for_runner;
    let attachments = prepared.attachments;
    let turn_id = uuid::Uuid::now_v7().to_string();
    let started_at_utc = Utc::now();
    let started_at_sec = started_at_utc.timestamp();
    let started_at_ms = started_at_utc.timestamp_millis();

    let initial_turn = Turn {
        id: turn_id.clone(),
        root_turn_id: Some(turn_id.clone()),
        items: Vec::new(),
        items_view: TurnItemsView::Full,
        status: TurnStatus::InProgress,
        error: None,
        started_at: Some(started_at_sec),
        completed_at: None,
        duration_ms: None,
    };

    let model = params.model.clone().or_else(|| extract_remote_model(&ext));
    let cwd = meta.cwd.to_string_lossy().to_string();
    let rollout_path = meta.rollout_path.clone();
    let client_user_message_id = params.client_user_message_id.clone();
    let user_input = params.input;
    let turn_for_task = initial_turn.clone();
    let meta_for_task = meta;

    tokio::spawn(async move {
        let thread_id_str = thread_id.to_string();
        outgoing
            .send_server_notification(ServerNotification::ThreadStatusChanged(
                ThreadStatusChangedNotification {
                    thread_id: thread_id_str.clone(),
                    status: ThreadStatus::Active {
                        active_flags: Vec::new(),
                    },
                },
            ))
            .await;

        outgoing
            .send_server_notification(ServerNotification::TurnStarted(TurnStartedNotification {
                thread_id: thread_id_str.clone(),
                turn: turn_for_task,
            }))
            .await;

        let turn_started_rollout = RolloutItem::EventMsg(EventMsg::TurnStarted(TurnStartedEvent {
            turn_attribution: None,
            turn_id: turn_id.clone(),
            root_turn_id: Some(turn_id.clone()),
            trace_id: None,
            started_at: Some(started_at_sec),
            model_context_window: None,
        }));
        let user_msg_rollout = RolloutItem::EventMsg(EventMsg::UserMessage(UserMessageEvent {
            client_id: client_user_message_id.clone(),
            message: rollout_message,
            ..UserMessageEvent::default()
        }));
        append_and_index(
            &rollout_path,
            &state_db,
            &meta_for_task,
            &[turn_started_rollout, user_msg_rollout],
        )
        .await;

        let user_item_id = format!("user-{}", uuid::Uuid::now_v7());
        let user_payload = ThreadItemPayload::UserMessage {
            id: user_item_id,
            client_id: client_user_message_id,
            spilled_path: None,
            content: user_input,
        };
        outgoing
            .send_server_notification(ServerNotification::ItemStarted(
                ItemStartedNotification::new(
                    thread_id_str.clone(),
                    turn_id.clone(),
                    user_payload.clone(),
                    started_at_ms,
                ),
            ))
            .await;
        outgoing
            .send_server_notification(ServerNotification::ItemCompleted(
                ItemCompletedNotification::new(
                    thread_id_str.clone(),
                    turn_id.clone(),
                    user_payload,
                    Some(started_at_ms),
                    started_at_ms,
                ),
            ))
            .await;

        let (event_tx, mut event_rx) = mpsc::unbounded_channel::<ExternalRunnerEvent>();
        let outgoing_stream = Arc::clone(&outgoing);
        let state_db_stream = Arc::clone(&state_db);
        let rollout_path_stream = rollout_path.clone();
        let meta_stream = meta_for_task.clone();
        let thread_id_stream = thread_id_str.clone();
        let turn_id_stream = turn_id.clone();

        let stream_task = tokio::spawn(async move {
            let mut started_items: HashSet<String> = HashSet::new();
            let mut last_agent_message: Option<String> = None;

            while let Some(ev) = event_rx.recv().await {
                match ev {
                    ExternalRunnerEvent::ItemDelta {
                        item_id,
                        kind,
                        delta,
                        ..
                    } => {
                        let now_ms = Utc::now().timestamp_millis();
                        if started_items.insert(item_id.clone()) {
                            let payload = if kind == "reasoning" {
                                ThreadItemPayload::Reasoning {
                                    id: item_id.clone(),
                                    summary: Vec::new(),
                                    content: Vec::new(),
                                }
                            } else {
                                ThreadItemPayload::AgentMessage {
                                    moderation: None,
                                    id: item_id.clone(),
                                    text: String::new(),
                                    phase: None,
                                    memory_citation: None,
                                    delivery: None,
                                    questions: None,
                                }
                            };
                            outgoing_stream
                                .send_server_notification(ServerNotification::ItemStarted(
                                    ItemStartedNotification::new(
                                        thread_id_stream.clone(),
                                        turn_id_stream.clone(),
                                        payload,
                                        now_ms,
                                    ),
                                ))
                                .await;
                        }
                        if kind == "reasoning" {
                            outgoing_stream
                                .send_server_notification(ServerNotification::ReasoningTextDelta(
                                    ReasoningTextDeltaNotification {
                                        thread_id: thread_id_stream.clone(),
                                        turn_id: turn_id_stream.clone(),
                                        item_id,
                                        delta,
                                        content_index: 0,
                                    },
                                ))
                                .await;
                        } else {
                            outgoing_stream
                                .send_server_notification(ServerNotification::AgentMessageDelta(
                                    AgentMessageDeltaNotification {
                                        thread_id: thread_id_stream.clone(),
                                        turn_id: turn_id_stream.clone(),
                                        item_id,
                                        delta,
                                    },
                                ))
                                .await;
                        }
                    }
                    ExternalRunnerEvent::ItemStarted { item, .. } => {
                        let now_ms = Utc::now().timestamp_millis();
                        let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                        if item_type == "mcpToolCall" {
                            let item_id = item
                                .get("id")
                                .and_then(|v| v.as_str())
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("tool-{}", uuid::Uuid::now_v7()));
                            let server = item
                                .get("server")
                                .and_then(|v| v.as_str())
                                .unwrap_or("Mekugi Devbox")
                                .to_string();
                            let tool = item
                                .get("tool")
                                .and_then(|v| v.as_str())
                                .unwrap_or("tool")
                                .to_string();
                            let arguments = item
                                .get("arguments")
                                .cloned()
                                .unwrap_or_else(|| serde_json::json!({}));
                            if started_items.insert(item_id.clone()) {
                                let payload = ThreadItemPayload::McpToolCall {
                                    id: item_id,
                                    server,
                                    environment_id: None,
                                    tool,
                                    status:
                                        codex_app_server_protocol::McpToolCallStatus::InProgress,
                                    arguments,
                                    app_context: None,
                                    mcp_app_resource_uri: None,
                                    mcp_app_ui: None,
                                    plugin_id: None,
                                    read_only_hint: None,
                                    result: None,
                                    error: None,
                                    duration_ms: None,
                                };
                                outgoing_stream
                                    .send_server_notification(ServerNotification::ItemStarted(
                                        ItemStartedNotification::new(
                                            thread_id_stream.clone(),
                                            turn_id_stream.clone(),
                                            payload,
                                            now_ms,
                                        ),
                                    ))
                                    .await;
                            }
                        }
                    }
                    ExternalRunnerEvent::ItemCompleted { item, .. } => {
                        let now_ms = Utc::now().timestamp_millis();
                        let item_type = item
                            .get("type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("agent_message");
                        let item_id = item
                            .get("id")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("item-{}", uuid::Uuid::now_v7()));
                        let text = item
                            .get("text")
                            .and_then(|v| v.as_str())
                            .or_else(|| {
                                item.get("summary")
                                    .and_then(|v| v.as_array())
                                    .and_then(|arr| arr.first())
                                    .and_then(|v| v.as_str())
                            })
                            .unwrap_or_default()
                            .to_string();

                        if item_type == "mcpToolCall" {
                            let server = item
                                .get("server")
                                .and_then(|v| v.as_str())
                                .unwrap_or("Mekugi Devbox")
                                .to_string();
                            let tool = item
                                .get("tool")
                                .and_then(|v| v.as_str())
                                .unwrap_or("tool")
                                .to_string();
                            let arguments = item
                                .get("arguments")
                                .cloned()
                                .unwrap_or_else(|| serde_json::json!({}));
                            let status =
                                if item.get("status").and_then(|v| v.as_str()) == Some("failed") {
                                    codex_app_server_protocol::McpToolCallStatus::Failed
                                } else {
                                    codex_app_server_protocol::McpToolCallStatus::Completed
                                };
                            let payload = ThreadItemPayload::McpToolCall {
                                id: item_id,
                                server,
                                environment_id: None,
                                tool,
                                status,
                                arguments,
                                app_context: None,
                                mcp_app_resource_uri: None,
                                mcp_app_ui: None,
                                plugin_id: None,
                                read_only_hint: None,
                                result: None,
                                error: None,
                                duration_ms: None,
                            };
                            outgoing_stream
                                .send_server_notification(ServerNotification::ItemCompleted(
                                    ItemCompletedNotification::new(
                                        thread_id_stream.clone(),
                                        turn_id_stream.clone(),
                                        payload,
                                        Some(started_at_ms),
                                        now_ms,
                                    ),
                                ))
                                .await;
                        } else if item_type == "reasoning" {
                            let payload = ThreadItemPayload::Reasoning {
                                id: item_id,
                                summary: Vec::new(),
                                content: vec![text.clone()],
                            };
                            outgoing_stream
                                .send_server_notification(ServerNotification::ItemCompleted(
                                    ItemCompletedNotification::new(
                                        thread_id_stream.clone(),
                                        turn_id_stream.clone(),
                                        payload,
                                        Some(started_at_ms),
                                        now_ms,
                                    ),
                                ))
                                .await;
                            let rollout_item = RolloutItem::EventMsg(EventMsg::AgentReasoning(
                                AgentReasoningEvent { text },
                            ));
                            append_and_index(
                                &rollout_path_stream,
                                &state_db_stream,
                                &meta_stream,
                                &[rollout_item],
                            )
                            .await;
                        } else {
                            last_agent_message = Some(text.clone());
                            let payload = ThreadItemPayload::AgentMessage {
                                moderation: None,
                                id: item_id,
                                text: text.clone(),
                                phase: None,
                                memory_citation: None,
                                delivery: None,
                                questions: None,
                            };
                            outgoing_stream
                                .send_server_notification(ServerNotification::ItemCompleted(
                                    ItemCompletedNotification::new(
                                        thread_id_stream.clone(),
                                        turn_id_stream.clone(),
                                        payload,
                                        Some(started_at_ms),
                                        now_ms,
                                    ),
                                ))
                                .await;
                            let rollout_item =
                                RolloutItem::EventMsg(EventMsg::AgentMessage(AgentMessageEvent {
                                    moderation: None,
                                    message: text,
                                    phase: None,
                                    memory_citation: None,
                                    delivery: None,
                                    questions: None,
                                }));
                            append_and_index(
                                &rollout_path_stream,
                                &state_db_stream,
                                &meta_stream,
                                &[rollout_item],
                            )
                            .await;
                        }
                    }
                    _ => {}
                }
            }
            last_agent_message
        });

        let run_result = external_backend
            .run_turn(
                Some(state_db.as_ref()),
                thread_id,
                turn_id.clone(),
                prompt_for_runner,
                cwd,
                model,
                attachments,
                first_turn_preload,
                event_tx,
            )
            .await;

        let last_agent_message = stream_task.await.ok().flatten();
        let completed_at_utc = Utc::now();
        let completed_at_sec = completed_at_utc.timestamp();
        let duration_ms = (completed_at_utc.timestamp_millis() - started_at_ms).max(0);

        let (status, turn_error, rollout_error) = match run_result {
            Ok(ExternalRunnerEvent::TurnCompleted { stop_reason, .. }) => {
                if matches!(stop_reason.as_deref(), Some("interrupted" | "cancelled")) {
                    (TurnStatus::Interrupted, None, None)
                } else {
                    (TurnStatus::Completed, None, None)
                }
            }
            Ok(ExternalRunnerEvent::TurnFailed { error, .. }) => {
                let err_event = ErrorEvent {
                    message: error.clone(),
                    codex_error_info: None,
                    misalignment: None,
                    rejected_audio_file_ids: Vec::new(),
                };
                (
                    TurnStatus::Failed,
                    Some(TurnError {
                        message: error,
                        codex_error_info: None,
                        additional_details: None,
                        misalignment: None,
                    }),
                    Some(err_event),
                )
            }
            Ok(other) => {
                let msg = format!("unexpected external runner event: {other:?}");
                (
                    TurnStatus::Failed,
                    Some(TurnError {
                        message: msg.clone(),
                        codex_error_info: None,
                        additional_details: None,
                        misalignment: None,
                    }),
                    Some(ErrorEvent {
                        message: msg,
                        codex_error_info: None,
                        misalignment: None,
                        rejected_audio_file_ids: Vec::new(),
                    }),
                )
            }
            Err(err) => {
                let msg = err.to_string();
                (
                    TurnStatus::Failed,
                    Some(TurnError {
                        message: msg.clone(),
                        codex_error_info: None,
                        additional_details: None,
                        misalignment: None,
                    }),
                    Some(ErrorEvent {
                        message: msg,
                        codex_error_info: None,
                        misalignment: None,
                        rejected_audio_file_ids: Vec::new(),
                    }),
                )
            }
        };

        let turn_complete_rollout =
            RolloutItem::EventMsg(EventMsg::TurnComplete(TurnCompleteEvent {
                root_turn_id: Some(turn_id.clone()),
                turn_id: turn_id.clone(),
                last_agent_message,
                error: rollout_error,
                started_at: Some(started_at_sec),
                completed_at: Some(completed_at_sec),
                duration_ms: Some(duration_ms),
                time_to_first_token_ms: None,
            }));
        append_and_index(
            &rollout_path,
            &state_db,
            &meta_for_task,
            &[turn_complete_rollout],
        )
        .await;

        let completed_turn = Turn {
            id: turn_id,
            root_turn_id: None,
            items: Vec::new(),
            items_view: TurnItemsView::Full,
            status,
            error: turn_error,
            started_at: Some(started_at_sec),
            completed_at: Some(completed_at_sec),
            duration_ms: Some(duration_ms),
        };
        outgoing
            .send_server_notification(ServerNotification::TurnCompleted(
                TurnCompletedNotification {
                    thread_id: thread_id_str.clone(),
                    turn: completed_turn,
                },
            ))
            .await;
        outgoing
            .send_server_notification(ServerNotification::ThreadStatusChanged(
                ThreadStatusChangedNotification {
                    thread_id: thread_id_str,
                    status: ThreadStatus::Idle,
                },
            ))
            .await;
    });

    Ok(TurnStartResponse { turn: initial_turn })
}

async fn append_and_index(
    rollout_path: &Path,
    state_db: &StateRuntime,
    meta: &codex_state::ThreadMetadata,
    items: &[RolloutItem],
) {
    for item in items {
        if let Err(err) = append_rollout_item_to_path(rollout_path, item).await {
            warn!(path = %rollout_path.display(), error = %err, "failed to append gemini-web rollout item");
        }
    }
    if let Err(err) = state_db
        .apply_rollout_items(Box::new(meta.clone()), items, None, Some(Utc::now()))
        .await
    {
        warn!(thread_id = %meta.id, error = %err, "failed to index gemini-web rollout items");
    }
}
