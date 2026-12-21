use codex_protocol::AgentPath;
use codex_protocol::ResponseItemId;
use codex_protocol::ThreadId;
use codex_protocol::items::AgentMessageContent;
use codex_protocol::items::AgentMessageItem;
use codex_protocol::items::TurnItem;
use codex_protocol::items::UserMessageItem;
use codex_protocol::models::AgentMessageInputContent;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::AgentMailMetadata;
use codex_protocol::protocol::AgentMailOutcome;
use codex_protocol::protocol::ErrorEvent;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::HasLegacyEvent;
use codex_protocol::protocol::InterAgentCommunication;
use codex_protocol::protocol::ItemCompletedEvent;
use codex_protocol::protocol::RawResponseItemEvent;
use codex_protocol::protocol::TurnAbortReason;
use codex_protocol::protocol::TurnAbortedEvent;
use codex_protocol::protocol::TurnCompleteEvent;
use codex_protocol::protocol::TurnStartedEvent;
use codex_protocol::security_risk::SecurityRiskScore;
use codex_protocol::source_frame::SourceContent;
use codex_protocol::user_input::UserInput;
use codex_rollout::CompactedItem;
use codex_rollout::RolloutItem;
use codex_rollout::RolloutLine;
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;

use super::*;
use crate::protocol::thread_history::ThreadHistoryBuilder;
use crate::protocol::v2::AgentMailKind;
use crate::protocol::v2::ThreadItemPayload;
use crate::protocol::v2::TurnError;

#[test]
fn projects_context_source_receipts_without_reading_headers_inside_bodies() {
    use codex_protocol::items::FunctionCallOutputItem;
    use codex_protocol::models::FunctionCallOutputBody;
    use codex_protocol::source_frame::{SourceReceipt, envelope};

    let header = "\nSource \"@guide\":\n";
    let body = "α Source \"$fake\": CONTENT NOT ATTACHED: \"not a receipt\"";
    let failure = "\nSource \"@missing\": CONTENT NOT ATTACHED: \"File not found.\"\n";
    let text = envelope(
        &format!("{header}{body}\n{failure}"),
        &[(header.len(), header.len() + body.len())],
    );
    for name in ["attachments", "preload"] {
        let item = ThreadItemPayload::from(TurnItem::FunctionCallOutput(FunctionCallOutputItem {
            id: "context-1".to_owned(),
            name: name.to_owned(),
            namespace: Some("context".to_owned()),
            output: FunctionCallOutputBody::Text(text.clone()),
        }));
        let ThreadItemPayload::FunctionCallOutput {
            source_receipts,
            output,
            ..
        } = item
        else {
            panic!("expected context output")
        };
        assert_eq!(
            source_receipts,
            vec![
                SourceReceipt {
                    reference: "@guide".to_owned(),
                    diagnostic: None,
                    content: Some(SourceContent::Output {
                        part: None,
                        start: text.find(body).unwrap(),
                        end: text.find(body).unwrap() + body.len(),
                    }),
                },
                SourceReceipt {
                    reference: "@missing".to_owned(),
                    diagnostic: Some("File not found.".to_owned()),
                    content: None,
                }
            ]
        );
        assert_eq!(output, FunctionCallOutputBody::Text(text.clone()));
    }
}

#[test]
fn attachment_parts_keep_item_local_indices_across_rollout_replay() {
    use codex_protocol::items::FunctionCallOutputItem;
    use codex_protocol::models::FunctionCallOutputBody;
    use codex_protocol::source_frame::SourceReceipt;

    let output: FunctionCallOutputBody = serde_json::from_value(serde_json::json!([
        {"type":"input_text","text":"café"},
        {"type":"input_image","image_url":"data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==","detail":"low"},
        {"type":"input_image","file_id":"file-expired","detail":"high"}
    ])).unwrap();
    let mut source = FunctionCallOutputItem {
        id: "context-attachment".into(),
        namespace: Some("context".into()),
        name: "attachments".into(),
        output: output.clone(),
    };
    let item = TurnItem::FunctionCallOutput(source.clone());
    let record = item_completed(ThreadId::new(), "turn-a", item.clone());
    let saved = serde_json::to_vec(&record).unwrap();
    let replay = project(serde_json::from_slice(&saved).unwrap());
    let [change] = replay.changed_items.as_slice() else {
        panic!("missing replayed attachment");
    };
    assert_eq!(change.turn_id, "turn-a");
    assert_eq!(change.item.payload, ThreadItemPayload::from(item));
    let ThreadItemPayload::FunctionCallOutput {
        id,
        output: retained,
        source_receipts,
        ..
    } = &change.item.payload
    else {
        panic!("expected retained output");
    };
    assert_eq!(id, "context-attachment");
    assert_eq!(retained, &output);
    assert_eq!(
        source_receipts,
        &vec![
            SourceReceipt {
                reference: "Text 1".into(),
                diagnostic: None,
                content: Some(SourceContent::Output {
                    part: Some(0),
                    start: 0,
                    end: 5
                })
            },
            SourceReceipt {
                reference: "Image 2".into(),
                diagnostic: None,
                content: Some(SourceContent::Image { part: 1 })
            },
            SourceReceipt {
                reference: "Image 3".into(),
                diagnostic: None,
                content: Some(SourceContent::Image { part: 2 })
            },
        ]
    );
    source.namespace = Some("unrelated".into());
    let ThreadItemPayload::FunctionCallOutput {
        source_receipts, ..
    } = ThreadItemPayload::from(TurnItem::FunctionCallOutput(source))
    else {
        panic!("expected unrelated output");
    };
    assert!(source_receipts.is_empty());
}

#[test]
fn projects_one_authored_reply_from_live_and_persisted_mail() {
    let body = "## Summary\nFound the cause.\n\n~~~markdown\n## Not a boundary\n~~~\n\n\
                ## Details\nThe worker verified the release gate.";
    let mut reply = InterAgentCommunication::new(
        AgentPath::root().join("worker").unwrap(),
        AgentPath::root(),
        Vec::new(),
        format!(
            "Message Type: FINAL_ANSWER\nTask name: /root\nSender: /root/worker\nPayload:\n{body}"
        ),
        /*trigger_turn*/ false,
    );
    reply.id = Some(ResponseItemId::with_suffix("amsg", "reply"));
    let mut item = reply.to_model_input_item();
    item.set_turn_id_if_missing("receiving-turn");
    item.set_create_time_if_missing(serde_json::Number::from_f64(1.25).unwrap());
    let ResponseItem::AgentMessage { content, .. } = &mut item else {
        panic!("expected a retained mail item");
    };
    content.push(AgentMessageInputContent::InputText {
        text: codex_protocol::source_frame::envelope(
            "\nSource \"mchanges:amber1\":\nDIFF\n",
            &[(27, 31)],
        ),
    });

    let expected = ThreadItem {
        approval: None,
        started_at_ms: Some(1250),
        completed_at_ms: Some(1250),
        payload: ThreadItemPayload::AgentMail {
            id: "amsg_reply".to_owned(),
            kind: AgentMailKind::Reply,
            source_receipts: vec![codex_protocol::source_frame::SourceReceipt {
                reference: "mchanges:amber1".to_owned(),
                diagnostic: None,
                content: Some(SourceContent::Preview {
                    text: "DIFF".into(),
                    bytes: 4,
                }),
            }],
            completion_activity_id: Some("subagent-completed-child-turn".to_string()),
            sender: "/root/worker".to_owned(),
            recipient: "/root".to_owned(),
            text: body.to_owned(),
            summary: Some("Found the cause.\n\n~~~markdown\n## Not a boundary\n~~~".to_owned()),
            details: Some("The worker verified the release gate.".to_owned()),
        },
    };
    let metadata = AgentMailMetadata {
        authored_content_len: None,
        outcome: Some(AgentMailOutcome::Completed {
            activity_id: "subagent-completed-child-turn".to_string(),
        }),
    };
    let mut envelope = codex_history::ResponseItemEnvelope::new(item.clone());
    envelope.metadata.get_or_insert_default().agent_mail = Some(metadata.clone());
    let record = RolloutItem::ResponseItem(envelope);
    let notification = EventMsg::RawResponseItem(RawResponseItemEvent {
        item,
        agent_mail: Some(metadata),
    });
    assert_eq!(
        project(record.clone()).changed_items,
        vec![ThreadHistoryItemChange {
            turn_id: "receiving-turn".to_owned(),
            item: expected.clone(),
        }]
    );
    let mut history = ThreadHistoryBuilder::new();
    history.handle_event(&EventMsg::TurnStarted(TurnStartedEvent {
        turn_id: "receiving-turn".to_owned(),
        turn_attribution: None,
        root_turn_id: None,
        trace_id: None,
        started_at: Some(1),
        model_context_window: None,
    }));
    assert_eq!(
        history
            .handle_event_with_changes(&notification)
            .changed_items[0]
            .item,
        expected
    );
    history.handle_rollout_item(&record);
    assert_eq!(history.finish()[0].items, vec![expected]);
}

#[test]
fn projects_empty_completed_reply_with_normalized_text_and_skips_unlinked_empty_reply() {
    let mut empty_reply = InterAgentCommunication::new(
        AgentPath::root().join("worker").unwrap(),
        AgentPath::root(),
        Vec::new(),
        "Message Type: FINAL_ANSWER\nTask name: /root\nSender: /root/worker\nPayload:\n   \n"
            .to_owned(),
        false,
    );
    empty_reply.id = Some(codex_protocol::ResponseItemId::with_suffix(
        "amsg",
        "empty_reply",
    ));
    let mut item = empty_reply.to_model_input_item();
    item.set_turn_id_if_missing("receiving-turn");

    let linked_metadata = AgentMailMetadata {
        authored_content_len: None,
        outcome: Some(AgentMailOutcome::Completed {
            activity_id: "subagent-completed-empty".to_string(),
        }),
    };
    let (turn_id, projected) = ThreadItem::from_delivered_agent_mail(&item, Some(&linked_metadata))
        .expect("linked empty reply should project");
    assert_eq!(turn_id, "receiving-turn");
    assert_eq!(
        projected.payload,
        ThreadItemPayload::AgentMail {
            id: "amsg_empty_reply".to_owned(),
            kind: AgentMailKind::Reply,
            source_receipts: Vec::new(),
            completion_activity_id: Some("subagent-completed-empty".to_string()),
            sender: "/root/worker".to_owned(),
            recipient: "/root".to_owned(),
            text: String::new(),
            summary: None,
            details: None,
        }
    );

    assert_eq!(ThreadItem::from_delivered_agent_mail(&item, None), None);
}

#[test]
fn projects_consumed_message_without_treating_accepted_or_encrypted_mail_as_delivery() {
    let mut message = InterAgentCommunication::new(
        AgentPath::root(),
        AgentPath::root().join("worker").unwrap(),
        Vec::new(),
        "Message Type: MESSAGE\nTask name: /root/worker\nSender: /root\nPayload:\nFirst line.\nSecond line."
            .to_owned(),
        /*trigger_turn*/ false,
    );
    message.id = Some(ResponseItemId::with_suffix("amsg", "message"));
    let mut item = message.to_model_input_item();
    assert!(ThreadItem::from_delivered_agent_mail(&item, /*metadata*/ None).is_none());

    item.set_turn_id_if_missing("receiving-turn");
    assert_eq!(
        ThreadItem::from_delivered_agent_mail(&item, /*metadata*/ None),
        Some((
            "receiving-turn",
            ThreadItem::untimed(ThreadItemPayload::AgentMail {
                id: "amsg_message".to_owned(),
                kind: AgentMailKind::Message,
                source_receipts: Vec::new(),
                completion_activity_id: None,
                sender: "/root".to_owned(),
                recipient: "/root/worker".to_owned(),
                text: "First line.\nSecond line.".to_owned(),
                summary: None,
                details: None,
            }),
        ))
    );
    let ResponseItem::AgentMessage { content, .. } = &mut item else {
        panic!("expected a retained mail item");
    };
    content.push(AgentMessageInputContent::EncryptedContent {
        encrypted_content: "private".to_owned(),
    });
    assert!(ThreadItem::from_delivered_agent_mail(&item, /*metadata*/ None).is_none());
}

#[test]
fn projects_legacy_foreign_mail_separately_from_its_source_body() {
    let actor = ThreadId::new();
    let attribution = serde_json::json!({"actorId": actor, "agentPath": "/root"});
    let acquired =
        codex_protocol::source_frame::envelope("\nSource \"@note\":\nsecret", &[(17, 23)]);
    let mut mail = InterAgentCommunication::new(
        AgentPath::root(),
        AgentPath::root(),
        Vec::new(),
        format!(
            "Foreign sender: {attribution}\nRead @note\n\nReloaded context (tool output). Already read.\n{acquired}"
        ),
        /*trigger_turn*/ false,
    );
    mail.id = Some(ResponseItemId::with_suffix("amsg", "legacy"));
    let mut item = mail.to_model_input_item();
    item.set_turn_id_if_missing("recipient-turn");
    assert_eq!(
        ThreadItem::from_delivered_agent_mail(&item, None),
        Some((
            "recipient-turn",
            ThreadItem::untimed(ThreadItemPayload::AgentMail {
                id: "amsg_legacy".to_owned(),
                kind: AgentMailKind::Message,
                sender: actor.to_string(),
                recipient: "/root".to_owned(),
                text: "Read @note".to_owned(),
                source_receipts: vec![codex_protocol::source_frame::SourceReceipt {
                    reference: "@note".to_owned(),
                    diagnostic: None,
                    content: Some(SourceContent::Preview {
                        text: "secret".into(),
                        bytes: 6
                    }),
                }],
                completion_activity_id: None,
                summary: None,
                details: None,
            })
        ))
    );
}

#[test]
fn projects_authored_assignment_without_model_source_expansion() {
    let mut message = InterAgentCommunication::new(
        AgentPath::root(),
        AgentPath::root().join("worker").unwrap(),
        Vec::new(),
        "Message Type: NEW_TASK\nTask name: /root/worker\nSender: /root\nPayload:\nReview café @README.md."
            .to_owned(),
        /*trigger_turn*/ true,
    );
    message.id = Some(ResponseItemId::with_suffix("amsg", "assignment"));
    let acquired =
        codex_protocol::source_frame::envelope("\nSource \"@README.md\":\nprivate\n", &[(22, 29)]);
    message.append_acquired_sources(&acquired);
    let mut item = message.to_model_input_item();
    item.set_turn_id_if_missing("receiving-turn");
    let ResponseItem::AgentMessage { content, .. } = &item else {
        panic!("expected model-facing mail");
    };
    assert_eq!(
        *content,
        vec![AgentMessageInputContent::InputText {
            text: format!(
                "Message Type: NEW_TASK\nTask name: /root/worker\nSender: /root\nPayload:\nReview café @README.md.\n\n{acquired}"
            ),
        }]
    );
    let metadata = AgentMailMetadata {
        authored_content_len: message.authored_content_len,
        outcome: None,
    };
    let expected = ThreadItem::untimed(ThreadItemPayload::AgentMail {
        id: "amsg_assignment".to_owned(),
        kind: AgentMailKind::Assignment,
        source_receipts: vec![codex_protocol::source_frame::SourceReceipt {
            reference: "@README.md".to_owned(),
            diagnostic: None,
            content: Some(SourceContent::Preview {
                text: "private".into(),
                bytes: 7,
            }),
        }],
        completion_activity_id: None,
        sender: "/root".to_owned(),
        recipient: "/root/worker".to_owned(),
        text: "Review café @README.md.".to_owned(),
        summary: None,
        details: None,
    });
    assert_eq!(
        ThreadItem::from_delivered_agent_mail(&item, Some(&metadata)),
        Some(("receiving-turn", expected.clone()))
    );
    let mut saved = codex_history::ResponseItemEnvelope::new(item);
    saved.metadata.get_or_insert_default().agent_mail = Some(metadata);
    let saved = serde_json::to_value(RolloutItem::ResponseItem(saved)).unwrap();
    let replay = project(serde_json::from_value(saved).unwrap());
    assert_eq!(replay.changed_items[0].item, expected);
}

#[test]
fn legacy_history_retains_collaboration_and_reset_without_duplicate_markers() {
    use codex_protocol::items::CollabAgentObservation;
    use codex_protocol::items::CollabAgentTool;
    use codex_protocol::items::CollabAgentToolCallItem;
    use codex_protocol::items::CollabAgentToolCallStatus;
    use codex_protocol::items::ContextCompactionItem;
    use codex_protocol::protocol::ThreadHistoryMode;

    let thread_id = ThreadId::new();
    let turn_id = "legacy-turn";
    let worker = ThreadId::new();
    let mut history = ThreadHistoryBuilder::new();
    history.handle_event(&EventMsg::TurnStarted(TurnStartedEvent {
        turn_id: turn_id.to_owned(),
        turn_attribution: None,
        root_turn_id: None,
        trace_id: None,
        started_at: Some(1),
        model_context_window: None,
    }));

    let mut expected = Vec::new();
    for item in [
        TurnItem::CollabAgentToolCall(CollabAgentToolCallItem {
            id: "message".to_owned(),
            tool: CollabAgentTool::FollowupTask,
            status: CollabAgentToolCallStatus::Completed,
            sender_thread_id: thread_id,
            receiver_thread_ids: vec![worker],
            receiver_agents: Vec::new(),
            prompt: Some("Check reopened sessions.".to_owned()),
            model: None,
            reasoning_effort: None,
            agents_states: Default::default(),
            observation: Some(CollabAgentObservation {
                agent_names: vec!["/root/worker".to_owned()],
                wait: None,
            }),
        }),
        TurnItem::CollabAgentToolCall(CollabAgentToolCallItem {
            id: "list".to_owned(),
            tool: CollabAgentTool::ListAgents,
            status: CollabAgentToolCallStatus::Completed,
            sender_thread_id: thread_id,
            receiver_thread_ids: Vec::new(),
            receiver_agents: Vec::new(),
            prompt: None,
            model: None,
            reasoning_effort: None,
            agents_states: Default::default(),
            observation: Some(CollabAgentObservation {
                agent_names: vec!["/root/worker".to_owned()],
                wait: None,
            }),
        }),
        TurnItem::ContextCompaction(ContextCompactionItem {
            id: "reset".to_owned(),
            summary_free: true,
            context_tokens: Some(171_300),
            context_window: Some(285_000),
            summary: None,
            source_acquisition: None,
        }),
    ] {
        expected.push(ThreadItem {
            payload: item.clone().into(),
            approval: None,
            started_at_ms: Some(1000),
            completed_at_ms: Some(1330),
        });
        let event = EventMsg::ItemCompleted(ItemCompletedEvent {
            thread_id,
            turn_id: turn_id.to_owned(),
            item,
            started_at_ms: Some(1000),
            completed_at_ms: 1330,
            content_token_count: None,
        });
        // Native collaboration still emits its old marker; resets only fan out
        // the old marker to raw event consumers, without storing it.
        let compatibility = if expected.len() == 1 {
            let events = event.as_legacy_events(/*show_raw_agent_reasoning*/ false);
            assert!(matches!(events.as_slice(), [EventMsg::SubAgentActivity(_)]));
            events
        } else {
            Vec::new()
        };
        for event in std::iter::once(event).chain(compatibility) {
            let record = RolloutItem::EventMsg(event);
            let saved = codex_rollout::persisted_rollout_item(&record, ThreadHistoryMode::Legacy)
                .expect("legacy rollout preserves the transcript item");
            history.handle_rollout_item(saved.as_ref());
        }
    }
    assert_eq!(history.finish()[0].items, expected);
}

#[test]
fn projects_native_failed_mail_and_unsuccessful_reset_after_reopening() {
    use codex_protocol::protocol::ContextReset;
    use codex_protocol::protocol::ContextResetStatus;

    let mut message = InterAgentCommunication::new(
        AgentPath::root().join("worker").unwrap(),
        AgentPath::root(),
        Vec::new(),
        "Message Type: FINAL_ANSWER\nTask name: /root\nSender: /root/worker\nPayload:\nThe review did not finish.".to_owned(),
        /*trigger_turn*/ false,
    );
    message.id = Some(ResponseItemId::with_suffix("amsg", "failed"));
    let mut item = message.to_model_input_item();
    item.set_turn_id_if_missing("receiving-turn");
    let metadata = AgentMailMetadata {
        authored_content_len: None,
        outcome: Some(AgentMailOutcome::Failed),
    };
    let live = ThreadItem::from_delivered_agent_mail(&item, Some(&metadata))
        .unwrap()
        .1;
    assert!(matches!(
        live.payload,
        ThreadItemPayload::AgentMail {
            kind: AgentMailKind::Failed,
            ..
        }
    ));
    let mut record = codex_history::ResponseItemEnvelope::new(item);
    record.metadata.get_or_insert_default().agent_mail = Some(metadata);
    assert_eq!(
        project(RolloutItem::ResponseItem(record)).changed_items[0].item,
        live
    );

    let mut receipt = ContextReset {
        thread_id: "thread".to_owned(),
        turn_id: "reset-turn".to_owned(),
        request_id: "request".to_owned(),
        status: ContextResetStatus::Failed,
        diagnostic: Some("reload failed".to_owned()),
    };
    let expected = ThreadItem::from_context_reset_outcome(&receipt).unwrap();
    let failure = RolloutItem::EventMsg(EventMsg::ContextReset(receipt.clone()));
    let mut history = ThreadHistoryBuilder::new();
    history.handle_rollout_item(&failure);
    assert_eq!(history.finish()[0].items, vec![expected.clone()]);
    assert_eq!(project(failure).changed_items[0].item, expected);
    receipt.status = ContextResetStatus::Completed;
    assert!(
        project(RolloutItem::EventMsg(EventMsg::ContextReset(receipt)))
            .changed_items
            .is_empty()
    );
}

#[test]
fn projects_turn_lifecycle_without_prior_builder_state() {
    let started = project(RolloutItem::EventMsg(EventMsg::TurnStarted(
        TurnStartedEvent {
            turn_attribution: None,
            turn_id: "turn-1".to_string(),
            root_turn_id: Some("root-turn".into()),
            trace_id: None,
            started_at: Some(10),
            model_context_window: None,
        },
    )));
    let completed = project(RolloutItem::EventMsg(EventMsg::TurnComplete(
        TurnCompleteEvent {
            root_turn_id: Some("root-turn".into()),
            turn_id: "turn-1".to_string(),
            last_agent_message: None,
            error: None,
            started_at: Some(10),
            completed_at: Some(20),
            duration_ms: Some(10_000),
            time_to_first_token_ms: None,
        },
    )));

    assert_eq!(started.changed_turns.len(), 1);
    assert_eq!(started.changed_turns[0].turn_id, "turn-1");
    assert_eq!(started.changed_turns[0].status, TurnStatus::InProgress);
    assert_eq!(started.changed_turns[0].started_at, Some(10));
    assert_eq!(
        started.changed_turns[0].root_turn_id.as_deref(),
        Some("root-turn")
    );
    assert_eq!(
        completed,
        ThreadHistoryChangeSet {
            changed_turns: vec![ThreadHistoryTurnMetadata {
                turn_id: "turn-1".to_string(),
                root_turn_id: Some("root-turn".into()),
                status: TurnStatus::Completed,
                error: None,
                started_at: Some(10),
                completed_at: Some(20),
                duration_ms: Some(10_000),
            }],
            ..Default::default()
        }
    );
}

#[test]
fn projects_failed_turn_completion_as_snapshot() {
    let error = ErrorEvent {
        misalignment: None,
        message: "request failed".to_string(),
        codex_error_info: None,
        rejected_audio_file_ids: Vec::new(),
    };

    let changes = project(RolloutItem::EventMsg(EventMsg::TurnComplete(
        TurnCompleteEvent {
            root_turn_id: None,
            turn_id: "turn-1".to_string(),
            last_agent_message: None,
            error: Some(error),
            started_at: Some(10),
            completed_at: Some(20),
            duration_ms: Some(10_000),
            time_to_first_token_ms: None,
        },
    )));

    assert_eq!(
        changes,
        ThreadHistoryChangeSet {
            changed_turns: vec![ThreadHistoryTurnMetadata {
                turn_id: "turn-1".to_string(),
                root_turn_id: None,
                status: TurnStatus::Failed,
                error: Some(TurnError {
                    misalignment: None,
                    message: "request failed".to_string(),
                    codex_error_info: None,
                    additional_details: None,
                }),
                started_at: Some(10),
                completed_at: Some(20),
                duration_ms: Some(10_000),
            }],
            ..Default::default()
        }
    );
}

#[test]
fn projects_completed_canonical_turn_items() {
    let thread_id = ThreadId::default();
    let user_item = TurnItem::UserMessage(UserMessageItem {
        id: "user-1".to_string(),
        client_id: None,
        spilled_path: None,
        content: vec![UserInput::Text {
            text: "hello".to_string(),
            text_elements: Vec::new(),
        }],
    });
    let agent_item = TurnItem::AgentMessage(AgentMessageItem {
        moderation: None,
        id: "agent-1".to_string(),
        content: vec![AgentMessageContent::Text {
            text: "done".to_string(),
        }],
        phase: None,
        memory_citation: None,
        delivery: None,
        questions: None,
    });

    let user_changes = project(item_completed(thread_id, "turn-1", user_item.clone()));
    let agent_changes = project(item_completed(thread_id, "turn-1", agent_item.clone()));

    assert_eq!(
        user_changes.changed_items,
        vec![ThreadHistoryItemChange {
            turn_id: "turn-1".to_string(),
            item: ThreadItem {
                payload: ThreadItemPayload::from(user_item),
                approval: None,
                started_at_ms: Some(100),
                completed_at_ms: Some(123)
            }
        }]
    );
    assert_eq!(
        agent_changes.changed_items,
        vec![ThreadHistoryItemChange {
            turn_id: "turn-1".to_string(),
            item: ThreadItem {
                payload: ThreadItemPayload::from(agent_item),
                approval: None,
                started_at_ms: Some(100),
                completed_at_ms: Some(123)
            }
        }]
    );
}

#[test]
fn projects_optional_completed_item_lifecycle_timestamps() {
    let item = TurnItem::UserMessage(UserMessageItem {
        id: "user-1".to_string(),
        client_id: None,
        spilled_path: None,
        content: Vec::new(),
    });

    for (started_at_ms, completed_at_ms, expected_completed_at_ms) in
        [(None, 123, Some(123)), (Some(100), 0, None)]
    {
        let changes = project(RolloutItem::EventMsg(EventMsg::ItemCompleted(
            ItemCompletedEvent {
                content_token_count: None,
                thread_id: ThreadId::default(),
                turn_id: "turn-1".to_string(),
                item: item.clone(),
                started_at_ms,
                completed_at_ms,
            },
        )));

        assert_eq!(
            changes,
            ThreadHistoryChangeSet {
                changed_items: vec![ThreadHistoryItemChange {
                    turn_id: "turn-1".to_string(),
                    item: ThreadItem {
                        payload: ThreadItemPayload::from(item.clone()),
                        approval: None,
                        started_at_ms,
                        completed_at_ms: expected_completed_at_ms
                    }
                }],
                ..Default::default()
            }
        );
    }
}

#[test]
fn ignores_legacy_abort_without_turn_id_and_context_only_records() {
    let aborted = project(RolloutItem::EventMsg(EventMsg::TurnAborted(
        TurnAbortedEvent {
            root_turn_id: None,
            turn_id: None,
            reason: TurnAbortReason::Interrupted,
            error: None,
            started_at: None,
            completed_at: None,
            duration_ms: None,
        },
    )));
    let compacted = project(RolloutItem::Compacted(Box::new(CompactedItem {
        message: String::new(),
        replacement_history: None,
        retained_context: None,
        guardian_history: None,
        mcp_resource_origins: None,
        window_number: None,
        first_window_id: None,
        previous_window_id: None,
        window_id: None,
        compaction_response_id: None,
        latest_token_usage_record: None,
        resume_metadata: None,
    })));
    let security_risk = project(RolloutItem::SecurityRiskScore(SecurityRiskScore {
        scores: BTreeMap::from([("action_risk".to_string(), 0.92)]),
        call_id: None,
        action: None,
        sampled_at: None,
    }));

    assert!(aborted.is_empty());
    assert!(compacted.is_empty());
    assert!(security_risk.is_empty());
}

#[test]
fn projects_identified_turn_aborts() {
    let changes = project(RolloutItem::EventMsg(EventMsg::TurnAborted(
        TurnAbortedEvent {
            root_turn_id: Some("root-turn".into()),
            turn_id: Some("turn-1".to_string()),
            reason: TurnAbortReason::Interrupted,
            error: None,
            started_at: Some(10),
            completed_at: Some(20),
            duration_ms: Some(10_000),
        },
    )));

    assert_eq!(
        changes,
        ThreadHistoryChangeSet {
            changed_turns: vec![ThreadHistoryTurnMetadata {
                turn_id: "turn-1".to_string(),
                root_turn_id: Some("root-turn".into()),
                status: TurnStatus::Interrupted,
                error: None,
                started_at: Some(10),
                completed_at: Some(20),
                duration_ms: Some(10_000),
            }],
            ..Default::default()
        }
    );
}

fn project(item: RolloutItem) -> ThreadHistoryChangeSet {
    project_rollout_line(&RolloutLine {
        timestamp: "2026-07-09T00:00:00.000Z".to_string(),
        ordinal: Some(7),
        item,
    })
}

fn item_completed(thread_id: ThreadId, turn_id: &str, item: TurnItem) -> RolloutItem {
    RolloutItem::EventMsg(EventMsg::ItemCompleted(ItemCompletedEvent {
        content_token_count: None,
        thread_id,
        turn_id: turn_id.to_string(),
        item,
        started_at_ms: Some(100),
        completed_at_ms: 123,
    }))
}

#[test]
fn rich_figures_keep_order_across_live_resumed_and_paged_threads() {
    use crate::protocol::thread_history::build_turns_from_rollout_items;
    use codex_protocol::items::FunctionCallOutputItem;

    let main = ThreadId::new();
    let mut parent = Vec::new();
    for (id, turn, root) in [
        (main, "main", None),
        (ThreadId::new(), "delegate", Some("main")),
        (ThreadId::new(), "fork", None),
    ] {
        // A fork replays its inherited prefix with the original thread ID.
        let mut records = if turn == "fork" {
            parent.clone()
        } else {
            Vec::new()
        };
        records.push(RolloutItem::EventMsg(EventMsg::TurnStarted(
            TurnStartedEvent {
                turn_attribution: None,
                turn_id: turn.into(),
                root_turn_id: root.map(str::to_owned),
                trace_id: None,
                started_at: Some(1),
                model_context_window: None,
            },
        )));
        for (index,json) in [
            r#"{"version":1,"type":"report","title":"CI","blocks":[{"type":"heading","text":"Frozen"},{"type":"metrics","title":"Time","items":[{"label":"Build","value":3,"interpretation":"neutral"}]},{"type":"table","title":"Tests","columns":["Passed"],"rows":[[12]]}]}"#,
            r#"{"version":1,"type":"pr","title":"Ship","repo":"a/b","number":4,"state":"open","url":"https://example.org/4","observedAt":42}"#,
        ].into_iter().enumerate() {
            records.push(item_completed(id,turn,TurnItem::FunctionCallOutput(FunctionCallOutputItem::code_mode_figure(turn,index,json.into()))));
        }
        records.push(RolloutItem::EventMsg(EventMsg::TurnComplete(
            TurnCompleteEvent {
                root_turn_id: root.map(str::to_owned),
                turn_id: turn.into(),
                last_agent_message: None,
                error: None,
                started_at: Some(1),
                completed_at: Some(2),
                duration_ms: Some(1000),
                time_to_first_token_ms: None,
            },
        )));
        let mut live = ThreadHistoryBuilder::new();
        let mut paged = ThreadHistoryBuilder::new();
        for record in &records {
            let RolloutItem::EventMsg(event) = record else {
                unreachable!()
            };
            live.handle_event(event);
            paged.handle_live_paginated_event(event);
        }
        let saved: Vec<RolloutItem> =
            serde_json::from_slice(&serde_json::to_vec(&records).unwrap()).unwrap();
        let resumed = build_turns_from_rollout_items(&saved);
        assert_eq!(live.finish(), resumed);
        assert_eq!(paged.finish(), resumed);
        let items: Vec<_> = resumed
            .iter()
            .flat_map(|t| t.items.iter().map(|item| (t.id.clone(), item.clone())))
            .collect();
        assert_eq!(items.len(), if turn == "fork" { 4 } else { 2 });
        assert_eq!(
            saved
                .into_iter()
                .flat_map(|record| project(record).changed_items)
                .map(|c| (c.turn_id, c.item))
                .collect::<Vec<_>>(),
            items
        );
        if id == main {
            parent = records;
        }
    }
}
