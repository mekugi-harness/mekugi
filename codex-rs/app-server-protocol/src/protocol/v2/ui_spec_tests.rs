use super::UiResponseElement;
use super::UiSpec;
use crate::ThreadChangeFileDiff;
use serde_json::json;

#[test]
fn retained_ui_keeps_extensions_but_rejects_malformed_core_elements() {
    let mut spec = json!({
        "version": 1, "root": "view", "fallbackText": "Safe fallback",
        "elements": {"view": {"type": "Text", "props": {"body": "Captured"}}}
    });
    let parsed = UiSpec::from_retained(spec.clone()).expect("known literal content");
    assert!(matches!(
        parsed.elements["view"],
        UiResponseElement::Core(_)
    ));
    spec["elements"]["view"]["props"]["body"] = json!(17);
    assert!(UiSpec::from_retained(spec.clone()).is_none());
    spec["version"] = json!(2);
    spec["elements"]["view"]["type"] = json!("FutureContent");
    let parsed = UiSpec::from_retained(spec).expect("retained extension");
    assert_eq!(parsed.version, 2);
    assert_eq!(parsed.fallback_text.as_deref(), Some("Safe fallback"));
    assert!(matches!(
        parsed.elements["view"],
        UiResponseElement::Extension(_)
    ));
}

#[test]
fn wire_capture_schema_stays_small_without_losing_the_canonical_catalog() {
    let wire = serde_json::to_value(schemars::schema_for!(ThreadChangeFileDiff)).unwrap();
    let catalog = serde_json::to_value(schemars::schema_for!(UiSpec)).unwrap();
    assert!(
        wire.pointer("/properties/uiSpec/anyOf/0/properties/elements")
            .is_some()
    );
    assert!(wire.pointer("/definitions/UiElement").is_none());
    assert!(catalog.pointer("/definitions/UiElement/oneOf").is_some());
}
