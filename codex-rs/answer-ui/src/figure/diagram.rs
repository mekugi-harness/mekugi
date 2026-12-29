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
        r#"Diagram: directed workflow or architecture graph
Node(id,label,detail?,role?,tone?) and Edge(from,to,label?,style?). Bind arrays with nodes and edges.
direction: auto/down/right. Roles: normal/decision/outcome. Tones: neutral/accent/positive/warning/negative. Styles: solid/dashed.
Up to 24 unique nodes and 48 edges. Cycles and feedback edges are supported; self-loops are not.
<Diagram title="Release"><Node id="test" label="Passed?" role="decision"/><Node id="go" label="Ship" tone="positive"/><Edge from="test" to="go" label="Yes"/></Diagram>"#,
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
