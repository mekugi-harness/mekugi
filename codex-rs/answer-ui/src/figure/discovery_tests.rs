use super::*;
use crate::figure::*;
use pretty_assertions::assert_eq;

#[test]
fn discovery_and_receipts_fit_reference_budgets() {
    let bpe = tiktoken_rs::o200k_base().expect("pinned vocabulary");
    let tokens = |s: &str| bpe.encode_ordinary(s).len();
    fn guidance(fixture: &str) -> &str {
        fixture
            .lines()
            .find_map(|s| s.find("- `ui` tagged template").map(|i| &s[i..]))
            .expect("UI guidance")
    }
    let cold = guidance(include_str!(
        "../../../code-mode-protocol/src/description.rs"
    ));
    assert_eq!(
        cold,
        guidance(include_str!(
            "../../../core/tests/snapshots/first_request_guidance__first_request_guidance.snap"
        ))
    );
    assert!(tokens(cold) <= 47);
    for prompt in [
        include_str!("../../../models-manager/prompt.md"),
        include_str!("../../../models-manager/prompt_stripped.md"),
        include_str!(
            "../../../core/tests/snapshots/first_request_guidance__first_request_guidance.snap"
        ),
    ] {
        let (_, fence) = prompt
            .split_once("```mekugi-ui\n")
            .expect("inline UI example");
        let (body, _) = fence.split_once("\n```").expect("closed fence");
        crate::compile_ui(body).expect("working first-request example");
    }
    let index = figure_help(None);
    assert!(tokens(&index) <= 350);
    let body = index
        .lines()
        .skip(1)
        .take_while(|line| !line.starts_with("In exec"))
        .collect::<Vec<_>>()
        .join("\n");
    let frozen = crate::compile_ui(&body).expect("UI help example");
    assert_eq!(format_figure_receipt(&frozen), "[figure: ui]");
    assert_eq!(tokens(&format_figure_receipt(&frozen)), 5);
    assert_eq!(figure_help(Some("unknown")), UNKNOWN);
    let mut total_tokens = tokens(&index);
    for topic in index.split_once("topics: ").unwrap().1.split_whitespace() {
        let help = page(topic).expect("documented UI component");
        assert!(tokens(help) <= 250, "{topic}");
        total_tokens += tokens(help);
        let source = help
            .lines()
            .skip_while(|line| !line.starts_with('<') && !line.starts_with("const "))
            .collect::<Vec<_>>()
            .join("\n");
        let frozen = crate::compile_ui(&source).unwrap_or_else(|err| panic!("{topic}: {err}"));
        assert_eq!(format_figure_receipt(&frozen), "[figure: ui]");
    }
    assert!(total_tokens <= 1952, "{total_tokens} tokens");
    let max = u64::MAX;
    assert!(
        tokens(&format!(
            "[figures omitted: {max}, receipts omitted: {max}]"
        )) <= 32
    );
    let bad = serde_json::json!({"type":"diagram","title":"CI","nodes":[{"id":"a","label":"A"}],"edges":vec![serde_json::json!({"from":"a","to":"missing"});48]});
    for error in [
        INVALID.to_owned(),
        validate_figure_json(&bad.to_string()).unwrap_err(),
        validate_figure_json(&"x".repeat(65537)).unwrap_err(),
        "figure.blocks[11].items[255].scores[255] must be an integer from 0 to 5".to_owned(),
    ] {
        assert!(tokens(&error) <= 80);
    }
}
