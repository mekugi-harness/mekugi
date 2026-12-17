//! Session task files. Capture, rewind and voluntary stop share the same
//! identity, including for files which no longer exist. Replay parses bytes
//! from the retained edit, never the current filesystem.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::Value;

/// Match the family shell's state and home, without inheriting absent keys
/// from the daemon when the family supplied its own environment.
pub fn dir(environment: Option<&HashMap<String, String>>) -> Option<PathBuf> {
    let state = match environment {
        Some(values) => values
            .get("XDG_STATE_HOME")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                values
                    .get("HOME")
                    .filter(|path| !path.is_empty())
                    .map(|home| Path::new(home).join(".local/state"))
            }),
        None => std::env::var_os("XDG_STATE_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|home| home.join(".local/state"))),
    }?;
    Some(state.join("agent-work"))
}

// The bare file sorts before numbered tasks. Compare decimal strings by
// length and then digits so even long suffixes don't overflow.
fn suffix<'a>(path: &'a Path, session_id: &str) -> Option<&'a str> {
    if session_id.is_empty() {
        return None;
    }
    let rest = path
        .file_name()?
        .to_str()?
        .strip_prefix("codex-")?
        .strip_prefix(session_id)?
        .strip_suffix(".json")?;
    if rest.is_empty() {
        return Some(rest);
    }
    let number = rest.strip_prefix('-')?;
    (!number.is_empty() && number.bytes().all(|c| c.is_ascii_digit())).then_some(number)
}

pub fn matches(directory: &Path, path: &Path, session_id: &str) -> bool {
    if suffix(path, session_id).is_none() {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    // Executor evidence resolves directory aliases. Compare only parents:
    // the task itself can be absent, and a link in its place is not a task.
    parent == directory
        || directory.canonicalize().is_ok_and(|resolved| {
            parent == resolved || parent.canonicalize().is_ok_and(|other| other == resolved)
        })
}

pub fn paths(directory: &Path, session_id: &str) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if suffix(&path, session_id).is_some() {
            files.push(path);
        }
    }
    files.sort_by(|a, b| {
        let left = suffix(a, session_id).unwrap_or_default();
        let right = suffix(b, session_id).unwrap_or_default();
        let l = left.trim_start_matches('0');
        let r = right.trim_start_matches('0');
        (l.len(), l, left).cmp(&(r.len(), r, right))
    });
    Ok(files)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pending,
    Active,
    Blocked,
    Done,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Blocked => "blocked",
            Self::Done => "done",
        }
    }

    fn unfinished(self) -> bool {
        matches!(self, Self::Pending | Self::Active)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub title: String,
    pub cwd: String,
    pub status: Status,
    pub note: String,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub resume: Vec<String>,
    pub lines: Vec<Line>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    pub id: String,
    pub outcome: String,
    pub source: String,
    pub status: Status,
    pub evidence: Option<String>,
}

/// Decode the closed ledger schema, including the lifecycle constraints that
/// apply even when the task as a whole has been marked blocked or done.
pub fn parse(bytes: &[u8]) -> Result<Task, String> {
    // serde also accepts positional arrays for structs; these must be objects.
    let json: Value = serde_json::from_slice(bytes).map_err(|e| format!("Invalid JSON: {e}"))?;
    if !json.is_object() {
        return Err("Task must be a JSON object".into());
    }
    for field in ["title", "cwd", "status", "note"] {
        if !json[field].is_string() {
            return Err(format!("{field} must be a string"));
        }
    }
    for key in ["constraints", "resume"] {
        if let Some(value) = json.get(key)
            && !value
                .as_array()
                .is_some_and(|list| list.iter().all(Value::is_string))
        {
            return Err(format!("{key} must be an array of strings"));
        }
    }
    let lines = json["lines"].as_array().ok_or("lines must be an array")?;
    for (index, line) in lines.iter().enumerate() {
        let n = index + 1;
        if !line.is_object() {
            return Err(format!("Line {n} must be a JSON object"));
        }
        for field in ["id", "outcome", "source", "status"] {
            if line[field].as_str().is_none_or(|v| v.trim().is_empty()) {
                return Err(format!("Line {n}: {field} must be a nonempty string"));
            }
        }
        if line.get("evidence").is_some_and(|v| !v.is_string()) {
            return Err(format!("Line {n}: evidence must be a string"));
        }
    }
    let task: Task = serde_json::from_value(json).map_err(|e| e.to_string())?;
    if !Path::new(&task.cwd).is_absolute() {
        return Err("cwd must be an absolute path".into());
    }
    let mut has_active = false;
    for line in &task.lines {
        if !line.status.unfinished() && line.evidence.as_deref().is_none_or(|v| v.trim().is_empty())
        {
            return Err(format!(
                "Line {}: {} requires evidence",
                line.id,
                line.status.as_str()
            ));
        }
        if line.status == Status::Active {
            if has_active {
                return Err("At most one line may be active".into());
            }
            has_active = true;
        }
        if task.status == Status::Done && line.status.unfinished() {
            return Err(format!(
                "Task marked done but line {} is unfinished",
                line.id
            ));
        }
    }
    Ok(task)
}

/// A malformed task outranks unfinished work in any earlier numbered file.
/// Discovery and read failures are not actionable model continuations.
pub fn stop_reason(directory: &Path, session_id: &str) -> io::Result<Option<String>> {
    let files = paths(directory, session_id).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("Cannot list task directory {}: {err}", directory.display()),
        )
    })?;
    check_files(files)
}

fn check_files(files: Vec<PathBuf>) -> io::Result<Option<String>> {
    let mut pending = None;
    for file in files {
        let path = file.display();
        let bytes = match read_task_file(&file) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(io::Error::new(
                    err.kind(),
                    format!("Cannot read task file {path}: {err}"),
                ));
            }
        };
        let task = match parse(&bytes) {
            Ok(task) => task,
            Err(err) => return Ok(Some(format!("Fix task file {path} before stopping: {err}"))),
        };
        if pending.is_none()
            && task.status.unfinished()
            && let Some(line) = task.lines.iter().find(|line| line.status.unfinished())
        {
            pending = Some(format!(
                "Task file {path}: continue unfinished work starting at line {}. If blocked or asked to stop, record why and mark the task blocked.",
                line.id
            ));
        }
    }
    Ok(pending)
}

fn read_task_file(file: &Path) -> io::Result<Vec<u8>> {
    // A pipe or symlink in this directory isn't a task file. Never wait on
    // a writer or follow an unrelated target at a voluntary stop.
    if !fs::symlink_metadata(file)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file",
        ));
    }
    fs::read(file)
}

#[cfg(test)]
#[path = "task_ledger_tests.rs"]
mod tests;
