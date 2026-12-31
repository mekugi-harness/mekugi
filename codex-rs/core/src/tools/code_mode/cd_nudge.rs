//! One-shot runtime hint nudging models toward `cd(path)` when working in
//! another directory (a newly added git worktree or repeated explicit `workdir`).

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

#[derive(Default)]
struct CellCwdObservation {
    saw_exec_command: bool,
    saw_default_cwd: bool,
    explicit_workdirs: HashSet<PathBuf>,
    added_worktree: Option<PathBuf>,
}

#[derive(Default)]
pub(super) struct CdNudgeTracker {
    context_window_id: Option<String>,
    cells: HashMap<String, CellCwdObservation>,
    last_workdir: Option<PathBuf>,
    nudged_dirs: HashSet<PathBuf>,
}

impl CdNudgeTracker {
    pub(super) fn record_exec_command(
        &mut self,
        cell_id: &str,
        explicit_workdir: Option<PathBuf>,
        cmd: &str,
        cmd_cwd: &Path,
        succeeded: bool,
    ) {
        let entry = self.cells.entry(cell_id.to_string()).or_default();
        entry.saw_exec_command = true;
        match explicit_workdir {
            Some(dir) => {
                entry.explicit_workdirs.insert(normalize_path(&dir));
            }
            None => {
                entry.saw_default_cwd = true;
            }
        }
        if succeeded && let Some(target) = parse_git_worktree_add_target(cmd, cmd_cwd) {
            entry.added_worktree = Some(normalize_path(&target));
        }
    }

    pub(super) fn discard_cell(&mut self, cell_id: &str) {
        self.cells.remove(cell_id);
    }

    pub(super) fn reset_streak(&mut self) {
        self.last_workdir = None;
    }

    pub(super) fn finish_cell(
        &mut self,
        cell_id: &str,
        requested_cd: bool,
        current_cwd: Option<&Path>,
        context_window_id: &str,
    ) -> Option<String> {
        if self.context_window_id.as_deref() != Some(context_window_id) {
            self.context_window_id = Some(context_window_id.to_string());
            self.last_workdir = None;
            self.nudged_dirs.clear();
        }
        let observation = self.cells.remove(cell_id);
        if requested_cd {
            self.last_workdir = None;
            return None;
        }
        let current_cwd = current_cwd.map(normalize_path)?;
        let observation = observation?;

        if let Some(worktree) = observation.added_worktree
            && worktree != current_cwd
            && worktree.is_dir()
        {
            self.last_workdir = None;
            if self.nudged_dirs.insert(worktree.clone()) {
                return Some(format_cd_hint(&worktree, &current_cwd));
            }
            return None;
        }

        if !observation.saw_exec_command {
            return None;
        }

        if !observation.saw_default_cwd && observation.explicit_workdirs.len() == 1 {
            let dir = observation.explicit_workdirs.into_iter().next()?;
            if dir != current_cwd && dir.is_dir() {
                if self.last_workdir.as_ref() == Some(&dir) {
                    self.last_workdir = None;
                    if self.nudged_dirs.insert(dir.clone()) {
                        return Some(format_cd_hint(&dir, &current_cwd));
                    }
                    return None;
                }
                self.last_workdir = Some(dir);
                return None;
            }
        }

        self.last_workdir = None;
        None
    }
}

fn format_cd_hint(target: &Path, current_cwd: &Path) -> String {
    let display_path = target
        .strip_prefix(current_cwd)
        .ok()
        .filter(|rel| !rel.as_os_str().is_empty())
        .unwrap_or(target);
    let quoted = serde_json::to_string(&display_path.to_string_lossy())
        .unwrap_or_else(|_| format!("{:?}", display_path.to_string_lossy()));
    format!("Hint: call cd({quoted}) to switch thread cwd for multi-step work.")
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(
                    normalized.components().next_back(),
                    Some(Component::Normal(_))
                ) {
                    normalized.pop();
                } else {
                    normalized.push(component.as_os_str());
                }
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }
    normalized
}

fn parse_git_worktree_add_target(cmd: &str, cmd_cwd: &Path) -> Option<PathBuf> {
    let mut last_target = None;
    for segment in split_shell_segments(cmd) {
        if let Some(target) = parse_segment_worktree_add(segment, cmd_cwd) {
            last_target = Some(target);
        }
    }
    last_target
}

fn split_shell_segments(cmd: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let bytes = cmd.as_bytes();
    let mut start = 0;
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'\\' => {
                escaped = true;
                i += 1;
            }
            b'\'' => {
                in_single = true;
                i += 1;
            }
            b'"' => {
                in_double = true;
                i += 1;
            }
            b';' | b'\n' => {
                segments.push(&cmd[start..i]);
                i += 1;
                start = i;
            }
            b'&' if bytes.get(i + 1) == Some(&b'&') => {
                segments.push(&cmd[start..i]);
                i += 2;
                start = i;
            }
            b'|' if bytes.get(i + 1) == Some(&b'|') => {
                segments.push(&cmd[start..i]);
                i += 2;
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < cmd.len() {
        segments.push(&cmd[start..]);
    }
    segments
}

fn parse_segment_worktree_add(segment: &str, cmd_cwd: &Path) -> Option<PathBuf> {
    let tokens = shlex::split(segment)?;
    let mut idx = 0;
    while idx < tokens.len() && is_env_assignment(&tokens[idx]) {
        idx += 1;
    }
    let bin = tokens.get(idx)?;
    if bin != "git" && !bin.ends_with("/git") {
        return None;
    }
    idx += 1;

    let mut base_dir = cmd_cwd.to_path_buf();
    while let Some(tok) = tokens.get(idx) {
        if tok == "-C" {
            let dir = tokens.get(idx + 1)?;
            if has_shell_expansion(dir) {
                return None;
            }
            base_dir = base_dir.join(dir);
            idx += 2;
        } else if let Some(dir) = tok.strip_prefix("-C") {
            if dir.is_empty() || has_shell_expansion(dir) {
                return None;
            }
            base_dir = base_dir.join(dir);
            idx += 1;
        } else if matches!(
            tok.as_str(),
            "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env"
        ) {
            idx += 2;
        } else if tok.starts_with('-') {
            idx += 1;
        } else {
            break;
        }
    }

    if tokens.get(idx).map(String::as_str) != Some("worktree")
        || tokens.get(idx + 1).map(String::as_str) != Some("add")
    {
        return None;
    }
    idx += 2;

    let mut after_double_dash = false;
    while let Some(tok) = tokens.get(idx) {
        if after_double_dash {
            return resolve_worktree_target(&base_dir, tok);
        }
        if tok == "--" {
            after_double_dash = true;
            idx += 1;
            continue;
        }
        if matches!(tok.as_str(), "-b" | "-B" | "--orphan" | "--reason") {
            idx += 2;
            continue;
        }
        if tok.starts_with('-') {
            idx += 1;
            continue;
        }
        return resolve_worktree_target(&base_dir, tok);
    }
    None
}

fn resolve_worktree_target(base_dir: &Path, raw: &str) -> Option<PathBuf> {
    if raw.is_empty() || has_shell_expansion(raw) {
        return None;
    }
    Some(base_dir.join(raw))
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.as_bytes()[0].is_ascii_digit()
}

fn has_shell_expansion(token: &str) -> bool {
    token.contains('$') || token.contains('`') || token.contains('*') || token.contains('?')
}

#[cfg(test)]
#[path = "cd_nudge_tests.rs"]
mod tests;
