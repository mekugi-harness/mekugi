//! Render an immutable Main task-file endpoint using the shipped UI catalog.
use codex_app_server_protocol::{
    UiCalloutProps, UiCalloutTone, UiCardProps, UiCheckItemProps, UiChecklistProps, UiElement,
    UiResponseElement, UiSpec, UiStackProps, UiStatus,
};
use codex_change_history::task_ledger::{Status, Task};
use std::collections::BTreeMap;

pub(super) fn project(
    name: &str,
    current: Result<Option<Task>, String>,
    previous: impl FnOnce() -> Result<Option<Task>, String>,
) -> UiSpec {
    let mut elements = BTreeMap::new();
    let (root, fallback_text) = match current {
        Ok(Some(task)) => {
            let title = task.title.clone();
            checklist(&mut elements, task);
            ("task", title)
        }
        Ok(None) => {
            elements.insert(
                "removed".to_owned(),
                UiResponseElement::Core(UiElement::Card {
                    props: UiCardProps {
                        title: "Task file removed".to_owned(),
                        subtitle: Some(name.to_owned()),
                        status: None,
                        tone: None,
                        badge: None,
                    },
                    children: None,
                }),
            );
            ("removed", format!("Task file removed: {name}"))
        }
        Err(mut error) => {
            let previous = match previous() {
                Ok(previous) => previous,
                Err(cause) => {
                    error.push_str(&format!(" Previous retained state unavailable: {cause}"));
                    None
                }
            };
            let fallback = format!("{name}: {error}");
            elements.insert(
                "warning".to_owned(),
                UiResponseElement::Core(UiElement::Callout {
                    props: UiCalloutProps {
                        tone: UiCalloutTone::Warn,
                        title: Some(name.to_owned()),
                        body: error,
                    },
                    children: None,
                }),
            );
            match previous {
                Some(mut task) => {
                    task.title = format!("Previous: {}", task.title);
                    checklist(&mut elements, task);
                    elements.insert(
                        "history".to_owned(),
                        UiResponseElement::Core(UiElement::Stack {
                            props: UiStackProps {
                                direction: None,
                                gap: Some(3),
                            },
                            children: Some(vec!["warning".to_owned(), "task".to_owned()]),
                        }),
                    );
                    ("history", fallback)
                }
                None => ("warning", fallback),
            }
        }
    };
    UiSpec {
        version: 1,
        root: root.to_owned(),
        elements,
        state: None,
        fallback_text: Some(fallback_text),
    }
}

fn checklist(elements: &mut BTreeMap<String, UiResponseElement>, task: Task) {
    let done = task
        .lines
        .iter()
        .filter(|line| line.status == Status::Done)
        .count();
    let total = task.lines.len();
    let mut children = Vec::with_capacity(total);
    for (offset, line) in task.lines.into_iter().enumerate() {
        let index = offset + 1;
        let key = format!("line-{index}");
        children.push(key.clone());
        elements.insert(
            key,
            UiResponseElement::Core(UiElement::CheckItem {
                props: UiCheckItemProps {
                    id: Some(line.id),
                    index: u32::try_from(index).ok(),
                    label: line.outcome,
                    status: status(line.status),
                    detail: line.evidence.or(Some(line.source)),
                },
                children: None,
            }),
        );
    }
    elements.insert(
        "lines".to_owned(),
        UiResponseElement::Core(UiElement::Checklist {
            props: UiChecklistProps {},
            children: Some(children),
        }),
    );
    elements.insert(
        "task".to_owned(),
        UiResponseElement::Core(UiElement::Card {
            props: UiCardProps {
                title: task.title,
                subtitle: Some(task.note),
                status: Some(status(task.status)),
                tone: None,
                badge: Some(format!("{done}/{total}")),
            },
            children: Some(vec!["lines".to_owned()]),
        }),
    );
}

const fn status(value: Status) -> UiStatus {
    match value {
        Status::Pending => UiStatus::Pending,
        Status::Active => UiStatus::Active,
        Status::Blocked => UiStatus::Blocked,
        Status::Done => UiStatus::Done,
    }
}
