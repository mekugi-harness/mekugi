use super::Family;
use super::INVALID;
use super::common::Counts;
use super::common::Link;
use super::common::check_text;
use super::status::StatusItem;
use serde_json::Value;
use serde_json::json;

pub(super) const FAMILY: Family = Family {
    types: &["pr"],
    pages: &[(
        "pr",
        r#"pr Frozen pull request snapshot
Required title, repo (owner/repository), number (positive integer), url (HTTPS), state draft|open|merged|closed
Optional author, head, base, commit (7-64 hex), observedAt (Unix seconds), changes {files,additions,deletions,commits?}, checks ({label,state,detail?}, see status help for states, omit if unknown, [] if none), review approved|changes_requested|required|pending|unknown, unresolved, links ({label,url} HTTPS), sources, note, version
Limits repo 200, author 100, branches 255 characters, 64 checks, 4 links, nonnegative safe integer counts
figure({"type":"pr","title":"Fix retry","repo":"org/app","number":42,"url":"https://github.com/org/app/pull/42","state":"open"})"#,
    )],
    normalize: Some(normalize),
};

fn count(value: &Value) -> bool {
    matches!(value.as_u64(), Some(0..=9_007_199_254_740_991))
}

fn normalize(mut data: Value) -> Result<Value, String> {
    let repo = data["repo"].as_str().ok_or(INVALID)?;
    check_text("repo", repo, 200, true)?;
    if !repo
        .split_once('/')
        .is_some_and(|(owner, name)| !owner.is_empty() && !name.is_empty() && !name.contains('/'))
        || repo.contains(['\\', '?', '#'])
        || repo.contains(char::is_whitespace)
        || repo.contains(char::is_control)
    {
        return Err("figure.repo must be owner/repository".into());
    }
    if !data["title"].is_string()
        || !matches!(
            data["state"].as_str(),
            Some("draft" | "open" | "merged" | "closed")
        )
    {
        return Err(INVALID.into());
    }
    if !count(&data["number"]) || data["number"] == 0 {
        return Err("figure.number must be a positive safe integer".into());
    }
    let primary = Link {
        label: "PR".into(),
        url: data["url"].as_str().ok_or(INVALID)?.into(),
    };
    data["url"] = primary.canonical()?.url.into();
    for (key, value) in data.as_object_mut().ok_or(INVALID)? {
        match key.as_str() {
            "version" | "type" | "title" | "repo" | "number" | "url" | "state" => {}
            "author" | "head" | "base" => check_text(
                key,
                value.as_str().ok_or(INVALID)?,
                if key == "author" { 100 } else { 255 },
                true,
            )?,
            "commit" => {
                let sha = value.as_str().ok_or(INVALID)?;
                if !(7..=64).contains(&sha.len()) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("figure.commit must be 7-64 hexadecimal characters".into());
                }
                *value = sha.to_ascii_lowercase().into();
            }
            "observedAt" | "unresolved" if count(value) => {}
            "review"
                if matches!(
                    value.as_str(),
                    Some("approved" | "changes_requested" | "required" | "pending" | "unknown")
                ) => {}
            "note" if value.is_string() => {}
            "changes" => {
                let fields = value.as_object().ok_or(INVALID)?;
                if !["files", "additions", "deletions"]
                    .iter()
                    .all(|k| fields.contains_key(*k))
                    || fields.iter().any(|(k, v)| {
                        !matches!(k.as_str(), "files" | "additions" | "deletions" | "commits")
                            || !count(v)
                    })
                {
                    return Err("figure.changes requires files, additions, deletions and optional commits as nonnegative safe integers".into());
                }
            }
            "links" => {
                let links = value.as_array_mut().ok_or(INVALID)?;
                if links.len() > 4 {
                    return Err("figure.links exceeds 4 links".into());
                }
                for entry in links {
                    let link: Link = serde_json::from_value(entry.take()).map_err(|_| INVALID)?;
                    *entry = json!(link.canonical()?);
                }
            }
            "checks" => {}
            _ => return Err(INVALID.into()),
        }
    }
    if let Some(checks) = data.get("checks") {
        let rows = checks.as_array().ok_or(INVALID)?;
        if rows.len() > 64 {
            return Err("figure.checks exceeds 64 checks".into());
        }
        let mut counts = Vec::with_capacity(rows.len());
        for row in rows {
            check_text(
                "label",
                row["label"].as_str().ok_or(INVALID)?,
                super::common::MAX_LABEL_CHARS,
                true,
            )?;
            let item: StatusItem = serde::Deserialize::deserialize(row).map_err(|_| INVALID)?;
            counts.push(item.state);
        }
        data["checkCounts"] = json!(counts.into_iter().collect::<Counts>());
    }
    Ok(data)
}

#[cfg(test)]
#[path = "pr_tests.rs"]
mod tests;
