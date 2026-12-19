//! Coordinates command approvals and retries after executor-reported denials.
//! Guardian approval applies to the reviewed authority; escalating a sandboxed
//! attempt requires a fresh review of the retry.
use crate::guardian::GuardianReviewContext;
use crate::sandboxing::SandboxPermissions;
use crate::tools::approvals::ApprovalAction;
use crate::tools::approvals::ApprovalContext;
use crate::tools::approvals::ApprovalResolutionSource;
use crate::tools::sandboxing::ExecApprovalRequirement;
use crate::tools::sandboxing::SandboxOverride;
use crate::tools::sandboxing::ToolRuntime;
use crate::tools::sandboxing::default_exec_approval_requirement;
use crate::tools::sandboxing::sandbox_override_for_first_attempt;
use crate::tools::sandboxing::unsandboxed_execution_allowed;
use crate::unified_exec::UnifiedExecContext;
use crate::unified_exec::UnifiedExecError;
use codex_protocol::models::PermissionProfile;
use codex_protocol::permissions::PROTECTED_METADATA_PATH_NAMES;
use codex_protocol::permissions::file_system_root;
use codex_protocol::protocol::ExecCommandStatus;

pub(crate) struct ToolOrchestrator {
    pub(crate) command_rejection: Option<ExecCommandStatus>,
}

impl ToolOrchestrator {
    pub fn new() -> Self {
        Self {
            command_rejection: None,
        }
    }

    pub async fn run<Rq, Out, T>(
        &mut self,
        tool: &mut T,
        req: &Rq,
        tool_ctx: &UnifiedExecContext,
    ) -> Result<Out, UnifiedExecError>
    where
        T: ToolRuntime<Rq, Out>,
    {
        let turn_ctx = tool_ctx.step_context.turn.as_ref();
        let approval_policy = tool_ctx.step_context.settings.approval_policy();
        let strict_auto_review = turn_ctx.strict_auto_review_enabled();
        // 1) Approval
        let mut initial_approval_source = None;

        let environment = tool.turn_environment(req);
        let workspace_roots = environment.workspace_roots();
        let executor_managed_process_sandbox = tool.uses_executor_managed_process_sandbox(req);
        let permission_profile = environment.permission_profile();
        let permissions = if executor_managed_process_sandbox {
            // Keep the executor's workspace roots symbolic for policy checks.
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
                            UnifiedExecError::Rejected(format!(
                                "could not prepare approval action: {err}"
                            ))
                        })?;
                    let approval_ctx = ApprovalContext {
                        exec_requirement: Some(requirement.clone()),
                        review_context: GuardianReviewContext::from(&tool_ctx.step_context),
                        cancellation_token: Some(tool_ctx.cancellation_token.clone()),
                        call_id: tool_ctx.call_id.clone(),
                        strict_auto_review,
                        approval_reason: None,
                        retry_reason: None,
                        network_approval_context: None,
                    };
                    let approval = tool_ctx
                        .session
                        .request_approval(action, approval_ctx)
                        .await;
                    self.command_rejection = approval.command_rejection;
                    approval.result.map_err(UnifiedExecError::launch_approval)?;
                    initial_approval_source = approval.source;
                }
            }
            ExecApprovalRequirement::Forbidden { reason } => {
                return Err(UnifiedExecError::Rejected(reason.clone()));
            }
            ExecApprovalRequirement::NeedsApproval { reason, .. }
            | ExecApprovalRequirement::NeedsHumanApproval { reason } => {
                let action = tool
                    .approval_action(req, &tool_ctx.call_id)
                    .map_err(|err| {
                        UnifiedExecError::Rejected(format!(
                            "could not prepare approval action: {err}"
                        ))
                    })?;
                let approval_ctx = ApprovalContext {
                    exec_requirement: Some(requirement.clone()),
                    review_context: GuardianReviewContext::from(&tool_ctx.step_context),
                    cancellation_token: Some(tool_ctx.cancellation_token.clone()),
                    call_id: tool_ctx.call_id.clone(),
                    strict_auto_review,
                    approval_reason: reason.clone(),
                    retry_reason: None,
                    network_approval_context: None,
                };
                let approval = tool_ctx
                    .session
                    .request_approval(action, approval_ctx)
                    .await;
                self.command_rejection = approval.command_rejection;
                approval.result.map_err(UnifiedExecError::launch_approval)?;
                initial_approval_source = approval.source;
            }
        }

        // 2) Resolve the authority retained for subsequent terminal input.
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
                UnifiedExecError::Rejected(format!(
                    "could not verify exec-server support for escalation with denied reads: {err}"
                ))
            })?;
            if !matches!(info.platform_os.as_deref(), Some("windows" | "macos"))
                && !info
                    .capabilities
                    .linux_approved_root_write_preserves_restrictions
            {
                return Err(UnifiedExecError::Rejected(
                    "this exec-server cannot safely escalate with denied reads; upgrade the exec-server and retry"
                        .to_string(),
                ));
            }
        }
        let launch_permissions = escalated_profile.as_ref().unwrap_or(permission_profile);
        match tool.run(req, launch_permissions, tool_ctx).await {
            Ok(output) => Ok(output),
            Err(err @ UnifiedExecError::SandboxDenied { .. }) => {
                // Under `Never` or `OnRequest`, do not retry without sandbox;
                // surface a concise sandbox denial that preserves the
                // original output.
                if !tool.wants_no_sandbox_approval(approval_policy) || !unsandboxed_allowed {
                    return Err(err);
                }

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
                                UnifiedExecError::Rejected(format!(
                                    "could not prepare approval action: {err}"
                                ))
                            })?;
                    if let ApprovalAction::ExecCommand {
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
                        strict_auto_review,
                        approval_reason,
                        retry_reason: Some("command failed; retry without sandbox?".to_string()),
                        network_approval_context: None,
                    };

                    let approval = tool_ctx
                        .session
                        .request_approval(action, approval_ctx)
                        .await;
                    self.command_rejection = approval.command_rejection;
                    approval.result.map_err(UnifiedExecError::launch_approval)?;
                }

                tool.run(req, launch_permissions, tool_ctx).await
            }
            Err(err) => Err(err),
        }
    }
}
