use super::Family;
use super::INVALID;
use super::cards;
use serde_json::Value;

pub(super) const FAMILY: Family = Family {
    types: &["report"],
    pages: &[(
        "report",
        r#"report Combine figures and plain text
Required title, blocks of {type:"heading"|"text",text} or complete figures with their own titles
Optional note, unit, sources, version
Limits 1-12 blocks, up to 8 figures, no reports or version fields inside, 2000 characters per text block
figure({"type":"report","title":"Build","blocks":[{"type":"text","text":"Linux passed."},{"type":"metrics","title":"Duration","items":[{"label":"Linux","value":8,"unit":"s"}]}]})"#,
    )],
    normalize: Some(normalize),
};

// validate_tree has already bounded the block list and rejected nested reports
// and explicit versions. Keep the inherited version off the wire.
fn normalize(mut data: Value) -> Result<Value, String> {
    if !data["title"].is_string()
        || ["unit", "note"]
            .iter()
            .any(|key| data.get(key).is_some_and(|v| !v.is_string()))
        || data.as_object().ok_or(INVALID)?.keys().any(|key| {
            !matches!(
                key.as_str(),
                "type" | "version" | "title" | "unit" | "note" | "blocks"
            )
        })
    {
        return Err(INVALID.into());
    }
    let blocks = data["blocks"]
        .as_array_mut()
        .filter(|v| !v.is_empty())
        .ok_or(INVALID)?;
    let mut budget = cards::ThumbnailBudget::default();
    for block in blocks {
        let kind = block["type"].as_str().ok_or(INVALID)?;
        if matches!(kind, "text" | "heading") {
            if block.as_object().ok_or(INVALID)?.len() != 2
                || block["text"].as_str().is_none_or(|s| s.trim().is_empty())
            {
                return Err(INVALID.into());
            }
        } else {
            *block = if kind == "cards" {
                super::normalize_v2(block.take(), |data| {
                    cards::normalize_with_budget(data, &mut budget)
                })?
            } else {
                let normalize = super::family(kind)
                    .and_then(|owner| owner.normalize)
                    .ok_or(INVALID)?;
                super::normalize_v2(block.take(), normalize)?
            };
            block.as_object_mut().ok_or(INVALID)?.remove("version");
        }
    }
    Ok(data)
}

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
