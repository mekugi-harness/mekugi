use super::family;
const INDEX: &str = r#"table     Rows and typed cells
bar       Ranked, grouped or signed values
trend     Multi-series lines
diagram   Directed acyclic workflows
cards     Products and comparisons
metrics   Headline values, changes and meters
ratings   Scores by criterion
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
        "table" => {
            r#"table Compare rows
Required title, columns (strings), rows of matching width (strings, numbers, booleans or null)
Optional unit, note, sources, version
Limits 1-16 columns, 1-256 rows
figure({"type":"table","title":"Tests","columns":["Suite","Passed"],"rows":[["Unit",12]]})"#
        }
        "bar" => {
            r#"bar Compare values
Required title, items of {label,value} with finite numbers
Optional unit, note, sources, version
Limits 1-64 items
figure({"type":"bar","title":"Build","items":[{"label":"Linux","value":8}],"unit":"s"})"#
        }
        "trend" => {
            r#"trend Compare series over ordered labels
Required title, labels (strings), series of {name,values} with one number per label
Optional unit, note, sources, version
Limits 1-8 series, 1-64 labels
figure({"type":"trend","title":"Latency","labels":["Mon","Tue"],"series":[{"name":"p95","values":[9,7]}]})"#
        }
        "diagram" => {
            r#"diagram Show a directed acyclic workflow
Required title, nodes of {id,label}, edges of {from,to} referencing distinct nodes
Optional unit, note, sources, version, node detail, edge label
Limits 1-24 nodes, 48 edges, unique IDs up to 64 characters
figure({"type":"diagram","title":"CI","nodes":[{"id":"a","label":"Build"},{"id":"b","label":"Test"}],"edges":[{"from":"a","to":"b"}]})"#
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
pub fn figure_help(kind: Option<&str>) -> String {
    if let Some(kind) = kind {
        return page(kind).unwrap_or(UNKNOWN).to_owned();
    }
    let example = if page("pr").is_some() { "pr" } else { "table" };
    let rows = INDEX
        .lines()
        .filter(|line| {
            line.split_whitespace()
                .next()
                .is_some_and(|k| page(k).is_some())
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{rows}\ntext(figure.help(\"{example}\")) for fields and an example.")
}
#[cfg(test)]
#[path = "discovery_tests.rs"]
mod tests;
