//! Coordinates tool approval, sandbox selection, and retries after sandbox denial.
//! Guardian approval applies to the reviewed authority; escalating a sandboxed
//! attempt requires a fresh review of the retry.
use crate::guardian::GuardianReviewContext;
use crate::sandboxing::SandboxPermissions;
use crate::tools::approvals::ApprovalAction;
use crate::tools::approvals::ApprovalContext;
use crate::tools::approvals::ApprovalResolutionSource;
use crate::tools::flat_tool_name;
use crate::tools::sandboxing::ExecApprovalRequirement;
use crate::tools::sandboxing::SandboxAttempt;
use crate::tools::sandboxing::SandboxOverride;
use crate::tools::sandboxing::ToolCtx;
use crate::tools::sandboxing::ToolError;
use crate::tools::sandboxing::ToolRuntime;
use crate::tools::sandboxing::default_exec_approval_requirement;
use crate::tools::sandboxing::sandbox_override_for_first_attempt;
use crate::tools::sandboxing::unsandboxed_execution_allowed;
use codex_otel::ToolDecisionSource;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::error::SandboxErr;
use codex_protocol::exec_output::ExecToolCallOutput;
use codex_protocol::models::PermissionProfile;
use codex_protocol::permissions::PROTECTED_METADATA_PATH_NAMES;
use codex_protocol::permissions::file_system_root;
use codex_protocol::protocol::ReviewDecision;
use std::sync::Arc;
use std::time::Instant;

pub(crate) struct ToolOrchestrator;

pub(crate) struct OrchestratorRunResult<Out> {
    pub output: Out,
}

impl ToolOrchestrator {
    pub fn new() -> Self {
        Self
    }

    async fn run_attempt<Rq, Out, T>(
        tool: &mut T,
        req: &Rq,
        tool_ctx: &ToolCtx,
        attempt: &SandboxAttempt<'_>,
    ) -> Result<Out, ToolError>
    where
        T: ToolRuntime<Rq, Out>,
    {
        let attempt_tool_ctx = ToolCtx {
            session: tool_ctx.session.clone(),
            step_context: Arc::clone(&tool_ctx.step_context),
            cancellation_token: tool_ctx.cancellation_token.clone(),
            call_id: tool_ctx.call_id.clone(),
            tool_name: tool_ctx.tool_name.clone(),
        };
        tool.run(req, attempt, &attempt_tool_ctx).await
    }

    pub async fn run<Rq, Out, T>(
        &mut self,
        tool: &mut T,
        req: &Rq,
        tool_ctx: &ToolCtx,
    ) -> Result<OrchestratorRunResult<Out>, ToolError>
    where
        T: ToolRuntime<Rq, Out>,
    {
        let turn_ctx = tool_ctx.step_context.turn.as_ref();
        let approval_policy = tool_ctx.step_context.settings.approval_policy();
        let otel = turn_ctx.session_telemetry.clone();
        let otel_tn = flat_tool_name(&tool_ctx.tool_name).into_owned();
        let otel_ci = &tool_ctx.call_id;
        let strict_auto_review = turn_ctx.strict_auto_review_enabled();
        // 1) Approval
        let mut initial_approval_source = None;

        let environment = tool.turn_environment(req);
        let workspace_roots = environment.workspace_roots();
        let executor_managed_process_sandbox = tool.uses_executor_managed_process_sandbox(req);
        let permission_profile = environment.permission_profile();
        let permissions = if executor_managed_process_sandbox {
            // Executor-native roots remain symbolic until the executor applies its own sandbox.
            permission_profile.clone()
        } else {
            environment.permission_profile_with_workspace_roots()
        };
        let file_system_sandbox_policy = permissions.file_system_sandbox_policy();
        let requirement = tool.exec_approval_requirement(req).unwrap_or_else(|| {
            default_exec_approval_requirement(approval_policy, &file_system_sandbox_policy)
        });
        let human_once = matches!(
            requirement,
            ExecApprovalRequirement::NeedsHumanApproval { .. }
        );
        match &requirement {
            ExecApprovalRequirement::Skip { .. } => {
                if strict_auto_review {
                    let action = tool
                        .approval_action(req, &tool_ctx.call_id)
                        .map_err(|err| {
                            ToolError::Rejected(format!("could not prepare approval action: {err}"))
                        })?;
                    let approval_ctx = ApprovalContext {
                        exec_requirement: Some(requirement.clone()),
                        review_context: GuardianReviewContext::from(&tool_ctx.step_context),
                        cancellation_token: Some(tool_ctx.cancellation_token.clone()),
                        call_id: tool_ctx.call_id.clone(),
                        tool_name: tool_ctx.tool_name.clone(),
                        strict_auto_review,
                        approval_reason: None,
                        retry_reason: None,
                        network_approval_context: None,
                    };
                    let approval = tool_ctx
                        .session
                        .request_approval(action, approval_ctx)
                        .await;
                    approval.result?;
                    initial_approval_source = approval.source;
                } else {
                    otel.tool_decision(
                        &tool_ctx.tool_name,
                        otel_ci,
                        &ReviewDecision::Approved,
                        Some(ToolDecisionSource::Config),
                    );
                }
            }
            ExecApprovalRequirement::Forbidden { reason } => {
                return Err(ToolError::Rejected(reason.clone()));
            }
            ExecApprovalRequirement::NeedsApproval { reason, .. }
            | ExecApprovalRequirement::NeedsHumanApproval { reason } => {
                let action = tool
                    .approval_action(req, &tool_ctx.call_id)
                    .map_err(|err| {
                        ToolError::Rejected(format!("could not prepare approval action: {err}"))
                    })?;
                let approval_ctx = ApprovalContext {
                    exec_requirement: Some(requirement.clone()),
                    review_context: GuardianReviewContext::from(&tool_ctx.step_context),
                    cancellation_token: Some(tool_ctx.cancellation_token.clone()),
                    call_id: tool_ctx.call_id.clone(),
                    tool_name: tool_ctx.tool_name.clone(),
                    strict_auto_review,
                    approval_reason: reason.clone(),
                    retry_reason: None,
                    network_approval_context: None,
                };
                let approval = tool_ctx
                    .session
                    .request_approval(action, approval_ctx)
                    .await;
                approval.result?;
                initial_approval_source = approval.source;
            }
        }

        // 2) First attempt under the selected sandbox.
        let unsandboxed_allowed = unsandboxed_execution_allowed(&file_system_sandbox_policy);
        let sandbox_override = sandbox_override_for_first_attempt(
            tool.sandbox_permissions(req),
            &requirement,
            &file_system_sandbox_policy,
            /*already_approved*/ initial_approval_source.is_some(),
        );
        let (escalated_profile, writable_root_metadata) = if sandbox_override
            == SandboxOverride::EscalatedSandboxWithRestrictions
        {
            let context = environment.sandbox_context(/*additional_permissions*/ None);
            let policy_context = context.policy_context();
            let baseline = permission_profile.file_system_sandbox_policy();
            let file_system = baseline.for_approved_command(&policy_context);
            let writable_root_metadata = file_system_root(&policy_context).is_some_and(|root| {
                file_system.can_write_path(&root, &policy_context)
                    && PROTECTED_METADATA_PATH_NAMES.iter().any(|name| {
                        root.join_descendant(name)
                            .is_ok_and(|path| file_system.can_write_path(&path, &policy_context))
                    })
            });
            let escalated_profile = (file_system != baseline
                && file_system
                    != baseline.materialize_project_roots_with_path_uris(workspace_roots))
            .then(|| {
                PermissionProfile::from_runtime_permissions_with_enforcement(
                    permission_profile.enforcement(),
                    &file_system,
                    permission_profile.network_sandbox_policy(),
                )
            });
            (escalated_profile, writable_root_metadata)
        } else {
            (None, false)
        };
        if (escalated_profile.is_some() || writable_root_metadata)
            && environment.environment().is_remote()
        {
            let info = environment.environment().info().await.map_err(|err| {
                ToolError::Rejected(format!(
                    "could not verify exec-server support for escalation with denied reads: {err}"
                ))
            })?;
            if !matches!(info.platform_os.as_deref(), Some("windows" | "macos"))
                && !info
                    .capabilities
                    .linux_approved_root_write_preserves_restrictions
            {
                return Err(ToolError::Rejected(
                    "this exec-server cannot safely escalate with denied reads; upgrade the exec-server and retry"
                        .to_string(),
                ));
            }
        }
        let escalated_local_profile = escalated_profile
            .as_ref()
            .filter(|_| !executor_managed_process_sandbox)
            .map(|profile| {
                profile
                    .clone()
                    .materialize_project_roots_with_path_uris(workspace_roots)
            });
        let initial_permissions = escalated_local_profile
            .as_ref()
            .or(escalated_profile.as_ref())
            .unwrap_or(&permissions);
        let sandbox_policy_cwd = tool
            .sandbox_cwd(req)
            .cloned()
            .unwrap_or_else(|| environment.cwd().clone());
        let initial_attempt = SandboxAttempt {
            sandbox_override,
            sandbox_requested: false,
            permissions: initial_permissions,
            exec_server_permissions: escalated_profile.as_ref().unwrap_or(permission_profile),
            sandbox_cwd: &sandbox_policy_cwd,
            workspace_roots,
            network_denial_cancellation_token: None,
        };

        let initial_attempt_start = Instant::now();
        let first_result = Self::run_attempt(tool, req, tool_ctx, &initial_attempt).await;
        let initial_duration = initial_attempt_start.elapsed();
        match first_result {
            Ok(out) => {
                // We have a successful initial result
                Ok(OrchestratorRunResult { output: out })
            }
            Err(ToolError::Codex(err)) => {
                let CodexErrorDetails::Sandbox(SandboxErr::Denied { output }) = err.details()
                else {
                    let err = ToolError::Codex(err);
                    if let Some(outcome) = sandbox_outcome_from_tool_error(&err) {
                        otel.sandbox_outcome(
                            &otel_tn,
                            otel_ci,
                            outcome,
                            initial_duration,
                            /*escalated_duration*/ None,
                        );
                    }
                    return Err(err);
                };
                if !tool.escalate_on_failure() {
                    otel.sandbox_outcome(
                        &otel_tn,
                        otel_ci,
                        "denied",
                        initial_duration,
                        /*escalated_duration*/ None,
                    );
                    return Err(ToolError::Codex(err));
                }
                // Under `Never` or `OnRequest`, do not retry without sandbox;
                // surface a concise sandbox denial that preserves the
                // original output.
                if !tool.wants_no_sandbox_approval(approval_policy) || !unsandboxed_allowed {
                    otel.sandbox_outcome(
                        &otel_tn,
                        otel_ci,
                        "denied",
                        initial_duration,
                        /*escalated_duration*/ None,
                    );
                    return Err(ToolError::Codex(err));
                }
                let retry_reason = build_denial_reason_from_output(output.as_ref());

                // Human and policy approvals keep their existing retry scope. A
                // Guardian verdict only covers the authority of the reviewed action.
                let retry_preapproved = !human_once
                    && matches!(
                        initial_approval_source,
                        Some(ApprovalResolutionSource::User | ApprovalResolutionSource::Hook)
                    );
                let bypass_retry_approval = !human_once
                    && !strict_auto_review
                    && tool.should_bypass_approval(approval_policy, retry_preapproved);
                if !bypass_retry_approval {
                    let approval_reason = match &requirement {
                        ExecApprovalRequirement::NeedsApproval { reason, .. }
                        | ExecApprovalRequirement::NeedsHumanApproval { reason } => reason.clone(),
                        ExecApprovalRequirement::Skip { .. }
                        | ExecApprovalRequirement::Forbidden { .. } => None,
                    };
                    let mut action =
                        tool.approval_action(req, &tool_ctx.call_id)
                            .map_err(|err| {
                                ToolError::Rejected(format!(
                                    "could not prepare approval action: {err}"
                                ))
                            })?;
                    if unsandboxed_allowed
                        && let ApprovalAction::ExecCommand {
                            sandbox_permissions,
                            additional_permissions,
                            ..
                        } = &mut action
                    {
                        // Review and cache the authority of the actual retry, not
                        // the narrower permissions requested for the first attempt.
                        *sandbox_permissions = SandboxPermissions::RequireEscalated;
                        *additional_permissions = None;
                    }
                    let approval_ctx = ApprovalContext {
                        exec_requirement: Some(requirement.clone()),
                        review_context: GuardianReviewContext::from(&tool_ctx.step_context),
                        cancellation_token: Some(tool_ctx.cancellation_token.clone()),
                        call_id: tool_ctx.call_id.clone(),
                        tool_name: tool_ctx.tool_name.clone(),
                        strict_auto_review,
                        approval_reason,
                        retry_reason: Some(retry_reason),
                        network_approval_context: None,
                    };

                    tool_ctx
                        .session
                        .request_approval(action, approval_ctx)
                        .await
                        .result?;
                }

                let retry_attempt = SandboxAttempt {
                    sandbox_override,
                    sandbox_requested: false,
                    permissions: initial_permissions,
                    exec_server_permissions: escalated_profile
                        .as_ref()
                        .unwrap_or(permission_profile),
                    sandbox_cwd: &sandbox_policy_cwd,
                    workspace_roots,
                    network_denial_cancellation_token: None,
                };

                // Second attempt.
                let escalated_attempt_start = Instant::now();
                let retry_result = Self::run_attempt(tool, req, tool_ctx, &retry_attempt).await;
                let escalated_duration = escalated_attempt_start.elapsed();
                match retry_result {
                    Ok(output) => {
                        otel.sandbox_outcome(
                            &otel_tn,
                            otel_ci,
                            "escalated",
                            initial_duration,
                            Some(escalated_duration),
                        );
                        Ok(OrchestratorRunResult { output })
                    }
                    Err(err) => {
                        if let Some(outcome) = sandbox_outcome_from_tool_error(&err) {
                            otel.sandbox_outcome(
                                &otel_tn,
                                otel_ci,
                                outcome,
                                initial_duration,
                                Some(escalated_duration),
                            );
                        }
                        Err(err)
                    }
                }
            }
            Err(err) => {
                if let Some(outcome) = sandbox_outcome_from_tool_error(&err) {
                    otel.sandbox_outcome(
                        &otel_tn,
                        otel_ci,
                        outcome,
                        initial_duration,
                        /*escalated_duration*/ None,
                    );
                }
                Err(err)
            }
        }
    }
}

fn sandbox_outcome_from_tool_error(err: &ToolError) -> Option<&'static str> {
    match err {
        ToolError::Codex(err) => match err.details() {
            CodexErrorDetails::Sandbox(SandboxErr::Denied { .. }) => Some("denied"),
            CodexErrorDetails::Sandbox(SandboxErr::Timeout { .. }) => Some("timed_out"),
            CodexErrorDetails::Sandbox(SandboxErr::Signal(_)) => Some("signal"),
            _ => None,
        },
        ToolError::Rejected(_) => None,
    }
}

fn build_denial_reason_from_output(_output: &ExecToolCallOutput) -> String {
    // Keep approval reason terse and stable for UX/tests, but accept the
    // output so we can evolve heuristics later without touching call sites.
    "command failed; retry without sandbox?".to_string()
}
