//! Shared retry and transport fallback decisions for Responses requests.
//! Content-filter guidance is recorded for sampling requests before retry decisions.
//! Server advice controls timing without extending configured retry limits.

use std::future::pending;
use std::time::Duration;

use crate::client::ModelClientSession;
use crate::context::ContentFilterGuidance;
use crate::context::ContextualUserFragment;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::session::turn_context::TurnContext;
use chrono::DurationRound;
use chrono::TimeDelta;
use chrono::Utc;
use codex_client::RetryOperation;
use codex_features::Feature;
use codex_http_client::RetryAfter;
use codex_protocol::error::CodexErr;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::protocol::CodexErrorInfo;
use codex_protocol::protocol::ErrorEvent;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::LiveActivityEvent;
use codex_protocol::protocol::StreamErrorEvent;
use codex_protocol::protocol::WarningEvent;
use http::StatusCode;
use tokio::time::Instant;
use tracing::warn;

const INITIAL_CONNECTION_RETRY_DELAY: Duration = Duration::from_secs(5);
const MAX_CONNECTION_RETRY_DELAY: Duration = Duration::from_secs(60);
const MAX_CAPACITY_RETRY_DELAY: Duration = Duration::from_secs(30);

pub(crate) fn terminal_error_event(err: &CodexErr) -> ErrorEvent {
    let mut error_event = err.to_error_event(/*message_prefix*/ None);
    if let CodexErrorDetails::RetryLimit(limit) = err.details()
        && limit.status == StatusCode::TOO_MANY_REQUESTS
    {
        // This message is replayed on resume, so keep the deadline independent of display time.
        if let Some(delay) = err.server_retry_delay().filter(|delay| !delay.is_zero())
            && let Ok(delay) = TimeDelta::from_std(delay)
            && let Some(deadline) = Utc::now().checked_add_signed(delay)
            && let Ok(deadline) = deadline.duration_round_up(TimeDelta::seconds(1))
        {
            let retry_at = deadline.format("%Y-%m-%d %H:%M:%S UTC");
            error_event
                .message
                .push_str(&format!(". Try again at {retry_at}."));
        } else {
            error_event.message.push_str(
                ". Try again later. If this keeps happening, check your provider's rate limits.",
            );
        }
    }
    error_event
}

/// Request-local backoff for capacity failures without provider advice.
struct CapacityRetryBackoff(Duration);

impl Default for CapacityRetryBackoff {
    fn default() -> Self {
        Self(Duration::from_secs(1))
    }
}

impl CapacityRetryBackoff {
    fn retry_at(&mut self, error: &CodexErr) -> Option<Instant> {
        if !matches!(
            error.details(),
            CodexErrorDetails::ServerOverloaded | CodexErrorDetails::PolicyCapacityUnavailable
        ) {
            return None;
        }
        if let Some(advice) = error.retry_after() {
            return Some(advice.deadline());
        }
        // Source: modules/threadcontrol/control/waits.go:373:382@[71e3c624d] waitForProvider
        let retry_at = Instant::now() + self.0;
        self.0 = self.0.saturating_mul(2).min(MAX_CAPACITY_RETRY_DELAY);
        Some(retry_at)
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ResponsesStreamRequest {
    Sampling,
}

/// A new generation cannot repair a terminal provider response or settle the
/// previous attempt's bill. Preserve these outcomes across transport retries,
/// same-turn steering, and compaction's fallback to another model.
pub(crate) fn is_terminal_sampling_outcome(error: &CodexErr) -> bool {
    matches!(
        error.details(),
        CodexErrorDetails::ResponseIncomplete(_)
            | CodexErrorDetails::UsageAccountingFailed(_)
            | CodexErrorDetails::SessionBudgetExceeded
            | CodexErrorDetails::APISpendLimitExceeded(_)
            | CodexErrorDetails::GatewaySpendLimitExceeded { .. }
            | CodexErrorDetails::InferenceHookDenied { .. }
    )
}

pub(crate) struct ResponsesStreamRetryState {
    waiting: bool,
    retries: u64,
    capacity_backoff: CapacityRetryBackoff,
    connection_retries: u64,
    connection_retry_delay: Duration,
}

impl Default for ResponsesStreamRetryState {
    fn default() -> Self {
        Self {
            waiting: false,
            retries: 0,
            capacity_backoff: CapacityRetryBackoff::default(),
            connection_retries: 0,
            connection_retry_delay: INITIAL_CONNECTION_RETRY_DELAY,
        }
    }
}

/// Live retry wait state attached to the thread while a sampling attempt is
/// sleeping for provider backoff or a usage-limit reset.
#[derive(Debug, Clone)]
pub(crate) struct ActiveRetryWait {
    pub(crate) turn_id: String,
    message: RetryWaitMessage,
    codex_error_info: Option<CodexErrorInfo>,
    additional_details: Option<String>,
}

#[derive(Debug, Clone)]
enum RetryWaitMessage {
    Static(String),
    Countdown {
        retry_at: Instant,
        prefix: &'static str,
        suffix: String,
    },
}

impl ActiveRetryWait {
    fn static_message(turn_id: &str, message: impl Into<String>, err: &CodexErr) -> Self {
        let metadata = Session::stream_error_event("", err);
        Self {
            turn_id: turn_id.to_owned(),
            message: RetryWaitMessage::Static(message.into()),
            codex_error_info: metadata.codex_error_info,
            additional_details: metadata.additional_details,
        }
    }

    fn countdown(
        turn_id: &str,
        retry_at: Instant,
        prefix: &'static str,
        suffix: impl Into<String>,
        err: &CodexErr,
    ) -> Self {
        let metadata = Session::stream_error_event("", err);
        Self {
            turn_id: turn_id.to_owned(),
            message: RetryWaitMessage::Countdown {
                retry_at,
                prefix,
                suffix: suffix.into(),
            },
            codex_error_info: metadata.codex_error_info,
            additional_details: metadata.additional_details,
        }
    }

    pub(crate) fn format_message(&self) -> String {
        match &self.message {
            RetryWaitMessage::Static(message) => message.clone(),
            RetryWaitMessage::Countdown {
                retry_at,
                prefix,
                suffix,
            } => {
                format!("{prefix}{}{suffix}", retry_wait_message(*retry_at))
            }
        }
    }

    pub(crate) fn to_stream_error_event(&self) -> StreamErrorEvent {
        StreamErrorEvent {
            message: self.format_message(),
            codex_error_info: self.codex_error_info.clone(),
            additional_details: self.additional_details.clone(),
        }
    }
}

struct ActiveRetryWaitGuard<'a> {
    extension_data: &'a codex_extension_api::ExtensionData,
}

impl Drop for ActiveRetryWaitGuard<'_> {
    fn drop(&mut self) {
        self.extension_data.remove::<ActiveRetryWait>();
    }
}

impl ResponsesStreamRetryState {
    async fn wait_until(
        &mut self,
        sess: &Session,
        turn: &TurnContext,
        deadline: Option<Instant>,
        active_wait: Option<ActiveRetryWait>,
    ) {
        self.waiting = true;
        let _active_guard = active_wait.map(|wait| {
            sess.services.thread_extension_data.insert(wait);
            ActiveRetryWaitGuard {
                extension_data: &sess.services.thread_extension_data,
            }
        });
        sess.send_event(
            turn,
            EventMsg::LiveActivity(LiveActivityEvent::RetryWait { waiting: true }),
        )
        .await;
        match deadline {
            Some(at) => tokio::time::sleep_until(at).await,
            None => pending().await,
        }
    }

    // The caller owns cleanup because steering can drop the sleep future.
    pub(crate) async fn finish_wait(&mut self, sess: &Session, turn: &TurnContext) {
        if std::mem::take(&mut self.waiting) {
            sess.send_event(
                turn,
                EventMsg::LiveActivity(LiveActivityEvent::RetryWait { waiting: false }),
            )
            .await;
        }
    }
}

/// Server retry advice retained after stream retries are exhausted. The turn ID
/// prevents a reused Guardian session from applying advice from an earlier review.
pub(crate) struct ExhaustedResponseRetry {
    pub(crate) turn_id: String,
    pub(crate) retry_at: Option<tokio::time::Instant>,
}

/// Returns `Ok(())` when the caller should retry the request loop, or the original error when
/// it is terminal or the retry budget is exhausted.
#[tracing::instrument(level = "trace", skip_all, fields(request = ?request))]
pub(crate) async fn handle_response_stream_error(
    retry_state: &mut ResponsesStreamRetryState,
    max_retries: u64,
    err: CodexErr,
    client_session: &mut ModelClientSession,
    sess: &Session,
    step_context: &StepContext,
    request: ResponsesStreamRequest,
) -> Result<(), CodexErr> {
    let turn_context = &step_context.turn;
    if matches!(request, ResponsesStreamRequest::Sampling)
        && let CodexErrorDetails::UsageLimitReached(limit) = err.details()
    {
        if let Some(rate_limits) = limit.rate_limits.clone() {
            sess.update_rate_limits(turn_context, *rate_limits).await;
        }
        // Approval reviews and internal requests are not user turns that can be paused.
        if turn_context.session_source.is_internal()
            || crate::guardian::is_basic_session_source(&turn_context.session_source)
        {
            return Err(err);
        }
        let retry_at = limit
            .resets_at
            .and_then(|reset| {
                RetryAfter::from_delay((reset - Utc::now()).to_std().unwrap_or_default())
            })
            .or_else(|| err.retry_after())
            .map(RetryAfter::deadline);
        let active_wait = match retry_at {
            Some(retry_at) => ActiveRetryWait::countdown(
                &turn_context.sub_id,
                retry_at,
                "Usage limit reached. ",
                "",
                &err,
            ),
            None => ActiveRetryWait::static_message(
                &turn_context.sub_id,
                "Usage limit reached. Paused until new input or interruption.",
                &err,
            ),
        };
        sess.send_event(
            turn_context,
            EventMsg::StreamError(active_wait.to_stream_error_event()),
        )
        .await;
        retry_state
            .wait_until(sess, turn_context, retry_at, Some(active_wait))
            .await;
        return Ok(());
    }
    if matches!(request, ResponsesStreamRequest::Sampling)
        && matches!(err.details(), CodexErrorDetails::ContentFilter)
    {
        let model_info = &step_context.settings.model_info;
        let guidance = ContentFilterGuidance {
            text: codex_prompts::ResolvedModelMessages::from_model(model_info)
                .content_filter_guidance()
                .to_string(),
        };
        sess.record_conversation_items(
            turn_context,
            model_info,
            &[ContextualUserFragment::into(guidance)],
        )
        .await;
    }
    let operation = match request {
        ResponsesStreamRequest::Sampling => RetryOperation::Sampling,
    };
    let retry_count = retry_state.retries.saturating_add(1);
    let capacity_retry_at = retry_state.capacity_backoff.retry_at(&err);
    let Some(delay) = capacity_retry_at
        .map(|retry_at| retry_at.saturating_duration_since(Instant::now()))
        .or_else(|| err.retry_delay(retry_count))
    else {
        return Err(err);
    };
    let advised_retry_at = err.retry_after().map(RetryAfter::deadline);
    let wait_to_report = capacity_retry_at.or(advised_retry_at
        .filter(|_| err.http_status_code_value() == Some(StatusCode::TOO_MANY_REQUESTS.as_u16())));

    if turn_context
        .config
        .features
        .enabled(Feature::UnboundedConnectionRetries)
        && matches!(request, ResponsesStreamRequest::Sampling)
        && matches!(err.details(), CodexErrorDetails::ConnectionFailed(_))
        && !turn_context.session_source.is_internal()
    {
        let retry_delay = retry_state.connection_retry_delay;
        warn!(
            turn_id = %turn_context.sub_id,
            error = %err,
            ?retry_delay,
            "stream connection failed; waiting to retry"
        );
        let active_wait = ActiveRetryWait::static_message(
            &turn_context.sub_id,
            "Reconnecting... waiting for network",
            &err,
        );
        sess.send_event(
            turn_context,
            EventMsg::StreamError(active_wait.to_stream_error_event()),
        )
        .await;
        retry_state.connection_retries = retry_state.connection_retries.saturating_add(1);
        codex_client::record_retry!(retry_state.connection_retries, retry_delay, operation);
        retry_state
            .wait_until(
                sess,
                turn_context,
                Some(Instant::now() + retry_delay),
                Some(active_wait),
            )
            .await;
        retry_state.connection_retry_delay = retry_delay
            .saturating_mul(2)
            .min(MAX_CONNECTION_RETRY_DELAY);
        return Ok(());
    }

    let requires_http_fallback = err.requires_http_fallback();
    let switched = (requires_http_fallback || retry_state.retries >= max_retries)
        && client_session.try_switch_fallback_transport(&err);
    // Another request can already have switched this session to HTTP.
    if switched || requires_http_fallback {
        if switched {
            let message = format!("Falling back from WebSockets to HTTPS transport. {err:#}");
            let active_wait = wait_to_report.map(|retry_at| {
                ActiveRetryWait::countdown(&turn_context.sub_id, retry_at, "", "", &err)
            });
            if let Some(active_wait) = &active_wait {
                sess.send_event(
                    turn_context,
                    EventMsg::StreamError(active_wait.to_stream_error_event()),
                )
                .await;
            }
            // Changing transport must not bypass a capacity wait or provider advice.
            if let Some(retry_at) = capacity_retry_at.or(advised_retry_at) {
                retry_state
                    .wait_until(sess, turn_context, Some(retry_at), active_wait)
                    .await;
            }
            sess.send_event(turn_context, EventMsg::Warning(WarningEvent { message }))
                .await;
        }
        retry_state.retries = 0;
        return Ok(());
    }

    if retry_state.retries < max_retries {
        retry_state.retries = retry_count;
        log_retry(request, turn_context, &err, retry_count, max_retries, delay);

        // Keep the first transient WebSocket reconnect quiet in release builds, but
        // show capacity waits and server-directed rate-limit waits from the first attempt.
        let report_error = wait_to_report.is_some()
            || retry_count > 1
            || cfg!(debug_assertions)
            || !sess.services.model_client.responses_websocket_enabled();
        let active_wait = report_error.then(|| match wait_to_report {
            Some(retry_at) => ActiveRetryWait::countdown(
                &turn_context.sub_id,
                retry_at,
                "",
                format!(" ({retry_count}/{max_retries})"),
                &err,
            ),
            None => ActiveRetryWait::static_message(
                &turn_context.sub_id,
                format!("Reconnecting... {retry_count}/{max_retries}"),
                &err,
            ),
        });
        if let Some(active_wait) = &active_wait {
            sess.send_event(
                turn_context,
                EventMsg::StreamError(active_wait.to_stream_error_event()),
            )
            .await;
        }
        // Use one clock sample so local backoff telemetry retains the selected delay.
        let now = Instant::now();
        let retry_at = capacity_retry_at
            .or(advised_retry_at)
            .unwrap_or(now + delay);
        let delay = retry_at.saturating_duration_since(now);
        codex_client::record_retry!(retry_count, delay, operation);
        retry_state
            .wait_until(sess, turn_context, Some(retry_at), active_wait)
            .await;
        return Ok(());
    }

    sess.services
        .thread_extension_data
        .insert(ExhaustedResponseRetry {
            turn_id: turn_context.sub_id.clone(),
            retry_at: advised_retry_at,
        });
    Err(err)
}

fn retry_wait_message(retry_at: Instant) -> String {
    let delay = retry_at.saturating_duration_since(Instant::now());
    let seconds = delay
        .as_secs()
        .saturating_add(u64::from(delay.subsec_nanos() != 0));
    match seconds {
        0 => "Retrying now".to_string(),
        1..60 => format!("Retrying in {seconds}s"),
        60..3600 => format!("Retrying in {}m {:02}s", seconds / 60, seconds % 60),
        3600..86_400 => format!(
            "Retrying in {}h {:02}m",
            seconds / 3600,
            (seconds % 3600) / 60
        ),
        _ => format!(
            "Retrying in {}d {}h {:02}m",
            seconds / 86_400,
            (seconds % 86_400) / 3600,
            (seconds % 3600) / 60
        ),
    }
}

fn log_retry(
    request: ResponsesStreamRequest,
    turn_context: &TurnContext,
    err: &CodexErr,
    retries: u64,
    max_retries: u64,
    delay: Duration,
) {
    match request {
        ResponsesStreamRequest::Sampling => {
            warn!(
                turn_id = %turn_context.sub_id,
                retries,
                max_retries,
                sampling_error = %err,
                "stream disconnected - retrying sampling request ({retries}/{max_retries} in {delay:?})...",
            );
        }
    }
}

#[cfg(test)]
#[path = "responses_retry_tests.rs"]
mod tests;
