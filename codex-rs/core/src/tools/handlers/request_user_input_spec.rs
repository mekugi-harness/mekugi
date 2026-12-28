use codex_tools::JsonSchema;
use std::collections::BTreeMap;

pub(crate) fn question_parameters() -> JsonSchema {
    let mut preview_figure = JsonSchema::object(BTreeMap::new(), None, Some(true.into()));
    preview_figure.description = Some(
        "Leaf figure instead of preview. Call text(figure.help()) first. Use the same example per option."
            .into(),
    );

    let option = JsonSchema::object(
        BTreeMap::from([
            (
                "label".into(),
                JsonSchema::string(Some("Short user-facing label.".into())),
            ),
            (
                "description".into(),
                JsonSchema::string(Some("Impact or tradeoff of this choice.".into())),
            ),
            (
                "preview".into(),
                JsonSchema::string(Some(
                    "Picker text or Markdown. Show the same example per option.".into(),
                )),
            ),
            ("preview_figure".into(), preview_figure),
            (
                "recommended".into(),
                JsonSchema::boolean(Some(
                    "At most one per question. Preselects in place for user confirmation.".into(),
                )),
            ),
        ]),
        Some(vec!["label".into()]),
        Some(false.into()),
    );
    let mut options = JsonSchema::array(
        option,
        Some("Omit for free text. The picker adds Other.".into()),
    );
    options.min_items = Some(1);
    let question = JsonSchema::object(
        BTreeMap::from([
            (
                "question".into(),
                JsonSchema::string(Some("Complete question shown to the user.".into())),
            ),
            (
                "header".into(),
                JsonSchema::string(Some("Optional short UI heading.".into())),
            ),
            ("options".into(), options),
        ]),
        Some(vec!["question".into()]),
        Some(false.into()),
    );
    let mut questions = JsonSchema::array(
        question,
        Some("Returns one session-unique ID per question.".into()),
    );
    questions.min_items = Some(1);
    JsonSchema::object(
        BTreeMap::from([("questions".into(), questions)]),
        Some(vec!["questions".into()]),
        Some(false.into()),
    )
}

#[cfg(test)]
#[path = "request_user_input_spec_tests.rs"]
mod tests;
