use super::Family;
use super::legacy;
use serde_json::Value;

#[cfg(test)]
#[path = "diagram_tests.rs"]
mod tests;

pub(super) const FAMILY: Family = Family {
    types: &["diagram"],
    pages: &[(
        "diagram",
        r#"diagram Show a directed acyclic workflow
Required title, nodes of {id,label}, edges of {from,to}
Optional unit, note, sources, version, direction auto/down/right, node detail, role normal/decision/outcome, tone neutral/accent/positive/warning/negative, edge label, style solid/dashed
Limits 1-24 nodes with unique IDs, 48 edges between distinct nodes; DAG only (no cycles: model retry/fix loops as a branch or re-run node)
figure({"type":"diagram","title":"Release","nodes":[{"id":"test","label":"Passed?","role":"decision"},{"id":"go","label":"Ship","role":"outcome","tone":"positive"}],"edges":[{"from":"test","to":"go","label":"Yes"}]})"#,
    )],
    normalize: Some(normalize),
};

// Strip only validated presentation fields from the strict DAG validator's
// input. Keep their original positions, including repeated parallel edges.
fn normalize(data: Value) -> Result<Value, String> {
    let mut dag = data.clone();
    check_option(&mut dag, "direction", &["auto", "down", "right"])?;
    if let Some(nodes) = dag["nodes"].as_array_mut() {
        for node in nodes {
            check_option(node, "role", &["normal", "decision", "outcome"])?;
            check_option(
                node,
                "tone",
                &["neutral", "accent", "positive", "warning", "negative"],
            )?;
        }
    }
    if let Some(edges) = dag["edges"].as_array_mut() {
        for edge in edges {
            check_option(edge, "style", &["solid", "dashed"])?;
        }
    }
    legacy::normalize(dag)?;
    Ok(data)
}

fn check_option(item: &mut Value, key: &str, choices: &[&str]) -> Result<(), String> {
    if let Some(value) = item.as_object_mut().and_then(|fields| fields.remove(key))
        && !value.as_str().is_some_and(|s| choices.contains(&s))
    {
        return Err(format!(
            "figure.{key} must be one of {}",
            choices.join(", ")
        ));
    }
    Ok(())
}
