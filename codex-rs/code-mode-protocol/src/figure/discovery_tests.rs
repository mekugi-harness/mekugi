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
            .find(|s| s.starts_with("- `figure(spec)`"))
            .expect("figure guidance")
    }
    let cold = guidance(include_str!("../description.rs"));
    assert_eq!(
        cold,
        guidance(include_str!(
            "../../../core/tests/snapshots/first_request_guidance__first_request_guidance.snap"
        ))
    );
    assert_eq!(
        cold,
        r#"- `figure(spec)`: diagrams, charts, timelines, tables, cards, status, PRs, reports. Prefer over Mermaid/ASCII/Markdown for visuals, comparisons, plans; call `text(figure.help())` first."#
    );
    assert_eq!(tokens(cold), 47);
    let index = figure_help(None);
    assert_eq!(
        index,
        r#"table     Rows and typed cells
bar       Ranked, grouped or signed values
trend     Multi-series lines
diagram   Directed acyclic workflows
cards     Products and comparisons
metrics   Headline values, changes and meters
ratings   Scores and tradeoff comparisons
status    Checks and confirmations
steps     Ordered explanations and commands
timeline  Intervals and milestones
pr        Pull request snapshot
report    Figures and text, no nesting
shared    Units, states, links and sources
text(figure.help("pr")) for fields and an example."#
    );
    assert_eq!(tokens(&index), 111);
    assert_eq!(figure_help(Some("unknown")), UNKNOWN);
    for line in INDEX.lines() {
        let kind = line.split_whitespace().next().unwrap();
        if kind != "shared" {
            assert_eq!(tokens(&receipt(kind)), 5);
        }
        assert!(page(kind).is_some(), "{kind}");
        let help = figure_help(Some(kind));
        assert!(tokens(&help) <= if kind == "shared" { 250 } else { 350 });
        let lines = help.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 5);
        for (line, prefix) in lines
            .iter()
            .zip([kind, "Required ", "Optional ", "Limits "])
        {
            assert!(line.starts_with(prefix));
        }
        let example = lines[4]
            .strip_prefix("figure(")
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        let frozen = validate_figure_json(example).expect("help example");
        if kind != "shared" {
            assert_eq!(format_figure_receipt(&frozen), receipt(kind));
        }
    }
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
