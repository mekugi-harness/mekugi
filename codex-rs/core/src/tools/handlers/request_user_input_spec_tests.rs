use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

#[test]
fn request_user_input_tool_includes_shared_questions_schema() {
    let schema = serde_json::to_value(question_parameters()).unwrap();
    let question = &schema["properties"]["questions"]["items"];
    assert_eq!(question["required"], json!(["question"]));
    assert_eq!(question["properties"].get("id"), None);
    assert_eq!(question["properties"]["body_ui"]["type"], "string");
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
        question["properties"]["options"]["items"]["properties"]["preview_ui"]["type"],
        "string"
    );
}
