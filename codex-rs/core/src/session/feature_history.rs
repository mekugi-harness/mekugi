//! Local, content-free turn metrics. Only live events enter this reducer.
//! The app server supplies the same receipt-filtered facts as featureUse/read.
use super::Session;
use super::session::SessionConfiguration;
use codex_code_mode::RuntimeResponse;
use codex_extension_items::ExtensionItem;
use codex_protocol::feature_use::FeatureUseCounts;
use codex_protocol::items::{CommandExecutionStatus, TurnItem};
use codex_protocol::protocol::{
    Event, EventMsg, LiveActivityEvent, LiveActivityKind, RawResponseCompletedEvent,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Default)]
pub(crate) struct FeatureHistory {
    destination: Option<(PathBuf, String)>,
    provider_id: String,
    default_model: Option<String>,
    active: Mutex<Option<(String, Turn)>>,
}

#[derive(Default, Serialize)]
struct Turn {
    counts: BTreeMap<std::borrow::Cow<'static, str>, u64>,
    mcp: BTreeMap<String, BTreeMap<&'static str, u64>>,
    models: BTreeMap<String, Usage>,
    primary: Option<String>,
    #[serde(skip)]
    after_reset: bool,
}

#[derive(Default, Serialize)]
struct Usage {
    requests: u64,
    measured: u64,
    input: u64,
    output: u64,
    reasoning: u64,
    cache_reports: u64,
    cache_input: u64,
    cached: u64,
    after_reset_requests: u64,
    after_reset_cache_reports: u64,
    after_reset_input: u64,
    after_reset_cached: u64,
}

#[derive(Serialize)]
struct Snapshot {
    at: i64,
    session: String,
    thread: String,
    client: String,
    outcome: &'static str,
    native: FeatureUseCounts,
    turn: Turn,
}

// Dimensions are identifiers, never arguments, response IDs, diagnostics or model text.
fn label(value: &str) -> String {
    if (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:".contains(&b))
    {
        value.to_owned()
    } else {
        "unknown".into()
    }
}

fn model_label(provider_id: &str, value: &str) -> String {
    let clean = label(value);
    if provider_id == codex_model_provider_info::GEMINI_WEB_PROVIDER_ID
        && !clean.starts_with("gemini")
    {
        label(&format!("gemini-web:{clean}"))
    } else {
        clean
    }
}

impl Turn {
    fn count(&mut self, name: &'static str, n: u64) {
        *self.counts.entry(name.into()).or_default() += n;
    }

    fn response(&mut self, event: &RawResponseCompletedEvent, provider_id: &str) {
        let model = model_label(provider_id, event.model.as_deref().unwrap_or("unknown"));
        self.primary.get_or_insert_with(|| model.clone());
        let usage = self.models.entry(model).or_default();
        usage.requests += 1;
        let after_reset = std::mem::take(&mut self.after_reset);
        usage.after_reset_requests += u64::from(after_reset);
        let Some(tokens) = &event.token_usage else {
            return;
        };
        usage.measured += 1;
        let input = tokens.input_tokens.max(0) as u64;
        usage.input += input;
        usage.output += tokens.output_tokens.max(0) as u64;
        usage.reasoning += tokens.reasoning_output_tokens.max(0) as u64;
        // Normalized TokenUsage defaults missing cache details to zero. Only the
        // original provider measurement distinguishes omission from a real miss.
        if let Some(cached) = event
            .usage_metadata
            .as_ref()
            .and_then(|meta| meta.metadata.as_ref())
            .and_then(|value| value.pointer("/input_tokens_details/cached_tokens"))
            .and_then(serde_json::Value::as_u64)
            .filter(|cached| *cached <= input)
        {
            usage.cache_reports += 1;
            usage.cache_input += input;
            usage.cached += cached;
            if after_reset {
                usage.after_reset_cache_reports += 1;
                usage.after_reset_input += input;
                usage.after_reset_cached += cached;
            }
        }
    }

    fn item(&mut self, item: &TurnItem) {
        match item {
            TurnItem::CommandExecution(command) => {
                self.count("commands", 1);
                match command.status {
                    CommandExecutionStatus::Failed => self.count("commands.failed", 1),
                    CommandExecutionStatus::Declined => self.count("commands.declined", 1),
                    CommandExecutionStatus::Completed | CommandExecutionStatus::InProgress => {}
                }
            }
            TurnItem::FileChange(_) => self.count("fileChanges", 1),
            TurnItem::ImageView(_) => self.count("imageViews", 1),
            TurnItem::WebSearch(_) | TurnItem::Extension(ExtensionItem::WebSearch(_)) => {
                self.count("webSearches", 1)
            }
            TurnItem::ImageGeneration(_)
            | TurnItem::Extension(ExtensionItem::ImageGeneration(_)) => {
                self.count("imagesGenerated", 1)
            }
            TurnItem::ContextCompaction(reset) => {
                self.after_reset = true;
                if let Some(receipt) = &reset.source_acquisition {
                    let ok = receipt
                        .sources
                        .iter()
                        .filter(|source| source.success)
                        .count();
                    self.count("resetsWithSources", u64::from(!receipt.sources.is_empty()));
                    self.count("resetsWithFailures", u64::from(ok < receipt.sources.len()));
                    self.count("reloadSourcesLoaded", ok as u64);
                }
            }
            _ => {}
        }
    }
}

impl FeatureHistory {
    pub(super) fn new(config: &SessionConfiguration) -> Self {
        let enabled = !config.original_config_do_not_use.ephemeral
            && !config.trusted_guardian_reviewer
            && !config.session_source.is_internal();
        let provider_id = config.original_config_do_not_use.model_provider_id.clone();
        let default_model = config
            .original_config_do_not_use
            .model
            .as_deref()
            .filter(|m| !m.is_empty())
            .map(|m| model_label(&provider_id, m));
        Self {
            destination: enabled.then(|| {
                (
                    config.codex_home.as_path().join("feature-use/v1"),
                    label(&config.originator),
                )
            }),
            provider_id,
            default_model,
            active: Mutex::default(),
        }
    }

    fn update(&self, id: &str, f: impl FnOnce(&mut Turn)) {
        if let Ok(mut active) = self.active.lock()
            && let Some((current, turn)) = active.as_mut()
            && current == id
        {
            f(turn);
        }
    }

    pub(crate) fn count(&self, id: &str, name: &'static str, n: u64) {
        self.update(id, |turn| turn.count(name, n));
    }

    pub(crate) fn mcp(&self, id: &str, server: &str, outcome: &'static str) {
        self.update(id, |turn| {
            let counts = turn.mcp.entry(label(server)).or_default();
            *counts.entry(outcome).or_default() += 1;
        });
    }

    pub(crate) fn script(&self, id: &str, response: &RuntimeResponse) {
        self.update(id, |turn| match response {
            RuntimeResponse::Terminated { .. } => turn.count("scripts.terminated", 1),
            RuntimeResponse::Yielded { .. } => turn.count("scripts.yields", 1),
            RuntimeResponse::Result { error_text, .. } => {
                turn.count("scripts", 1);
                if let Some(error) = error_text {
                    turn.count("scripts.failed", 1);
                    turn.count(script_failure(error), 1);
                }
            }
        });
    }

    fn observe(&self, event: &Event) -> Option<(Turn, &'static str)> {
        let outcome = match &event.msg {
            EventMsg::TurnStarted(_) => {
                *self.active.lock().ok()? = Some((event.id.clone(), Turn::default()));
                return None;
            }
            EventMsg::TurnComplete(done) if done.error.is_some() => "failed",
            EventMsg::TurnComplete(_) => "completed",
            EventMsg::TurnAborted(_) => "aborted",
            EventMsg::ItemCompleted(item) => {
                self.update(&event.id, |turn| turn.item(&item.item));
                return None;
            }
            EventMsg::RawResponseCompleted(response) => {
                self.update(&event.id, |turn| turn.response(response, &self.provider_id));
                return None;
            }
            EventMsg::LiveActivity(LiveActivityEvent::Started { kind, .. }) => {
                let name = match kind {
                    LiveActivityKind::FsRead => "fsReads",
                    LiveActivityKind::FsEdit => "fsEdits",
                    LiveActivityKind::CommandWait => "commandWaits",
                    LiveActivityKind::ForegroundCommand | LiveActivityKind::ReminderWait => {
                        return None;
                    }
                };
                self.count(&event.id, name, 1);
                return None;
            }
            _ => return None,
        };
        let (_, mut turn) = self
            .active
            .lock()
            .ok()?
            .take_if(|(id, _)| id == &event.id)?;
        if turn.primary.is_none() {
            turn.primary.clone_from(&self.default_model);
        }
        Some((turn, outcome))
    }
}

fn script_failure(error: &str) -> &'static str {
    // Count replaceText misses only when they lead the diagnostic.
    if error.starts_with("replaceText: oldText not found") {
        "scripts.replaceNotFound"
    } else if error
        .strip_prefix("replaceText: expected ")
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    {
        "scripts.replaceCount"
    } else if error.contains("SyntaxError:") {
        "scripts.syntax"
    } else if error.contains("TypeError:") {
        "scripts.type"
    } else if error.contains("ReferenceError:") {
        "scripts.reference"
    } else {
        "scripts.other"
    }
}

impl Session {
    pub(crate) fn record_invocations(&self, source: &str, id: &str, counts: BTreeMap<String, u64>) {
        if !counts.is_empty() {
            self.services.local_agent_runtime.record_feature_use(
                self.thread_id,
                format!("{source}:{id}"),
                codex_protocol::feature_use::FeatureUseEvent::Invocations { counts },
            );
        }
    }

    pub(super) fn observe_features(
        &self,
        event: &Event,
    ) -> Option<impl Future<Output = ()> + Send + 'static> {
        let recorder = self.services.local_agent_runtime.feature_use.get()?;
        let (directory, client) = self.feature_history.destination.as_ref()?;
        let (mut turn, outcome) = self.feature_history.observe(event)?;
        // Keep v1 snapshots readable by clients expecting flat numeric maps.
        let mut native = (recorder.drain)(self.thread_id);
        for (key, n) in std::mem::take(&mut native.invocations) {
            turn.counts.insert(key.into(), n);
        }
        let snapshot = Snapshot {
            at: crate::turn_timing::now_unix_timestamp_ms() / 1000,
            session: self.session_id().to_string(),
            thread: self.thread_id.to_string(),
            client: client.clone(),
            outcome,
            native,
            turn,
        };
        let directory = directory.join((snapshot.at / 86400).to_string());
        Some(snapshot.persist(directory))
    }
}

impl Snapshot {
    #[tracing::instrument(level = "trace", skip_all)]
    async fn persist(self, directory: PathBuf) {
        match tokio::task::spawn_blocking(move || self.write(directory)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "cannot save feature metrics"),
            Err(error) => tracing::warn!(%error, "feature metrics writer failed"),
        }
    }
    fn write(self, directory: PathBuf) -> std::io::Result<()> {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&directory)?;
        let mut file = tempfile::NamedTempFile::new_in(&directory)?;
        std::io::Write::write_all(&mut file, &serde_json::to_vec(&self)?)?;
        file.persist(directory.join(format!("{}.json", uuid::Uuid::new_v4())))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codex_protocol::protocol::{TurnCompleteEvent, TurnStartedEvent};

    #[test]
    fn gemini_web_numeric_model_slug_is_qualified() {
        assert_eq!(model_label("gemini-web", "3"), "gemini-web:3");
        assert_eq!(
            model_label("gemini-web", "gemini-4-neon-task"),
            "gemini-4-neon-task"
        );
        assert_eq!(model_label("openai", "gpt-6.3-astra"), "gpt-6.3-astra");
    }

    #[test]
    fn zero_request_turn_falls_back_to_default_model() {
        let history = FeatureHistory {
            destination: None,
            provider_id: "openai".into(),
            default_model: Some("gpt-6.3-astra".into()),
            active: Mutex::default(),
        };
        assert!(
            history
                .observe(&Event {
                    id: "t1".into(),
                    msg: EventMsg::TurnStarted(TurnStartedEvent {
                        turn_attribution: None,
                        turn_id: "t1".into(),
                        root_turn_id: None,
                        trace_id: None,
                        started_at: None,
                        model_context_window: None,
                    }),
                })
                .is_none()
        );
        let (turn, outcome) = history
            .observe(&Event {
                id: "t1".into(),
                msg: EventMsg::TurnComplete(TurnCompleteEvent {
                    root_turn_id: None,
                    turn_id: "t1".into(),
                    last_agent_message: None,
                    error: None,
                    started_at: None,
                    completed_at: None,
                    duration_ms: None,
                    time_to_first_token_ms: None,
                }),
            })
            .expect("settled turn");
        assert_eq!(outcome, "completed");
        assert_eq!(turn.primary.as_deref(), Some("gpt-6.3-astra"));
    }
}
