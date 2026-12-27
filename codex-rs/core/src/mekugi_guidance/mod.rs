//! Descriptions for Mekugi commands reachable through the native shell tool.

use std::ffi::OsStr;
use std::fmt::Write;
use std::path::Path;

const HELPERS: &[(&str, &str)] = &[
    (
        "mfinspect",
        "`mfinspect [--json] PATH ...`: outline source as `START-END KIND NAME` before reading ranges (per-file output/errors).",
    ),
    (
        "mcat",
        "`mcat [--number] [-n N] [--tail] PATH [START:END ...] ...`: read UTF-8 files or inclusive line ranges (e.g. `mcat src/main.rs 100:150`; batch up to 16; `-n N` caps rows; `--tail` reads last N, default 10).",
    ),
    (
        "msymbol",
        "`msymbol [--workspace ROOT] (def|refs) PATH [LINE] SYMBOL [N] ...`: resolve defs/refs (`LINE` for locals/ambiguous, `N` for occurrence; batchable; Rust analysis is offline and may be incomplete).",
    ),
    (
        "mrun",
        "`mrun (-n N|--max-tokens N) [--head|--tail] [--] CMD [ARG...]`: keep a bounded foreground window (default tail; discarded output is unrecoverable; use native waits for background/interactive).",
    ),
    (
        "mchanges",
        "`mchanges` (retained edits, not Git; tracked shell edits get IDs on exit): `--list`, `ID[..ID] ... [PATH ...]` (composed diff; `--summary` statuses, `--history` attempts; handoffs need explicit IDs/same-agent ranges), `revert|apply ID ...` (preserves unrelated edits, reports conflicts).",
    ),
];

pub(crate) const FOLLOW_UP_ACTIONS: &str =
    "Only for optional next steps after finished or blocked work, end the final
reply with a new line like:
<follow_up_actions><action>Deploy to staging</action></follow_up_actions>
Use 1-3 short, single-line XML-escaped actions (max 80 characters each).
A click sends the exact text as a user request. Never defer authorized
work or add actions to exact-format replies.";

pub(crate) const CHILD_REPLY_SUMMARY: &str = "For substantial messages and final replies to your parent, start the same reply \
     with `## Summary`: give the outcome or blocker and material uncertainty in one \
     to three sentences, then use headings for supporting detail. Keep short replies \
     plain and honor higher-priority exact-output requirements.";

pub(crate) const SOURCE_REFERENCE_SYNTAX: &str = "Source references (used in `new_context` `reload.sources`, `spawn_agent` `preload.sources`, \
     and messages) accept `@path`, `@path#Lstart-Lend,Lstart2-Lend2` (inclusive line ranges; quote \
     paths with spaces as `@\"path with spaces\"#L1-L20`), `$skill` or `$skill/references/file.md`, \
     and `mchanges:ID` or `mchanges:ID..ID`. Bare paths without `@` are invalid.";

pub(crate) fn mcp_shell_guidance(path: &OsStr) -> String {
    let directories: Vec<_> = std::env::split_paths(path)
        .filter(|directory| directory.is_absolute())
        .collect();
    let available: Vec<_> = HELPERS
        .iter()
        .filter(|(name, _)| *name != "mchanges")
        .filter(|(name, _)| {
            directories
                .iter()
                .any(|directory| executable(&directory.join(name)))
        })
        .collect();
    if available.is_empty() {
        return String::new();
    }

    let mut description = String::from(
        "\n\n### Session shell helpers\n\nShell commands on `PATH` (ordinary pipes work; options are per-command; run `<cmd> --help` for usage).",
    );
    for (_, summary) in available {
        let _ = write!(description, "\n- {summary}");
    }
    if cfg!(target_os = "macos") {
        description.push_str(
            "\n- On macOS, set `shell` to `bash` unless the task requires another shell.",
        );
    }
    description
}

pub(crate) fn shell_guidance(path: &OsStr) -> String {
    let directories: Vec<_> = std::env::split_paths(path)
        .filter(|directory| directory.is_absolute())
        .collect();
    let available: Vec<_> = HELPERS
        .iter()
        .filter(|(name, _)| {
            directories
                .iter()
                .any(|directory| executable(&directory.join(name)))
        })
        .collect();
    if available.is_empty() {
        return String::new();
    }

    let mut description = String::from(
        "\n\n### Session shell helpers\n\nShell commands on `PATH` (ordinary pipes work; options are per-command; run `<cmd> --help` for usage). Truncated output is saved to `$SESSION_TMP/truncated_output/{id}` (read with `mcat`).",
    );
    for (_, summary) in available {
        let _ = write!(description, "\n- {summary}");
    }
    if cfg!(target_os = "macos") {
        description.push_str(
            "
- On macOS, set `shell` to `bash` unless the task requires another shell.",
        );
    }
    let _ = write!(
        description,
        "

### Source references

{SOURCE_REFERENCE_SYNTAX}"
    );
    description
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    true
}

#[cfg(all(test, unix))]
#[path = "guidance_tests.rs"]
mod tests;
