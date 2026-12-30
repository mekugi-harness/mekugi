//! Run numbers belong to the thread. A nested call's launch slot belongs to
//! the V8 cell. Neither is inferred from completion order or printed bytes.
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::sync::PoisonError;

use codex_code_mode::CellId;
use codex_code_mode::CodeModeToolResult;
use codex_history::RolloutItem;
use codex_tools::ToolName;
use pulldown_cmark::Event;
use pulldown_cmark::LinkType;
use pulldown_cmark::Parser;
use pulldown_cmark::Tag;
use serde_json::Value;
use uuid::Uuid;

use super::CodeModeService;

#[derive(Default)]
pub(super) struct RunIndex {
    last: u64,
    by_event: HashMap<Uuid, Run>,
    by_session: HashMap<i64, Run>,
    by_number: HashMap<u64, Uuid>,
}

#[derive(Clone, Copy)]
struct Run {
    number: u64,
    slot: Option<u64>,
}

pub(super) enum ShellCall {
    Launch(Uuid),
    Wait,
}

/// No command, body, path or other possibly withheld content is recorded.
pub(super) struct Receipt {
    pub(super) destination: Option<String>,
    pub(super) header: String,
}

pub(super) type Receipts = BTreeMap<u64, Receipt>;

fn event_id(value: &str) -> Option<Uuid> {
    Uuid::try_parse(value.strip_prefix("exec-")?).ok()
}

impl RunIndex {
    fn restore_runs(&mut self, runs: &[(u64, Option<String>)]) {
        for (number, destination) in runs {
            self.last = self.last.max(*number);
            if let Some(id) = destination.as_deref().and_then(event_id) {
                self.by_number.insert(*number, id);
                self.by_event.insert(
                    id,
                    Run {
                        number: *number,
                        slot: None,
                    },
                );
            }
            // A launch can reach history after its completion notice.
            // A reservation never revokes a reviewed destination.
        }
    }

    fn restore(&mut self, items: &[RolloutItem]) {
        for item in items {
            match item {
                RolloutItem::ResponseItem(envelope) => {
                    if let Some(metadata) = envelope.metadata.as_ref() {
                        self.restore_runs(&metadata.command_runs);
                    }
                }
                RolloutItem::Compacted(compacted) => {
                    if let Some(metadata) = compacted.resume_metadata.as_ref() {
                        self.restore_runs(&metadata.command_runs);
                    }
                    if let Some(replacement) = compacted.replacement_history.as_ref() {
                        for envelope in replacement {
                            if let Some(metadata) = envelope.metadata.as_ref() {
                                self.restore_runs(&metadata.command_runs);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn can_preview(&self, item_id: &str) -> bool {
        let Some(id) = event_id(item_id) else {
            return false;
        };
        self.by_event
            .get(&id)
            .is_some_and(|run| self.by_number.get(&run.number) == Some(&id))
    }

    fn snapshot(&self) -> Vec<(u64, Option<String>)> {
        let mut runs: BTreeMap<u64, Option<String>> = self
            .by_number
            .iter()
            .map(|(&number, &id)| (number, Some(format!("exec-{id}"))))
            .collect();
        if self.last > 0 {
            runs.entry(self.last).or_insert(None);
        }
        runs.into_iter().collect()
    }

    fn observe(&mut self, id: Uuid, row: &Value) -> Option<(Run, Option<String>)> {
        let run = *self.by_event.get(&id)?;
        // Pending wait rows identify the original launch only by session.
        // Re-reading an old completion must not rebind a reused session.
        if row["status"] != "completed"
            && let Some(session) = row["session_id"].as_i64()
        {
            self.by_session.insert(session, run);
        }
        // Pending and blocked observations reserve a number without linking
        // to an unreviewed transcript. Only an accepted completion binds it.
        let destination =
            (row["status"] == "completed" && row["result_blocked"] != true).then(|| {
                self.by_number.insert(run.number, id);
                format!("exec-{id}")
            });
        Some((run, destination))
    }
}

impl CodeModeService {
    pub(crate) fn with_command_history(mut self, items: &[RolloutItem]) -> Self {
        self.runs
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .restore(items);
        self
    }

    pub(crate) fn command_runs_snapshot(&self) -> Vec<(u64, Option<String>)> {
        self.run_index().snapshot()
    }

    pub(crate) fn can_preview_run(&self, item_id: &str) -> bool {
        self.run_index().can_preview(item_id)
    }

    fn run_index(&self) -> std::sync::MutexGuard<'_, RunIndex> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn shell_call(
        &self,
        cell_id: &CellId,
        name: &ToolName,
        call_id: &str,
        slot: Option<u64>,
    ) -> Option<ShellCall> {
        if !name.is_default_namespace() {
            return None;
        }
        match name.name.as_str() {
            "exec_command" => {
                let id = event_id(call_id)?;
                let slot = slot?;
                let run = {
                    let mut runs = self.run_index();
                    let number = runs.last.checked_add(1)?;
                    runs.last = number;
                    let run = Run {
                        number,
                        slot: Some(slot),
                    };
                    runs.by_event.insert(id, run);
                    run
                };
                // Submission holds the dispatch gate. The cell can finish
                // without awaiting this promise, so reserve its receipt now.
                self.lock_cell_receipts()
                    .entry(cell_id.clone())
                    .or_default()
                    .runs
                    .insert(
                        run.number,
                        Receipt {
                            header: format!("{} dispatched", run.label()),
                            destination: None,
                        },
                    );
                Some(ShellCall::Launch(id))
            }
            "wait_command" => {
                self.lock_cell_receipts()
                    .entry(cell_id.clone())
                    .or_default();
                Some(ShellCall::Wait)
            }
            _ => None,
        }
    }

    pub(crate) fn background_command_run(&self, row: &mut Value) -> Option<(u64, Option<String>)> {
        let id = event_id(row["event_call_id"].as_str()?)?;
        let (run, destination) = self.run_index().observe(id, row)?;
        if destination.is_some() {
            row["run"] = format!("r{}", run.number).into();
        }
        Some((run.number, destination))
    }

    pub(super) fn observe_shell(
        &self,
        cell_id: &CellId,
        call: ShellCall,
        result: Option<&mut CodeModeToolResult>,
    ) {
        let mut receipts = Receipts::new();
        let mut headers = HashMap::new();
        if let Some(result) = result
            && let CodeModeToolResult::Json(value) = result
        {
            let mut observe = |row: &Value| {
                let key = row["event_call_id"].as_str()?;
                let id = event_id(key)?;
                if matches!(call, ShellCall::Launch(expected) if expected != id) {
                    return None;
                }
                let (run, destination) = self.run_index().observe(id, row)?;
                let header = run_header(run, row);
                if row["result_blocked"] != true {
                    headers.insert(key.to_owned(), header.clone());
                }
                receipts.insert(
                    run.number,
                    Receipt {
                        header,
                        destination,
                    },
                );
                Some(())
            };
            match call {
                ShellCall::Launch(_) => {
                    observe(value);
                }
                ShellCall::Wait => {
                    for row in value["results"].as_array().into_iter().flatten() {
                        observe(row);
                    }
                    for row in value["pending"].as_array().into_iter().flatten() {
                        if let Some(session) = row["session_id"].as_i64()
                            && let Some(&run) = self.run_index().by_session.get(&session)
                        {
                            receipts.insert(
                                run.number,
                                Receipt {
                                    header: run_header(run, row),
                                    destination: None,
                                },
                            );
                        }
                    }
                }
            }
            if !headers.is_empty() {
                *result = CodeModeToolResult::Shell {
                    value: value.take(),
                    headers,
                };
            }
        }
        // A rejected promise can be caught and silently discarded by JS.
        if receipts.is_empty()
            && let ShellCall::Launch(id) = call
            && let Some(run) = self.run_index().by_event.remove(&id)
        {
            receipts.insert(
                run.number,
                Receipt {
                    header: format!("{} unavailable", run.label()),
                    destination: None,
                },
            );
        }
        // Never recreate a closed cell for a late completion.
        if let Some(cell) = self.lock_cell_receipts().get_mut(cell_id) {
            cell.runs.extend(receipts);
        }
    }

    pub(super) fn take_run_receipts(&self, cell_id: &CellId) -> Receipts {
        self.lock_cell_receipts()
            .get_mut(cell_id)
            .map(|cell| std::mem::take(&mut cell.runs))
            .unwrap_or_default()
    }

    /// Only rewrite actual inline Markdown destinations, not code examples,
    /// ordinary text, unknown references, or links to permanent event IDs.
    pub(crate) fn expand_run_links(&self, text: &mut String) {
        const PREFIX: &str = "mekugi:run/r";
        if !text.contains(PREFIX) {
            return;
        }
        let mut replacements = Vec::new();
        for (event, range) in Parser::new(text).into_offset_iter() {
            let Event::Start(Tag::Link {
                link_type: LinkType::Inline,
                dest_url,
                ..
            }) = event
            else {
                continue;
            };
            let Some(rest) = dest_url.strip_prefix(PREFIX) else {
                continue;
            };
            let digits = rest.split('#').next().unwrap_or_default();
            let Ok(number) = digits.parse::<u64>() else {
                continue;
            };
            if !digits.bytes().all(|b| b.is_ascii_digit()) || digits.starts_with('0') {
                continue;
            }
            let Some(id) = self.run_index().by_number.get(&number).copied() else {
                continue;
            };
            if let Some(pos) = text[range.clone()].rfind(&format!("]({dest_url}")) {
                let start = range.start + pos + "](".len() + PREFIX.len() - 1;
                replacements.push((start..start + 1 + digits.len(), id));
            }
        }
        for (range, id) in replacements.into_iter().rev() {
            text.replace_range(range, &format!("exec-{id}"));
        }
    }
}

#[cfg(test)]
#[path = "command_runs_tests.rs"]
mod tests;

impl Run {
    fn label(self) -> String {
        let Self { number, slot } = self;
        if let Some(slot) = slot
            && slot > 1
        {
            format!("[r{number}:{slot}]")
        } else {
            format!("[r{number}]")
        }
    }
}

fn run_header(run: Run, row: &Value) -> String {
    let mut header = run.label();
    if row["result_blocked"] == true {
        header.push_str(" blocked");
    } else if let Some(code) = row["exit_code"].as_i64() {
        header.push_str(&format!(" exit {code}"));
    } else if let Some(session) = row["session_id"].as_i64() {
        header.push_str(&format!(" session {session}"));
        if let Some(status @ ("running" | "interactive" | "finalizing")) = row["status"].as_str() {
            header.push(' ');
            header.push_str(status);
        }
    }
    if row["truncated"] == true {
        header.push_str(" tail");
    }
    header
}
