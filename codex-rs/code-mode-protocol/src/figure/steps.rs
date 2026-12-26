use super::Family;
use super::INVALID;
use super::common;
use serde_json::Value;

pub(super) const FAMILY: Family = Family {
    types: &["steps"],
    pages: &[(
        "steps",
        r#"steps Explain a sequence or command correction
Required title, items of {title, text or code or both}. Titles are auto-numbered; omit number prefixes.
Optional unit, note, sources, version, item diagnostic and tone (neutral, info, success, warning, error)
Limits 1-16 items, text 2000 characters, code 2048, diagnostic 500
figure({"type":"steps","title":"Run tests","items":[{"title":"Select package","code":"go test ./api"},{"title":"Check races","code":"go test -race ./api"}]})"#,
    )],
    normalize: Some(normalize),
};

fn normalize(data: Value) -> Result<Value, String> {
    for (key, value) in data.as_object().ok_or(INVALID)? {
        match key.as_str() {
            "type" | "version" | "items" => (),
            "title" | "unit" | "note" if value.is_string() => (),
            _ => return Err(INVALID.into()),
        }
    }
    if !data["title"].is_string() {
        return Err("figure.title is required".into());
    }
    let items = data["items"]
        .as_array()
        .filter(|a| (1..=16).contains(&a.len()))
        .ok_or("figure.items requires 1-16 steps")?;
    for (i, item) in items.iter().enumerate() {
        let fields = item.as_object().ok_or(INVALID)?;
        if !item["title"].is_string() {
            return Err(format!("figure.items[{i}].title is required"));
        }
        if !fields.contains_key("text") && !fields.contains_key("code") {
            return Err(format!("figure.items[{i}] requires text or code"));
        }
        for (key, value) in fields {
            let s = value.as_str().ok_or(INVALID)?;
            let limit = match key.as_str() {
                "title" => continue,
                "text" => common::MAX_REPORT_TEXT_CHARS,
                "code" => common::MAX_COMMAND_CHARS,
                "diagnostic" => common::MAX_NOTE_CHARS,
                "tone" if matches!(s, "neutral" | "info" | "success" | "warning" | "error") => {
                    continue;
                }
                _ => return Err(INVALID.into()),
            };
            common::check_text(
                &format!("items[{i}].{key}"),
                s,
                limit,
                /*required*/ true,
            )?;
        }
    }
    Ok(data)
}

#[cfg(test)]
#[path = "steps_tests.rs"]
mod tests;
