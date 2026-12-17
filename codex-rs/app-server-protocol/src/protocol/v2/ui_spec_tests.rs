use super::*;
use crate::FileUpdateChange;
use crate::ServerNotification;
use crate::ThreadHistoryBuilder;
use crate::build_turns_from_rollout_items;
use crate::item_event_to_server_notification;
use codex_protocol::ThreadId;
use codex_protocol::items::FileChangeItem;
use codex_protocol::items::TurnItem;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::ItemCompletedEvent;
use codex_protocol::protocol::PatchApplyStatus;
use codex_protocol::protocol::PatchApplyUpdatedEvent;
use codex_protocol::protocol::TurnStartedEvent;
use codex_rollout::RolloutItem;
use pretty_assertions::assert_eq;
use serde_json::json;

#[test]
fn core_props_are_closed_but_future_elements_round_trip() {
    let spec = json!({
        "version": 1, "root": "card", "state": {"open": true}, "fallbackText": "Progress",
        "elements": {
            "card": {"type": "Card", "props": {"title": "Progress", "badge": "1/1", "status": "done"}, "children": ["list", "more"]},
            "list": {"type": "Checklist", "props": {}, "children": ["step"]},
            "step": {"type": "CheckItem", "props": {"label": "Compile", "status": "done", "index": 1}},
            "more": {"type": "Chart", "props": {"title": "Builds", "points": [5, 3]}}
        }
    });
    let parsed: UiSpec = serde_json::from_value(spec.clone()).unwrap();
    assert!(matches!(
        parsed.elements["more"],
        UiResponseElement::Extension(_)
    ));
    assert!(serde_json::from_value::<UiElement>(spec["elements"]["more"].clone()).is_err());
    assert_eq!(serde_json::to_value(parsed).unwrap(), spec);
    for bad in [
        json!({"type":"CheckItem", "props":{"label":"x","status":"unknown"}}),
        json!({"type":"Callout", "props":{"tone":"success","body":"x"}}),
        json!({"type":"Text", "props":{"body":"x","action":"run"}}),
        json!({"type":"Card", "props":{}, "children":[]}),
    ] {
        assert!(serde_json::from_value::<UiResponseElement>(bad).is_err());
    }
}

#[test]
fn live_history_and_rollout_preserve_the_same_per_file_spec_and_patch() {
    let spec = json!({
        "version": 1, "root": "a", "fallbackText": "Note",
        "elements": {
            "a": {"type": "Text", "props": {"body": "Note"}, "children": ["extra"]},
            "extra": {"type": "Chart", "props": {"points": [2, 5]}},
        }
    });
    let mut future = spec.clone();
    future["version"] = json!(2);
    let changes: std::collections::HashMap<
        std::path::PathBuf,
        codex_protocol::protocol::FileChange,
    > = serde_json::from_value(json!({
        "a": {"type":"update", "unified_diff":"+hello", "move_path":null, "uiSpec":spec},
        "b": {"type":"add", "content":"legacy"},
        "c": {"type":"delete", "content":"old", "uiSpec":{"version":1}},
        "d": {"type":"add", "content":"future", "uiSpec":future}
    }))
    .unwrap();
    let expected = json!([
        {"path":"a","kind":{"type":"update","move_path":null},"diff":"+hello","uiSpec":spec},
        {"path":"b","kind":{"type":"add"},"diff":"legacy"},
        {"path":"c","kind":{"type":"delete"},"diff":"old"},
        {"path":"d","kind":{"type":"add"},"diff":"future","uiSpec":future}
    ]);
    let patch = EventMsg::PatchApplyUpdated(PatchApplyUpdatedEvent {
        call_id: "id".into(),
        changes: changes.clone(),
        complete: true,
    });
    let ServerNotification::FileChangePatchUpdated(update) =
        item_event_to_server_notification(patch, "thread", "turn")
    else {
        panic!("expected patch update")
    };
    assert_eq!(serde_json::to_value(update.changes).unwrap(), expected);

    let start = EventMsg::TurnStarted(TurnStartedEvent {
        turn_id: "turn".into(),
        turn_attribution: None,
        root_turn_id: None,
        trace_id: None,
        started_at: None,
        model_context_window: None,
    });
    let event = EventMsg::ItemCompleted(ItemCompletedEvent {
        thread_id: ThreadId::new(),
        turn_id: "turn".into(),
        item: TurnItem::FileChange(FileChangeItem {
            id: "id".into(),
            changes,
            status: Some(PatchApplyStatus::Completed),
            auto_approved: None,
            stdout: None,
            stderr: None,
        }),
        content_token_count: None,
        started_at_ms: None,
        completed_at_ms: 1,
    });
    let ServerNotification::ItemCompleted(live) =
        item_event_to_server_notification(event.clone(), "thread", "turn")
    else {
        panic!("expected completed item")
    };
    let mut paged = ThreadHistoryBuilder::new();
    paged.handle_live_paginated_event(&start);
    paged.handle_live_paginated_event(&event);
    let rollout = [RolloutItem::EventMsg(start), RolloutItem::EventMsg(event)];
    let saved = serde_json::to_vec(&rollout).unwrap();
    let replay = build_turns_from_rollout_items(&serde_json::from_slice::<Vec<_>>(&saved).unwrap());
    for item in [
        &live.item,
        &paged.active_turn_snapshot().unwrap().items[0],
        &replay[0].items[0],
    ] {
        assert_eq!(serde_json::to_value(item).unwrap()["changes"], expected);
    }
    let legacy = serde_json::from_value::<FileUpdateChange>(expected[1].clone()).unwrap();
    assert_eq!(serde_json::to_value(legacy).unwrap(), expected[1]);
}

#[test]
fn oversized_inline_spec_does_not_hide_the_raw_file_change() {
    let changes = serde_json::from_value(json!({
        "large": {"type":"add", "content":"raw", "uiSpec":{
            "version":1,"root":"t","elements":{"t":{"type":"Text","props":{"body":"x".repeat(512 << 10)}}}
        }}
    })).unwrap();
    assert_eq!(
        serde_json::to_value(crate::convert_patch_changes(&changes)).unwrap(),
        json!([{"path":"large","kind":{"type":"add"},"diff":"raw"}])
    );
}
#[test]
fn authored_visualization_rejects_bad_graphs_props_versions_and_large_data() {
    let spec = serde_json::json!({
        "version": 1, "root": "table", "fallbackText": "One result",
        "elements": { "table": {"type": "Table", "props": {"columns": ["Checks"], "rows": [["Passed"]]}} }
    });
    assert!(UiSpec::admit_authored(&spec.to_string()).is_ok());
    for (pointer, value) in [
        ("/version", serde_json::json!(2)),
        ("/root", serde_json::json!("missing")),
        ("/elements/table/type", serde_json::json!("Unknown")),
        (
            "/elements/table/props/rows",
            serde_json::json!({ "bad": "row" }),
        ),
        ("/fallbackText", serde_json::json!("x".repeat(25_000))),
    ] {
        let mut bad = spec.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(
            UiSpec::admit_authored(&bad.to_string()).is_err(),
            "{pointer}"
        );
    }
    let mut bad = spec;
    bad["elements"]["table"]["children"] = serde_json::json!(["table"]);
    assert!(UiSpec::admit_authored(&bad.to_string()).is_err());
}

#[test]
fn authored_rich_visuals_are_closed_bounded_and_have_a_fallback() {
    let flow = json!({
        "version": 1, "root": "view",
        "elements": {"view": {
            "type": "FlowDiagram", "props": {
                "title": "Request flow",
                "layers": [[{"id":"client","label":"Client"}],[{"id":"server","label":"Runtime"}]],
                "links": [{"from":"client","to":"server","label":"Request"}]
            }
        }}
    });
    let line = json!({
        "version": 1, "root": "view",
        "elements": {"view": {
            "type": "LineChart", "props": {
                "title": "Payload", "labels": ["Start","End"], "unit": "tokens",
                "series": [{"label":"Replay","values":[-2,10]},{"label":"Continue","values":[3,3]}]
            }
        }}
    });
    assert_eq!(
        UiSpec::admit_authored(&flow.to_string())
            .unwrap()
            .fallback_text
            .as_deref(),
        Some("Connections: Client → Runtime (Request)")
    );
    assert_eq!(
        UiSpec::admit_authored(&line.to_string())
            .unwrap()
            .fallback_text
            .as_deref(),
        Some("End — Replay: 10 tokens, Continue: 3 tokens")
    );
    for (spec, field, value) in [
        (&flow, "links", json!([{"from":"server","to":"client"}])),
        (&flow, "links", json!([{"from":"client","to":"missing"}])),
        (
            &flow,
            "links",
            json!(vec![json!({"from":"client","to":"server"}); 25]),
        ),
        (
            &flow,
            "layers",
            json!([[{"id":"a","label":"A"}], [{"id":"a","label":"B"}]]),
        ),
        (&flow, "actions", json!(["run"])),
        (&line, "labels", json!(vec!["x"; 25])),
        (&line, "series", json!([{"label":"one","values":[1]}])),
        (&line, "series", json!([{"label":"one","values":[1, 2e12]}])),
        (
            &line,
            "series",
            json!([{"label":"one","values":[1, 2]}, {"label":"one","values":[1, 2]}]),
        ),
        (&line, "$dynamic", json!("runtime code")),
    ] {
        let mut invalid = spec.clone();
        invalid["elements"]["view"]["props"][field] = value;
        assert!(
            UiSpec::admit_authored(&invalid.to_string()).is_err(),
            "{field}"
        );
    }
    let mut with_neighbor = line.clone();
    with_neighbor["root"] = json!("wrapper");
    with_neighbor["elements"]["wrapper"] = json!({"type":"Stack","props":{},"children":["view"]});
    assert!(UiSpec::admit_authored(&with_neighbor.to_string()).is_err());
    let mut supplied = flow;
    let mut skip_layer = supplied.clone();
    skip_layer["elements"]["view"]["props"]["layers"] = json!([[{"id":"client","label":"Client"}], [{"id":"cache","label":"Cache"}], [{"id":"server","label":"Runtime"}]]);
    assert_eq!(
        UiSpec::admit_authored(&skip_layer.to_string())
            .unwrap()
            .fallback_text
            .as_deref(),
        Some("Connections: Client → Runtime (Request)")
    );
    supplied["fallbackText"] = json!("The runtime handles the request.");
    assert_eq!(
        UiSpec::admit_authored(&supplied.to_string())
            .unwrap()
            .fallback_text
            .as_deref(),
        Some("The runtime handles the request.")
    );
}

#[test]
fn authored_flow_fallback_retains_complete_edges_within_budget() {
    let layers: Vec<_> = (0..4)
        .map(|layer| {
            (0..3)
                .map(|slot| json!({"id": format!("{layer}-{slot}"), "label": "界".repeat(21)}))
                .collect::<Vec<_>>()
        })
        .collect();
    let links: Vec<_> = (0..3)
        .flat_map(|layer| {
            (0..3).flat_map(move |from| {
                (0..3).map(move |to| {
                    json!({
                        "from": format!("{layer}-{from}"), "to": format!("{}-{to}", layer + 1),
                        "label": "有".repeat(21)
                    })
                })
            })
        })
        .take(24)
        .collect();
    let input = json!({"version":1,"root":"flow","elements":{"flow":{"type":"FlowDiagram",
        "props":{"title":"Large graph","layers":layers,"links":links}}}});
    let fallback = UiSpec::admit_authored(&input.to_string())
        .unwrap()
        .fallback_text
        .unwrap();
    assert!(fallback.len() <= 1_024);
    assert_eq!(fallback.matches(" → ").count(), 5);
    assert!(fallback.ends_with("); 19 more"), "{fallback}");
}
