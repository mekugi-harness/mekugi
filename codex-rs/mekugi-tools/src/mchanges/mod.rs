//! Native `mchanges` CLI backed by `codex-change-history`.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::PathBuf;

use codex_change_history::ChangeHistoryError;
use codex_change_history::ChangeHistoryStore;
use codex_change_history::ChangeId;
use codex_change_history::ChangeIndexEntry;
use codex_change_history::ChangeRecord;
use codex_change_history::ChangeScope;
use codex_change_history::ComposedSummary;
use codex_change_history::MEKUGI_CHANGE_HISTORY_DIR_ENV_VAR;
use codex_change_history::MutationDirection;
use codex_change_history::compose_review_diff;
use codex_change_history::compose_review_summary;
use codex_change_history::expand_id_spec;
use codex_change_history::render_history;

use crate::ToolOutput;

const USAGE: &str = "usage:\n  mchanges --list [ID[..ID] ...]\n  mchanges [--mine | ID[..ID] ...] [--summary | --history] [PATH ...]\n  mchanges revert|apply ID[..ID] ... [PATH ...]\n";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CommandMode {
    Diff,
    Summary,
    History,
    List,
    Revert,
    Apply,
}

#[derive(Debug)]
struct ParsedArgs {
    mode: CommandMode,
    mine: bool,
    store_dir: Option<PathBuf>,
    thread_id: Option<String>,
    ids: Vec<ChangeId>,
    paths: Vec<String>,
}

pub(crate) fn execute(args: &[String]) -> ToolOutput {
    let parsed = match parse_args(args) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => {
            return ToolOutput {
                stdout: USAGE.to_string(),
                stderr: String::new(),
                exit_code: 0,
            };
        }
        Err(err) => {
            return ToolOutput {
                stdout: String::new(),
                stderr: format!("mchanges: {err}\n{USAGE}"),
                exit_code: 2,
            };
        }
    };

    let store_dir = match resolve_store_dir(parsed.store_dir.clone()) {
        Ok(dir) => dir,
        Err(err) => {
            return ToolOutput {
                stdout: String::new(),
                stderr: format!("mchanges: {err}\n"),
                exit_code: 1,
            };
        }
    };

    let store = match ChangeHistoryStore::open_existing(&store_dir) {
        Ok(store) => store,
        Err(ChangeHistoryError::MissingStore(_))
            if matches!(
                parsed.mode,
                CommandMode::List | CommandMode::Diff | CommandMode::Summary | CommandMode::History
            ) && parsed.ids.is_empty() =>
        {
            return ToolOutput {
                stdout: "No captured changes.\n".to_string(),
                stderr: String::new(),
                exit_code: 0,
            };
        }
        Err(err) => {
            return ToolOutput {
                stdout: String::new(),
                stderr: format!("mchanges: {err}\n"),
                exit_code: 1,
            };
        }
    };

    let thread_id = parsed.thread_id.clone().or_else(|| {
        std::env::var("CODEX_THREAD_ID")
            .ok()
            .filter(|v| !v.is_empty())
    });
    let session_id = std::env::var("CODEX_SESSION_ID").unwrap_or_default();

    match parsed.mode {
        CommandMode::List => run_read(&store, &parsed, thread_id.as_deref(), ReadView::List),
        CommandMode::Diff => run_read(&store, &parsed, thread_id.as_deref(), ReadView::Diff),
        CommandMode::Summary => run_read(&store, &parsed, thread_id.as_deref(), ReadView::Summary),
        CommandMode::History => run_read(&store, &parsed, thread_id.as_deref(), ReadView::History),
        CommandMode::Revert => run_mutate(
            &store,
            MutationDirection::Revert,
            &parsed.ids,
            &parsed.paths,
            thread_id.as_deref().unwrap_or("cli"),
            &session_id,
        ),
        CommandMode::Apply => run_mutate(
            &store,
            MutationDirection::Apply,
            &parsed.ids,
            &parsed.paths,
            thread_id.as_deref().unwrap_or("cli"),
            &session_id,
        ),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReadView {
    List,
    Diff,
    Summary,
    History,
}

fn resolve_store_dir(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(dir) = explicit {
        return Ok(dir);
    }
    if let Ok(dir) = std::env::var(MEKUGI_CHANGE_HISTORY_DIR_ENV_VAR)
        && !dir.is_empty()
    {
        return Ok(PathBuf::from(dir));
    }
    Err(format!(
        "{MEKUGI_CHANGE_HISTORY_DIR_ENV_VAR} is not set and no --store directory was provided"
    ))
}

fn parse_args(args: &[String]) -> Result<Option<ParsedArgs>, String> {
    let mut mode = CommandMode::Diff;
    let mut mine = false;
    let mut store_dir = None;
    let mut thread_id = None;
    let mut ids = Vec::new();
    let mut paths = Vec::new();
    let mut only_paths = false;

    let mut iter = args.iter().peekable();
    if let Some(first) = iter.peek() {
        match first.as_str() {
            "-h" | "--help" => return Ok(None),
            "revert" => {
                mode = CommandMode::Revert;
                iter.next();
            }
            "apply" => {
                mode = CommandMode::Apply;
                iter.next();
            }
            _ => {}
        }
    }

    while let Some(arg) = iter.next() {
        if only_paths {
            paths.push(arg.clone());
            continue;
        }
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--" => only_paths = true,
            "--list" => {
                if matches!(mode, CommandMode::Revert | CommandMode::Apply) {
                    return Err("--list cannot be combined with revert/apply".to_string());
                }
                mode = CommandMode::List;
            }
            "--summary" => {
                if matches!(
                    mode,
                    CommandMode::Revert | CommandMode::Apply | CommandMode::List
                ) {
                    return Err("--summary cannot be combined with this mode".to_string());
                }
                mode = CommandMode::Summary;
            }
            "--history" => {
                if matches!(mode, CommandMode::Revert | CommandMode::Apply) {
                    return Err("--history cannot be combined with revert/apply".to_string());
                }
                if mode != CommandMode::List {
                    mode = CommandMode::History;
                }
            }
            "--mine" => {
                if matches!(mode, CommandMode::Revert | CommandMode::Apply) {
                    return Err(
                        "--mine cannot be used with revert/apply; pass explicit change IDs"
                            .to_string(),
                    );
                }
                mine = true;
            }
            "--store" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--store requires a directory path".to_string())?;
                store_dir = Some(PathBuf::from(val));
            }
            "--thread" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--thread requires a thread ID".to_string())?;
                thread_id = Some(val.clone());
            }
            other if other.starts_with('-') => {
                // Never ignore a potential safeguard like --dry-run on writes.
                if matches!(mode, CommandMode::Revert | CommandMode::Apply) {
                    return Err(format!("unknown flag `{other}`"));
                }
            }
            positional => {
                if paths.is_empty() && looks_like_change_id_or_range(positional) {
                    match expand_id_spec(positional) {
                        Ok(expanded) => ids.extend(expanded),
                        Err(err) => return Err(err.to_string()),
                    }
                } else {
                    paths.push(positional.to_string());
                }
            }
        }
    }

    if matches!(mode, CommandMode::Revert | CommandMode::Apply) && ids.is_empty() {
        return Err("revert and apply require at least one explicit change ID".to_string());
    }

    Ok(Some(ParsedArgs {
        mode,
        mine,
        store_dir,
        thread_id,
        ids,
        paths,
    }))
}

fn looks_like_change_id_or_range(arg: &str) -> bool {
    if arg.contains('/') || arg.contains('\\') {
        return false;
    }
    if arg.contains("..") {
        return true;
    }
    expand_id_spec(arg).is_ok()
}

fn run_read(
    store: &ChangeHistoryStore,
    parsed: &ParsedArgs,
    thread_id: Option<&str>,
    view: ReadView,
) -> ToolOutput {
    let entries = match store.list_entries() {
        Ok(entries) => entries,
        Err(err) => return err_output(err),
    };
    let mut output = ToolOutput::default();
    let explicit_ids = !parsed.ids.is_empty();
    let mut requested = HashSet::new();
    if explicit_ids {
        let indexed: HashSet<_> = entries.iter().map(|entry| &entry.id).collect();
        for id in &parsed.ids {
            if requested.insert(id) && !indexed.contains(id) {
                report_error(
                    &mut output,
                    ChangeHistoryError::UnknownChangeId(id.to_string()),
                );
            }
        }
    }

    let restrict_thread = match view {
        ReadView::List => parsed.mine,
        ReadView::Diff | ReadView::Summary | ReadView::History => {
            !explicit_ids && thread_id.is_some()
        }
    };
    let visible = |entry: &ChangeIndexEntry| {
        (explicit_ids || !entry.ephemeral_only)
            && (!restrict_thread
                || (!entry.is_unattributed() && thread_id.is_none_or(|id| entry.thread_id == id)))
    };
    let selected: Vec<_> = entries
        .iter()
        .filter(|entry| {
            if explicit_ids {
                requested.contains(&entry.id)
            } else {
                visible(entry)
            }
        })
        .collect();
    let loaded = match store.read_selected_records(selected.iter().map(|entry| &entry.id)) {
        Ok(loaded) => loaded,
        Err(err) => {
            report_error(&mut output, err);
            return output;
        }
    };
    let has_selection = !selected.is_empty();
    let mut records = Vec::new();
    for (entry, result) in selected.into_iter().zip(loaded) {
        let mut record = match result {
            Ok(record) => record,
            Err(err) => {
                report_error(&mut output, err);
                continue;
            }
        };
        if explicit_ids && !visible(entry) {
            continue;
        }
        record.files.retain(|file| {
            file.is_reviewable()
                && (view == ReadView::List || explicit_ids || file.scope != ChangeScope::Ephemeral)
        });
        if record.files.is_empty() {
            let Some(reason) = &record.incomplete else {
                continue;
            };
            if !parsed.paths.is_empty() {
                continue;
            }
            if matches!(view, ReadView::Diff | ReadView::Summary) {
                let _ = writeln!(&mut output.stdout, "{}: incomplete ({reason})", record.id);
            }
        }
        if view == ReadView::List {
            render_list_entry(&mut output.stdout, entry, &record);
        } else {
            records.push(record);
        }
    }

    match view {
        ReadView::List => {}
        ReadView::History => output.stdout = render_history(&records, &parsed.paths),
        ReadView::Diff => {
            let result = compose_review_diff(store, &records, &parsed.paths, &mut |err| {
                report_error(&mut output, err);
            });
            match result {
                Ok(diffs) => {
                    for diff in diffs {
                        output.stdout.push_str(&diff.unified_diff);
                    }
                }
                Err(err) => report_error(&mut output, err),
            }
        }
        ReadView::Summary => {
            let result = compose_review_summary(store, &records, &parsed.paths, &mut |err| {
                report_error(&mut output, err);
            });
            match result {
                Ok(summary) => render_summary(&mut output.stdout, &summary),
                Err(err) => report_error(&mut output, err),
            }
        }
    }
    if output.stdout.is_empty() && output.exit_code == 0 {
        output.stdout = if view == ReadView::List || !has_selection {
            "No captured changes.\n".to_string()
        } else {
            "No matching changes.\n".to_string()
        };
    }
    output
}

fn render_list_entry(stdout: &mut String, entry: &ChangeIndexEntry, record: &ChangeRecord) {
    let tree_roots = record.tree_roots();
    let file_paths: Vec<&str> = record
        .files
        .iter()
        .filter(|file| {
            !file
                .abs_path
                .ancestors()
                .skip(1)
                .any(|path| tree_roots.contains(path))
        })
        .map(|file| file.rel_path.as_str())
        .collect();
    let exit_suffix = match entry.exit_code {
        Some(code) if code != 0 => format!(" exit={code}"),
        _ => String::new(),
    };
    let incomplete = if entry.has_incomplete_coverage {
        " [incomplete]"
    } else {
        ""
    };
    let _ = writeln!(
        stdout,
        "{}\t{}\t{} files{exit_suffix}{incomplete}\t{}",
        entry.id,
        entry.source_kind.label(),
        record.files.len(),
        file_paths.join(", ")
    );
}

fn render_summary(stdout: &mut String, summary: &ComposedSummary) {
    if summary.files.is_empty() {
        return;
    }
    for file in &summary.files {
        if file.is_binary {
            let _ = writeln!(stdout, "{} {}\t(binary)", file.status, file.rel_path);
        } else {
            let _ = writeln!(
                stdout,
                "{} {}\t(+{}/-{})",
                file.status, file.rel_path, file.additions, file.deletions
            );
        }
        for note in &file.coverage_notes {
            let _ = writeln!(stdout, "  coverage: {note}");
        }
    }
    let _ = writeln!(
        stdout,
        "Total: {} files (+{}/-{})",
        summary.files.len(),
        summary.total_additions,
        summary.total_deletions
    );
}

fn run_mutate(
    store: &ChangeHistoryStore,
    direction: MutationDirection,
    ids: &[ChangeId],
    paths: &[String],
    actor_thread_id: &str,
    actor_session_id: &str,
) -> ToolOutput {
    match store.mutate_workspace(direction, ids, paths, actor_thread_id, actor_session_id) {
        Ok(outcome) => {
            let Some(record) = outcome.recorded else {
                return ToolOutput {
                    stdout: "No changes needed.\n".into(),
                    stderr: String::new(),
                    exit_code: 0,
                };
            };
            let verb = match direction {
                MutationDirection::Revert => "Reverted",
                MutationDirection::Apply => "Applied",
            };
            let mut stdout = String::new();
            let _ = writeln!(
                &mut stdout,
                "{verb} {} file(s) as {}:\n  {}\nundo: mchanges revert {}",
                outcome.affected_paths.len(),
                record.id,
                outcome.affected_paths.join("\n  "),
                record.id
            );
            ToolOutput {
                stdout,
                stderr: String::new(),
                exit_code: 0,
            }
        }
        Err(err) => err_output(err),
    }
}

fn report_error(output: &mut ToolOutput, err: impl std::fmt::Display) {
    let _ = writeln!(&mut output.stderr, "mchanges: {err}");
    output.exit_code = 1;
}

fn err_output(err: impl std::fmt::Display) -> ToolOutput {
    let mut output = ToolOutput::default();
    report_error(&mut output, err);
    output
}

#[cfg(test)]
#[path = "mchanges_tests.rs"]
mod tests;
