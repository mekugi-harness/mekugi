use super::*;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use test_case::test_case;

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
fn normalize_request_user_input_accepts_text_and_ui_previews() {
    let value = json!({"questions":[
        {"question":"Describe it","body_ui":"<Row><Badge>marker</Badge></Row>"},
        {"question":"Which?", "options":[
            {"label":"A", "preview_ui":"<Metric label=\"Latency\" value={12} unit=\"ms\"/>"},
            {"label":"B","recommended":true,"preview":"diff"}
        ]}
    ]});
    let args: RequestUserInputToolArgs = serde_json::from_value(value).unwrap();
    let normalized = normalize_request_user_input_tool_args(args).unwrap();
    assert_eq!(
        normalized.invocations,
        [
            ("ui.Metric".into(), 1),
            ("ui.Row".into(), 1),
            ("ui.Badge".into(), 1)
        ]
        .into()
    );
    let options = normalized.questions[1].options.as_ref().unwrap();
    assert_eq!(options[0].label, "A");
    match &options[0].preview {
        Some(QuestionOptionPreview::Figure { figure }) => {
            let parsed: Value = serde_json::from_str(figure).unwrap();
            assert_eq!(parsed["type"], "ui");
            assert_eq!(
                parsed["nodes"][0],
                json!({
                    "kind": "Metric", "props": {"label": "Latency", "value": 12, "unit": "ms"}
                })
            );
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
fn normalize_request_user_input_rejects_invalid_and_oversized_ui_previews() {
    let reject = |options: Value| {
        let args = serde_json::from_value(json!({
            "questions": [{"question": "Which?", "options": options}]
        }))
        .unwrap();
        normalize_request_user_input_tool_args(args).unwrap_err()
    };
    assert!(
        reject(json!([{"label":"A","preview":"text","preview_ui":"<Text>A</Text>"}]))
            .contains("mutually exclusive")
    );
    assert!(reject(json!([{"label":"A","preview_ui":"<script/>"}])).starts_with("preview_ui:"));
    let source = format!("<Text>{}</Text>", "x".repeat(MAX_PREVIEW_UI_BYTES));
    assert!(reject(json!([{"label":"A","preview_ui":source}])).contains("16384 bytes"));

    // Backticks expand to \u0060 in the one-line frozen representation.
    let rows = json!(vec![json!({"name":"`".repeat(80)}); 40]);
    let expanded = format!("<Table data={{{rows}}}/>");
    assert!(expanded.len() < MAX_PREVIEW_UI_BYTES);
    assert!(reject(json!([{"label":"A","preview_ui":expanded}])).contains("16384 bytes"));

    let rows = json!(vec![json!({"name":"Build","result":"x".repeat(150)}); 80]);
    let table = format!("<Table data={{{rows}}}/>");
    let options = (1..=5)
        .map(|label| json!({"label": label.to_string(), "preview_ui":table}))
        .collect::<Vec<_>>();
    assert!(reject(Value::Array(options)).contains("65536 bytes"));
}

#[test]
fn question_bodies_are_strict_bounded_and_separate_from_previews() {
    for source in [
        "<Stack><Text>Incomplete".to_string(),
        "<Text>{fetch(url)}</Text>".to_string(),
        format!("<Text>{}</Text>", "x".repeat(64 * 1024)),
    ] {
        let args = serde_json::from_value(json!({
            "questions": [{"question": "Which?", "body_ui": source}]
        }))
        .unwrap();
        let err = normalize_request_user_input_tool_args_detailed(args).unwrap_err();
        assert!(!err.is_preview_figure());
        assert!(err.into_message().starts_with("body_ui:"));
    }
    let mut questions = vec![json!({"question": "Which?", "body_ui": "<Badge>Test</Badge>"}); 8];
    questions.push(json!({"question": "Anything else?"}));
    let args = serde_json::from_value(json!({"questions": questions})).unwrap();
    let normalized = normalize_request_user_input_tool_args(args).unwrap();
    assert_eq!(normalized.questions[8].question, "Anything else?");
    questions[8]["body_ui"] = json!("<Text>Ninth</Text>");
    let args = serde_json::from_value(json!({"questions": questions})).unwrap();
    assert_eq!(
        normalize_request_user_input_tool_args(args).unwrap_err(),
        "at most 8 body_ui blocks per call"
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
            "options": [{"label": "A", "preview_ui": "<Unknown/>"}]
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
