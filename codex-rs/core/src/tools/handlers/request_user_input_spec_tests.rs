use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;
use test_case::test_case;

#[test]
fn request_user_input_tool_includes_shared_questions_schema() {
    let schema = serde_json::to_value(question_parameters()).unwrap();
    let question = &schema["properties"]["questions"]["items"];
    assert_eq!(question["required"], json!(["question"]));
    assert_eq!(question["properties"].get("id"), None);
    assert_eq!(
        question["properties"]["options"]["items"]["required"],
        json!(["label"])
    );
    assert_eq!(
        question["properties"]["options"]["items"]["properties"]["recommended"]["type"],
        "boolean"
    );
    assert_eq!(
        question["properties"]["options"]["items"]["properties"]["preview"]["type"],
        "string"
    );
    assert_eq!(
        question["properties"]["options"]["items"]["properties"]["preview_figure"]["type"],
        "object"
    );
    let preview_description =
        question["properties"]["options"]["items"]["properties"]["preview"]["description"]
            .as_str()
            .expect("preview description");
    assert!(preview_description.contains("picker"));
    assert!(preview_description.contains("appearance or interaction choices"));
    assert!(preview_description.contains("same concrete example under each option"));
}

#[test_case(json!({"questions": []}), "questions must not be empty"; "empty")]
#[test_case(json!({"questions": [{"question":" "}]}), "questions must contain non-empty question text"; "blank")]
#[test_case(json!({"questions": [{"question":"Which?", "options":[]}]}), "options must contain at least one non-empty label"; "empty options")]
#[test_case(json!({"questions": [{"question":"Which?", "options":[{"label":" "}]}]}), "options must contain at least one non-empty label"; "blank label")]
#[test_case(json!({"questions": [{"question":"Which?", "options":[{"label":"A","recommended":true},{"label":"B","recommended":true}]}]}), "at most one option may be recommended per question"; "two recommendations")]
fn normalize_request_user_input_rejects_invalid(value: serde_json::Value, expected: &str) {
    let args = serde_json::from_value(value).unwrap();
    assert_eq!(
        normalize_request_user_input_tool_args(args).unwrap_err(),
        expected
    );
}

#[test]
fn normalize_request_user_input_accepts_text_and_leaf_figure_previews() {
    let value = json!({"questions":[
        {"question":"Describe it"},
        {"question":"Which?", "options":[
            {"label":"A", "preview_figure":{"type":"bar","title":"Latency","unit":"ms","items":[{"label":"Now","value":12}]}},
            {"label":"B","recommended":true,"preview":"diff"}
        ]}
    ]});
    let args: RequestUserInputToolArgs = serde_json::from_value(value).unwrap();
    let normalized = normalize_request_user_input_tool_args(args).unwrap();
    let options = normalized.questions[1].options.as_ref().unwrap();
    assert_eq!(options[0].label, "A");
    match &options[0].preview {
        Some(QuestionOptionPreview::Figure { figure }) => {
            let parsed: Value = serde_json::from_str(figure).unwrap();
            assert_eq!(parsed["type"], "bar");
            assert_eq!(parsed["title"], "Latency");
        }
        other => panic!("expected figure preview, got {other:?}"),
    }
    assert_eq!(options[1].label, "B");
    assert!(options[1].recommended);
    assert_eq!(
        options[1].preview,
        Some(QuestionOptionPreview::Text {
            text: "diff".into()
        })
    );
}

#[test]
fn normalize_request_user_input_rejects_invalid_and_oversized_preview_figures() {
    let both: RequestUserInputToolArgs = serde_json::from_value(json!({
        "questions": [{"question":"Which?", "options":[{"label":"A","preview":"text","preview_figure":{"type":"bar","title":"T","items":[{"label":"x","value":1}]}}]}]
    })).unwrap();
    assert!(
        normalize_request_user_input_tool_args(both)
            .unwrap_err()
            .contains("mutually exclusive")
    );

    let report: RequestUserInputToolArgs = serde_json::from_value(json!({
        "questions": [{"question":"Which?", "options":[{"label":"A","preview_figure":{"type":"report","title":"T","blocks":[{"type":"text","text":"hi"}]}}]}]
    })).unwrap();
    assert!(
        normalize_request_user_input_tool_args(report)
            .unwrap_err()
            .contains("report")
    );

    let invalid: RequestUserInputToolArgs = serde_json::from_value(json!({
        "questions": [{"question":"Which?", "options":[{"label":"A","preview_figure":{"type":"unknown","title":"Bad"}}]}]
    })).unwrap();
    assert!(
        normalize_request_user_input_tool_args(invalid)
            .unwrap_err()
            .contains("figure.help()")
    );

    let big_note = "x".repeat(MAX_PREVIEW_FIGURE_BYTES);
    let oversized: RequestUserInputToolArgs = serde_json::from_value(json!({
        "questions": [{"question":"Which?", "options":[{"label":"A","preview_figure":{"type":"bar","title":"T","note":big_note,"items":[{"label":"a","value":1}]}}]}]
    })).unwrap();
    assert!(
        normalize_request_user_input_tool_args(oversized)
            .unwrap_err()
            .contains("16384 bytes")
    );

    let mut rows = Vec::new();
    for i in 0..80 {
        rows.push(json!([format!("row-{i:03}"), "a".repeat(160)]));
    }
    let medium_fig = json!({"type":"table","title":"Big","columns":["K","V"],"rows":rows});
    let medium_len = serde_json::to_string(&medium_fig).unwrap().len();
    assert!(
        medium_len < MAX_PREVIEW_FIGURE_BYTES && medium_len * 5 > MAX_TOTAL_PREVIEW_FIGURE_BYTES
    );
    let total_oversized: RequestUserInputToolArgs = serde_json::from_value(json!({
        "questions": [{"question":"Which?", "options":[
            {"label":"1","preview_figure":medium_fig},
            {"label":"2","preview_figure":medium_fig},
            {"label":"3","preview_figure":medium_fig},
            {"label":"4","preview_figure":medium_fig},
            {"label":"5","preview_figure":medium_fig}
        ]}]
    }))
    .unwrap();
    assert!(
        normalize_request_user_input_tool_args(total_oversized)
            .unwrap_err()
            .contains("65536 bytes")
    );
}

#[test]
fn request_user_input_rejects_authored_ids_and_host_only_fields() {
    for field in ["id", "isSecret", "isOther"] {
        let mut question = json!({"question":"Which?"});
        question[field] = if field == "id" {
            json!("authored")
        } else {
            json!(true)
        };
        assert!(
            serde_json::from_value::<RequestUserInputToolArgs>(json!({"questions":[question]}))
                .is_err()
        );
    }
}

#[test]
fn request_user_input_detailed_error_distinguishes_preview_figure_rejections() {
    let bad_figure: RequestUserInputToolArgs = serde_json::from_value(json!({
        "questions": [{
            "question": "Which?",
            "options": [{"label": "A", "preview_figure": {"type": "nope"}}]
        }]
    }))
    .unwrap();
    let err = normalize_request_user_input_tool_args_detailed(bad_figure).unwrap_err();
    assert!(err.is_preview_figure());

    let bad_question: RequestUserInputToolArgs = serde_json::from_value(json!({
        "questions": [{"question": "   "}]
    }))
    .unwrap();
    let err = normalize_request_user_input_tool_args_detailed(bad_question).unwrap_err();
    assert!(!err.is_preview_figure());
}
