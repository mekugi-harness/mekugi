//! Capture-time presentation only. Both inputs are retained endpoints, not
//! filenames to read back after a later edit.
use std::path::Path;

use codex_change_history::task_ledger::{self, Status, Task};
use serde_json::{Map, Value, json};

pub(crate) fn project(path: &Path, after: Option<&[u8]>, previous: Option<&[u8]>) -> Value {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let Some(bytes) = after else {
        return json!({
            "version": 1, "root": "removed",
            "fallbackText": format!("Task file removed: {name}"),
            "elements": {"removed": {"type":"Card","props":{"title":"Task file removed","subtitle":name}}}
        });
    };
    let mut elements = Map::new();
    let (root, fallback) = match task_ledger::parse(bytes) {
        Ok(task) => {
            let title = task.title.clone();
            checklist(&mut elements, task);
            ("task", title)
        }
        Err(error) => {
            elements.insert(
                "warning".into(),
                json!({
                    "type":"Callout","props":{"tone":"warn","title":name,"body":error}
                }),
            );
            let root = if let Some(mut task) = previous.and_then(|old| task_ledger::parse(old).ok())
            {
                task.title = format!("Previous · {}", task.title);
                checklist(&mut elements, task);
                elements.insert(
                    "history".into(),
                    json!({
                        "type":"Stack","props":{"gap":3},"children":["warning","task"]
                    }),
                );
                "history"
            } else {
                "warning"
            };
            (root, format!("{name}: {error}"))
        }
    };
    json!({"version":1,"root":root,"elements":elements,"fallbackText":fallback})
}

fn checklist(elements: &mut Map<String, Value>, task: Task) {
    let total = task.lines.len();
    let done = task
        .lines
        .iter()
        .filter(|line| line.status == Status::Done)
        .count();
    let mut children = Vec::with_capacity(total);
    for (offset, line) in task.lines.into_iter().enumerate() {
        let index = offset + 1;
        let key = index.to_string();
        elements.insert(
            key.clone(),
            json!({
                "type":"CheckItem","props":{
                    "id":line.id,"index":index,"label":line.outcome,"status":line.status.as_str()
                }
            }),
        );
        children.push(key);
    }
    elements.insert(
        "lines".into(),
        json!({"type":"Checklist","props":{},"children":children}),
    );
    elements.insert(
        "task".into(),
        json!({
            "type":"Card","props":{
                "title":task.title,"status":task.status.as_str(),"subtitle":task.note,
                "badge":format!("{done} of {total}")
            },"children":["lines"]
        }),
    );
}

#[cfg(test)]
#[path = "task_ledger_ui_tests.rs"]
mod tests;
