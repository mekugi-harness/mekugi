use super::family;
const INDEX: &str = r#"table     Rows and typed cells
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
shared    Units, states, links and sources"#;
const UNKNOWN: &str = "Unknown figure type. Use text(figure.help()).";

pub(super) fn page(kind: &str) -> Option<&'static str> {
    if let Some(owner) = family(kind)
        && owner.normalize.is_some()
        && let Some((_, help)) = owner.pages.iter().find(|(name, _)| *name == kind)
    {
        return Some(help);
    }
    Some(match kind {
        "trend" => {
            r#"trend Compare series over ordered labels
Required title, labels (strings), series of {name,values} with one number per label
Optional unit, note, sources, version
Limits 1-8 series, 1-64 labels
figure({"type":"trend","title":"Latency","labels":["Mon","Tue"],"series":[{"name":"p95","values":[9,7]}]})"#
        }
        "shared" => {
            r#"shared Common figure fields
Required type, title and family fields
Optional unit, note, version (defaults to lowest compatible), sources (v2) of {label,url} with absolute HTTPS URLs without credentials
Limits 64 KiB JSON, depth 8, title 200 characters, unit 32, note 500, 8 sources, label 100, URL 2048
figure({"type":"table","title":"Tests","columns":["Passed"],"rows":[[12]],"sources":[{"label":"CI","url":"https://example.org/ci"}]})"#
        }
        _ => return None,
    })
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FigureHelpKind {
    Index,
    ByType,
    Unknown,
}

pub fn figure_help_lookup(kind: Option<&str>) -> (String, FigureHelpKind) {
    if let Some(kind) = kind {
        return match page(kind) {
            Some(help) => (help.to_owned(), FigureHelpKind::ByType),
            None => (UNKNOWN.to_owned(), FigureHelpKind::Unknown),
        };
    }
    (
        format!("{INDEX}\ntext(figure.help(\"pr\")) for fields and an example."),
        FigureHelpKind::Index,
    )
}

pub fn figure_help(kind: Option<&str>) -> String {
    figure_help_lookup(kind).0
}
#[cfg(test)]
#[path = "discovery_tests.rs"]
mod tests;
