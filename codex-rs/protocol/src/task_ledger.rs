//! Closed, validated native task ledger model and transition logic.

use schemars::JsonSchema;
use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use std::collections::HashSet;
use std::fmt::Write;
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum TaskStatus {
    Pending,
    Active,
    Blocked,
    Completed,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Blocked => "blocked",
            Self::Completed => "completed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum TaskItemStatus {
    Pending,
    Active,
    Done,
    Blocked,
}

impl TaskItemStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Done => "done",
            Self::Blocked => "blocked",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct TaskItem {
    pub id: String,
    pub outcome: String,
    pub source: String,
    pub status: TaskItemStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct TaskLedger {
    pub revision: u64,
    pub title: String,
    pub status: TaskStatus,
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constraints: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_context: Option<String>,
    pub items: Vec<TaskItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum TaskTransitionKind {
    Started,
    Updated,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct TaskStateItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub transition: TaskTransitionKind,
    pub task: TaskLedger,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskStartInput {
    pub title: String,
    pub note: String,
    #[serde(default)]
    pub status: Option<TaskStatus>,
    #[serde(default)]
    pub constraints: Option<Vec<String>>,
    #[serde(default)]
    pub resume_context: Option<String>,
    pub items: Vec<TaskItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskItemPatch {
    pub id: String,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub status: Option<TaskItemStatus>,
    #[serde(default, deserialize_with = "deserialize_nullable_field")]
    pub evidence: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskUpdateInput {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub status: Option<TaskStatus>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable_field")]
    pub constraints: Option<Option<Vec<String>>>,
    #[serde(default, deserialize_with = "deserialize_nullable_field")]
    pub resume_context: Option<Option<String>>,
    #[serde(default)]
    pub items: Option<Vec<TaskItem>>,
    #[serde(default)]
    pub upsert_items: Option<Vec<TaskItemPatch>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskCompleteInput {
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable_field")]
    pub resume_context: Option<Option<String>>,
    #[serde(default)]
    pub upsert_items: Option<Vec<TaskItemPatch>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskCallRequest {
    Get,
    Start {
        input: TaskStartInput,
    },
    Update {
        input: TaskUpdateInput,
    },
    Complete {
        #[serde(default)]
        input: TaskCompleteInput,
    },
}

fn deserialize_nullable_field<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::<T>::deserialize(deserializer)?))
}

fn normalize_non_empty(field: &str, value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{field} must be a non-empty string"));
    }
    Ok(trimmed.to_string())
}

fn normalize_optional_non_empty(
    field: &str,
    value: Option<&str>,
) -> Result<Option<String>, String> {
    value
        .map(|text| normalize_non_empty(field, text))
        .transpose()
}

fn normalize_constraints(constraints: Option<Vec<String>>) -> Result<Option<Vec<String>>, String> {
    let Some(list) = constraints else {
        return Ok(None);
    };
    if list.is_empty() {
        return Ok(None);
    }
    let mut normalized = Vec::with_capacity(list.len());
    for (index, entry) in list.iter().enumerate() {
        normalized.push(normalize_non_empty(
            &format!("constraints[{index}]"),
            entry,
        )?);
    }
    Ok(Some(normalized))
}

fn apply_upsert_items(
    items: &mut Vec<TaskItem>,
    patches: Vec<TaskItemPatch>,
) -> Result<(), String> {
    if patches.is_empty() {
        return Err("upsert_items must not be empty".to_string());
    }
    for patch in patches {
        let id = normalize_non_empty("upsert_items[].id", &patch.id)?;
        if let Some(item) = items.iter_mut().find(|item| item.id == id) {
            if let Some(outcome) = patch.outcome {
                item.outcome = outcome;
            }
            if let Some(source) = patch.source {
                item.source = source;
            }
            if let Some(status) = patch.status {
                item.status = status;
            }
            if let Some(evidence) = patch.evidence {
                item.evidence = evidence;
            }
        } else {
            let outcome = patch
                .outcome
                .ok_or_else(|| format!("new item `{id}` in upsert_items requires `outcome`"))?;
            let source = patch
                .source
                .ok_or_else(|| format!("new item `{id}` in upsert_items requires `source`"))?;
            let status = patch
                .status
                .ok_or_else(|| format!("new item `{id}` in upsert_items requires `status`"))?;
            items.push(TaskItem {
                id,
                outcome,
                source,
                status,
                evidence: patch.evidence.flatten(),
            });
        }
    }
    Ok(())
}

impl TaskLedger {
    /// Whether the task has unfinished work that should block voluntary stops.
    pub fn is_unfinished(&self) -> bool {
        matches!(self.status, TaskStatus::Pending | TaskStatus::Active)
    }

    /// Whether the task should be injected into model context on recovery (`new_context` / resume).
    pub fn is_recoverable(&self) -> bool {
        !matches!(self.status, TaskStatus::Completed)
    }

    /// Validates all structural and lifecycle invariants and returns a normalized copy.
    pub fn validated(mut self) -> Result<Self, String> {
        if self.revision == 0 {
            return Err("task revision must be >= 1".to_string());
        }
        self.title = normalize_non_empty("title", &self.title)?;
        self.note = normalize_non_empty("note", &self.note)?;
        self.constraints = normalize_constraints(self.constraints)?;
        self.resume_context =
            normalize_optional_non_empty("resume_context", self.resume_context.as_deref())?;

        if self.items.is_empty() {
            return Err("items must contain at least one task item".to_string());
        }

        let mut seen_ids = HashSet::with_capacity(self.items.len());
        let mut active_count = 0usize;
        let mut pending_count = 0usize;
        let mut done_count = 0usize;
        let mut blocked_count = 0usize;

        for (index, item) in self.items.iter_mut().enumerate() {
            item.id = normalize_non_empty(&format!("items[{index}].id"), &item.id)?;
            if !seen_ids.insert(item.id.clone()) {
                return Err(format!("duplicate task item id: `{}`", item.id));
            }
            item.outcome =
                normalize_non_empty(&format!("items[{}].outcome", item.id), &item.outcome)?;
            item.source = normalize_non_empty(&format!("items[{}].source", item.id), &item.source)?;
            item.evidence = normalize_optional_non_empty(
                &format!("items[{}].evidence", item.id),
                item.evidence.as_deref(),
            )?;

            match item.status {
                TaskItemStatus::Pending => pending_count += 1,
                TaskItemStatus::Active => active_count += 1,
                TaskItemStatus::Done => {
                    if item.evidence.is_none() {
                        return Err(format!(
                            "items[{}] with status `done` requires non-empty evidence",
                            item.id
                        ));
                    }
                    done_count += 1;
                }
                TaskItemStatus::Blocked => {
                    if item.evidence.is_none() {
                        return Err(format!(
                            "items[{}] with status `blocked` requires non-empty evidence",
                            item.id
                        ));
                    }
                    blocked_count += 1;
                }
            }
        }

        if active_count > 1 {
            return Err(format!(
                "at most one task item may be `active`, found {active_count}"
            ));
        }

        match self.status {
            TaskStatus::Completed => {
                if done_count != self.items.len() {
                    let incomplete: Vec<&str> = self
                        .items
                        .iter()
                        .filter(|item| item.status != TaskItemStatus::Done)
                        .map(|item| item.id.as_str())
                        .collect();
                    return Err(format!(
                        "cannot mark task `completed` while items are not done: {}",
                        incomplete.join(", ")
                    ));
                }
            }
            TaskStatus::Blocked => {
                if active_count > 0 {
                    return Err(
                        "task with status `blocked` cannot have an `active` item".to_string()
                    );
                }
                if blocked_count == 0 {
                    return Err(
                        "task with status `blocked` requires at least one `blocked` item with evidence"
                            .to_string(),
                    );
                }
            }
            TaskStatus::Pending => {
                if active_count > 0 {
                    return Err(
                        "task with status `pending` cannot have an `active` item".to_string()
                    );
                }
                if pending_count == 0 {
                    return Err(
                        "task with status `pending` requires at least one `pending` item"
                            .to_string(),
                    );
                }
            }
            TaskStatus::Active => {
                if active_count == 0 && pending_count == 0 && blocked_count > 0 {
                    return Err(
                        "task with only `blocked` remaining items must use status `blocked`"
                            .to_string(),
                    );
                }
            }
        }

        Ok(self)
    }

    /// Starts a new task, rejecting if an unfinished task is already active/pending.
    pub fn start(current: Option<&Self>, input: TaskStartInput) -> Result<Self, String> {
        if let Some(existing) = current
            && existing.is_unfinished()
        {
            return Err(format!(
                "an unfinished task (`{}`, status: `{}`) is already active; use `task.update(...)` to modify it or `task.complete(...)` to finish it",
                existing.title,
                existing.status.as_str()
            ));
        }
        if input.status == Some(TaskStatus::Completed) {
            return Err(
                "cannot start a task with status `completed`; start as `active`, `pending`, or `blocked`"
                    .to_string(),
            );
        }
        let status = input.status.unwrap_or_else(|| {
            if input
                .items
                .iter()
                .any(|item| item.status == TaskItemStatus::Active)
            {
                TaskStatus::Active
            } else {
                TaskStatus::Pending
            }
        });
        let next_revision = current.map_or(1, |task| task.revision.saturating_add(1));
        Self {
            revision: next_revision,
            title: input.title,
            status,
            note: input.note,
            constraints: input.constraints,
            resume_context: input.resume_context,
            items: input.items,
        }
        .validated()
    }

    /// Applies a validated update to the current task.
    pub fn apply_update(current: Option<&Self>, input: TaskUpdateInput) -> Result<Self, String> {
        let Some(existing) = current else {
            return Err("no task exists; call `task.start(...)` first".to_string());
        };
        if existing.status == TaskStatus::Completed {
            return Err(
                "cannot update a completed task; call `task.start(...)` for a new task".to_string(),
            );
        }
        if input.status == Some(TaskStatus::Completed) {
            return Err("use `task.complete(...)` to mark a task completed".to_string());
        }
        if input.items.is_some() && input.upsert_items.is_some() {
            return Err("cannot pass both `items` and `upsert_items` in one update".to_string());
        }
        if input.title.is_none()
            && input.status.is_none()
            && input.note.is_none()
            && input.constraints.is_none()
            && input.resume_context.is_none()
            && input.items.is_none()
            && input.upsert_items.is_none()
        {
            return Err("task.update requires at least one field to update".to_string());
        }

        let mut next = existing.clone();
        next.revision = existing.revision.saturating_add(1);
        if let Some(title) = input.title {
            next.title = title;
        }
        if let Some(status) = input.status {
            next.status = status;
        }
        if let Some(note) = input.note {
            next.note = note;
        }
        if let Some(constraints) = input.constraints {
            next.constraints = constraints;
        }
        if let Some(resume_context) = input.resume_context {
            next.resume_context = resume_context;
        }
        if let Some(items) = input.items {
            next.items = items;
        } else if let Some(patches) = input.upsert_items {
            apply_upsert_items(&mut next.items, patches)?;
        }

        let mut validated = next.validated()?;
        if validated.has_same_content(existing) {
            validated.revision = existing.revision;
        }
        Ok(validated)
    }

    /// Returns whether two validated task ledgers have identical content ignoring `revision`.
    pub fn has_same_content(&self, other: &Self) -> bool {
        self.title == other.title
            && self.status == other.status
            && self.note == other.note
            && self.constraints == other.constraints
            && self.resume_context == other.resume_context
            && self.items == other.items
    }

    /// Completes the current task after verifying every item is `done` with evidence.
    pub fn complete(current: Option<&Self>, input: TaskCompleteInput) -> Result<Self, String> {
        let Some(existing) = current else {
            return Err("no task exists; call `task.start(...)` first".to_string());
        };
        if existing.status == TaskStatus::Completed {
            return Err("task is already completed".to_string());
        }
        let mut next = existing.clone();
        next.revision = existing.revision.saturating_add(1);
        next.status = TaskStatus::Completed;
        if let Some(note) = input.note {
            next.note = note;
        }
        if let Some(resume_context) = input.resume_context {
            next.resume_context = resume_context;
        }
        if let Some(patches) = input.upsert_items {
            apply_upsert_items(&mut next.items, patches)?;
        }
        next.validated()
    }

    /// Renders authoritative native task state for injection across `new_context` and resume.
    pub fn render_context_fragment(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "<native_task_state>");
        let _ = writeln!(
            out,
            "Authoritative native task state (revision {}, status: {}):",
            self.revision,
            self.status.as_str()
        );
        let _ = writeln!(out, "Title: {}", self.title);
        let _ = writeln!(out, "Note: {}", self.note);
        if let Some(constraints) = &self.constraints {
            let _ = writeln!(out, "Constraints:");
            for constraint in constraints {
                let _ = writeln!(out, "- {constraint}");
            }
        }
        if let Some(resume_context) = &self.resume_context {
            let _ = writeln!(out, "Resume context: {resume_context}");
        }
        let _ = writeln!(out, "Items:");
        for item in &self.items {
            match &item.evidence {
                Some(evidence) => {
                    let _ = writeln!(
                        out,
                        "- [{}] {} (source: {}): {} | evidence: {}",
                        item.status.as_str(),
                        item.id,
                        item.source,
                        item.outcome,
                        evidence
                    );
                }
                None => {
                    let _ = writeln!(
                        out,
                        "- [{}] {} (source: {}): {}",
                        item.status.as_str(),
                        item.id,
                        item.source,
                        item.outcome
                    );
                }
            }
        }
        let _ = write!(
            out,
            "Use `task.get()`, `task.update(...)`, and `task.complete(...)` in Code Mode to maintain this task.\n</native_task_state>"
        );
        out
    }

    /// Renders the native voluntary-stop continuation prompt for an unfinished task.
    pub fn render_stop_continuation_prompt(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "Native task ledger still has unfinished work (title: \"{}\", status: {}, revision: {}).",
            self.title,
            self.status.as_str(),
            self.revision
        );
        let _ = writeln!(out, "Current note: {}", self.note);
        let _ = writeln!(out, "Remaining items:");
        for item in self
            .items
            .iter()
            .filter(|item| item.status != TaskItemStatus::Done)
        {
            let _ = writeln!(
                out,
                "- [{}] {}: {}",
                item.status.as_str(),
                item.id,
                item.outcome
            );
        }
        let _ = write!(
            out,
            "Continue working in this turn. Update progress with `task.update(...)`, mark every item `done` with evidence and call `task.complete(...)` when finished, or set `status: \"blocked\"` with blocked-item evidence if you cannot proceed without external input."
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn sample_items() -> Vec<TaskItem> {
        vec![
            TaskItem {
                id: "1".to_string(),
                outcome: "Implement model".to_string(),
                source: "user".to_string(),
                status: TaskItemStatus::Active,
                evidence: None,
            },
            TaskItem {
                id: "2".to_string(),
                outcome: "Run tests".to_string(),
                source: "spec".to_string(),
                status: TaskItemStatus::Pending,
                evidence: None,
            },
        ]
    }

    #[test]
    fn start_update_and_complete_lifecycle() {
        let started = TaskLedger::start(
            None,
            TaskStartInput {
                title: "  Build native task ledger  ".to_string(),
                note: "  Starting implementation  ".to_string(),
                status: None,
                constraints: Some(vec!["No top-level tool".to_string()]),
                resume_context: Some("Check protocol crate".to_string()),
                items: sample_items(),
            },
        )
        .expect("start succeeds");
        assert_eq!(started.revision, 1);
        assert_eq!(started.status, TaskStatus::Active);
        assert_eq!(started.title, "Build native task ledger");
        assert!(started.is_unfinished());

        let updated = TaskLedger::apply_update(
            Some(&started),
            TaskUpdateInput {
                title: None,
                status: None,
                note: Some("Model done, running tests".to_string()),
                constraints: None,
                resume_context: None,
                items: None,
                upsert_items: Some(vec![
                    TaskItemPatch {
                        id: "1".to_string(),
                        outcome: None,
                        source: None,
                        status: Some(TaskItemStatus::Done),
                        evidence: Some(Some("task_ledger.rs added".to_string())),
                    },
                    TaskItemPatch {
                        id: "2".to_string(),
                        outcome: None,
                        source: None,
                        status: Some(TaskItemStatus::Active),
                        evidence: None,
                    },
                ]),
            },
        )
        .expect("update succeeds");
        assert_eq!(updated.revision, 2);
        assert_eq!(updated.items[0].status, TaskItemStatus::Done);
        assert_eq!(
            updated.items[0].evidence.as_deref(),
            Some("task_ledger.rs added")
        );
        assert_eq!(updated.items[1].status, TaskItemStatus::Active);

        let err = TaskLedger::complete(Some(&updated), TaskCompleteInput::default())
            .expect_err("incomplete task must not complete");
        assert!(err.contains("2"));

        let completed = TaskLedger::complete(
            Some(&updated),
            TaskCompleteInput {
                note: Some("All checks passed".to_string()),
                resume_context: Some(None),
                upsert_items: Some(vec![TaskItemPatch {
                    id: "2".to_string(),
                    outcome: None,
                    source: None,
                    status: Some(TaskItemStatus::Done),
                    evidence: Some(Some("nextest green".to_string())),
                }]),
            },
        )
        .expect("complete succeeds");
        assert_eq!(completed.revision, 3);
        assert_eq!(completed.status, TaskStatus::Completed);
        assert_eq!(completed.resume_context, None);
        assert!(!completed.is_unfinished());
        assert!(!completed.is_recoverable());
    }

    #[test]
    fn rejects_multiple_active_items_and_missing_evidence() {
        let two_active = TaskLedger::start(
            None,
            TaskStartInput {
                title: "Task".to_string(),
                note: "Note".to_string(),
                status: Some(TaskStatus::Active),
                constraints: None,
                resume_context: None,
                items: vec![
                    TaskItem {
                        id: "1".to_string(),
                        outcome: "A".to_string(),
                        source: "user".to_string(),
                        status: TaskItemStatus::Active,
                        evidence: None,
                    },
                    TaskItem {
                        id: "2".to_string(),
                        outcome: "B".to_string(),
                        source: "user".to_string(),
                        status: TaskItemStatus::Active,
                        evidence: None,
                    },
                ],
            },
        )
        .expect_err("two active items rejected");
        assert!(two_active.contains("at most one"));

        let missing_done_evidence = TaskLedger::start(
            None,
            TaskStartInput {
                title: "Task".to_string(),
                note: "Note".to_string(),
                status: Some(TaskStatus::Active),
                constraints: None,
                resume_context: None,
                items: vec![
                    TaskItem {
                        id: "1".to_string(),
                        outcome: "A".to_string(),
                        source: "user".to_string(),
                        status: TaskItemStatus::Done,
                        evidence: None,
                    },
                    TaskItem {
                        id: "2".to_string(),
                        outcome: "B".to_string(),
                        source: "user".to_string(),
                        status: TaskItemStatus::Pending,
                        evidence: None,
                    },
                ],
            },
        )
        .expect_err("done without evidence rejected");
        assert!(missing_done_evidence.contains("requires non-empty evidence"));

        let missing_blocked_evidence = TaskLedger::start(
            None,
            TaskStartInput {
                title: "Task".to_string(),
                note: "Note".to_string(),
                status: Some(TaskStatus::Blocked),
                constraints: None,
                resume_context: None,
                items: vec![TaskItem {
                    id: "1".to_string(),
                    outcome: "A".to_string(),
                    source: "user".to_string(),
                    status: TaskItemStatus::Blocked,
                    evidence: Some("   ".to_string()),
                }],
            },
        )
        .expect_err("blocked without evidence rejected");
        assert!(missing_blocked_evidence.contains("non-empty"));
    }

    #[test]
    fn blocked_task_is_not_unfinished_and_rejects_unknown_fields() {
        let blocked = TaskLedger::start(
            None,
            TaskStartInput {
                title: "Deploy".to_string(),
                note: "Waiting for credentials".to_string(),
                status: Some(TaskStatus::Blocked),
                constraints: None,
                resume_context: None,
                items: vec![TaskItem {
                    id: "1".to_string(),
                    outcome: "Push image".to_string(),
                    source: "user".to_string(),
                    status: TaskItemStatus::Blocked,
                    evidence: Some("registry auth token missing".to_string()),
                }],
            },
        )
        .expect("blocked task valid");
        assert!(!blocked.is_unfinished());
        assert!(blocked.is_recoverable());

        let err = serde_json::from_str::<TaskCallRequest>(
            r#"{"op":"complete","input":{"note":"done","extra":true}}"#,
        )
        .expect_err("unknown field rejected");
        assert!(err.to_string().contains("unknown field"));
    }

    #[test]
    fn noop_update_preserves_revision_and_matches_content() {
        let started = TaskLedger::start(
            None,
            TaskStartInput {
                title: "Ship feature".to_string(),
                note: "Working on step 1".to_string(),
                status: None,
                constraints: Some(vec!["keep diff small".to_string()]),
                resume_context: None,
                items: vec![TaskItem {
                    id: "1".to_string(),
                    outcome: "Implement".to_string(),
                    source: "user".to_string(),
                    status: TaskItemStatus::Active,
                    evidence: None,
                }],
            },
        )
        .expect("start valid");

        let noop = TaskLedger::apply_update(
            Some(&started),
            TaskUpdateInput {
                title: None,
                status: None,
                note: Some("  Working on step 1  ".to_string()),
                constraints: None,
                resume_context: None,
                items: None,
                upsert_items: None,
            },
        )
        .expect("noop update valid");
        assert_eq!(noop.revision, started.revision);
        assert!(noop.has_same_content(&started));

        let changed = TaskLedger::apply_update(
            Some(&started),
            TaskUpdateInput {
                title: None,
                status: None,
                note: Some("Working on step 2".to_string()),
                constraints: None,
                resume_context: None,
                items: None,
                upsert_items: None,
            },
        )
        .expect("changed update valid");
        assert_eq!(changed.revision, started.revision + 1);
        assert!(!changed.has_same_content(&started));
    }
}
