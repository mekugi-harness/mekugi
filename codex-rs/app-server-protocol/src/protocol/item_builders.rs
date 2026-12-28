//! Shared builders for app-server [`ThreadItem`] values derived from compatibility events.
//!
//! Most live tool items now come from first-class core `ItemStarted` / `ItemCompleted` events.
//! These builders remain for approval flows, rebuilt legacy history, and other pre-execution
//! paths where the underlying tool has not started or never starts at all.
//!
//! Keeping these builders in one place is useful for two reasons:
//! - Live notifications and rebuilt `thread/read` history both need to construct the same
//!   synthetic items, so sharing the logic avoids drift between those paths.
//! - The projection is presentation-specific. Core protocol events stay generic, while the
//!   app-server protocol decides how to surface those events as `ThreadItem`s for clients.
use crate::protocol::common::ServerNotification;
use crate::protocol::v2::AutoReviewDecisionSource;
use crate::protocol::v2::CommandAction;
use crate::protocol::v2::CommandDisplay;
use crate::protocol::v2::CommandExecutionSource;
use crate::protocol::v2::CommandExecutionStatus;
use crate::protocol::v2::CommandReadTarget;
use crate::protocol::v2::CommandStepDetail;
use crate::protocol::v2::CommandStepKind;
use crate::protocol::v2::FileUpdateChange;
use crate::protocol::v2::GuardianApprovalReview;
use crate::protocol::v2::GuardianApprovalReviewStatus;
use crate::protocol::v2::ItemGuardianApprovalReviewCompletedNotification;
use crate::protocol::v2::ItemGuardianApprovalReviewStartedNotification;
use crate::protocol::v2::PatchApplyStatus;
use crate::protocol::v2::PatchChangeKind;
use crate::protocol::v2::ThreadItemPayload;
use codex_protocol::ThreadId;
use codex_protocol::parse_command::ParsedCommand;
use codex_protocol::protocol::ApplyPatchApprovalRequestEvent;
use codex_protocol::protocol::ExecCommandBeginEvent;
use codex_protocol::protocol::ExecCommandEndEvent;
use codex_protocol::protocol::FileChange;
use codex_protocol::protocol::GuardianAssessmentAction;
use codex_protocol::protocol::GuardianAssessmentEvent;
use codex_protocol::protocol::PatchApplyBeginEvent;
use codex_protocol::protocol::PatchApplyEndEvent;
use codex_protocol::protocol::ReviewOutputEvent;
use codex_protocol::review_format::REVIEW_FALLBACK_MESSAGE;
use codex_protocol::review_format::render_review_output_text;
use codex_secrets::redact_secrets;
use codex_shell_command::bash::confirmed_skill_reads;
use codex_shell_command::bash::confirmed_skill_reads_from_argv;
use codex_shell_command::bash::display_command_words;
use codex_shell_command::bash::leading_command_name;
use codex_shell_command::bash::literal_command_words;
use codex_shell_command::bash::search_exit_one_is_no_match;
use codex_shell_command::parse_command::parse_command;
use codex_shell_command::parse_command::parse_shell_script;
use codex_shell_command::parse_command::shlex_join;
use codex_utils_path_uri::PathUri;
use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use tracing::warn;

/// Client-facing command and parsed actions projected from a raw command.
pub struct CommandExecutionPresentation {
    /// Shell-formatted command with recognizable secrets redacted.
    pub command: String,
    /// Parsed command actions with recognizable secrets redacted.
    pub command_actions: Vec<CommandAction>,
    pub display: Option<CommandDisplay>,
}

impl CommandExecutionPresentation {
    /// Projects a raw command into its client-facing representation.
    pub fn from_raw(
        command: &[String],
        parsed_cmd: &[ParsedCommand],
        cwd: &PathUri,
        exit: Option<i32>,
        output: &str,
    ) -> Self {
        Self {
            command: redact_secrets(shlex_join(command)),
            display: command_display(command, Some(cwd), exit, output),
            command_actions: command_actions_for_path_uri(parsed_cmd, cwd),
        }
    }
}

/// Projects authored shell text and any separable steps from an invocation.
pub fn command_display(
    command: &[String],
    cwd: Option<&PathUri>,
    exit: Option<i32>,
    output: &str,
) -> Option<CommandDisplay> {
    let shell_script = codex_shell_command::bash::extract_bash_command(command).or_else(|| {
        let [shell, flag, script] = command else {
            return None;
        };
        (std::path::Path::new(shell).file_stem()?.to_str()? == "dash"
            && matches!(flag.as_str(), "-c" | "-lc"))
        .then_some((shell.as_str(), script.as_str()))
    });
    let Some((shell, script)) = shell_script else {
        let source = shlex_join(command);
        let script = redact_secrets(source.clone());
        let omit_from_transcript = is_noop_true_argv(command, exit, output);
        let step = if script == source {
            authored_command_step(command)
                .unwrap_or_else(|| parsed_step(&parse_command(command), &script))
        } else {
            shell_step(&script)
        };
        let skill_reads = confirmed_skill_reads_from_argv(command);
        return (step.0 != CommandStepKind::Run || omit_from_transcript || !skill_reads.is_empty())
            .then(|| CommandDisplay {
                script,
                segments: vec![],
                step_kinds: vec![step.0],
                step_subjects: vec![step.1],
                step_details: vec![step.2],
                effective_cwd: None,
                omit_from_transcript,
                skill_reads,
            });
    };
    let script = redact_secrets(script.to_owned());
    let steps = script
        .contains([';', '&', '|', '\n'])
        .then(|| codex_shell_command::bash::display_steps(&script))
        .flatten();
    let Some((mut segments, target)) = steps else {
        let omit_from_transcript = is_noop_true_script(&script, exit, output);
        let (kind, subject, detail) = shell_step(&script);
        let skill_reads = confirmed_skill_reads(&script);
        return Some(CommandDisplay {
            step_kinds: vec![kind],
            step_subjects: vec![subject],
            step_details: vec![detail],
            script,
            segments: vec![],
            effective_cwd: None,
            omit_from_transcript,
            skill_reads,
        });
    };
    let effective_cwd = target.and_then(|dir| {
        // Live and denied invocations cannot confirm a directory change. A
        // semicolon list can return zero even when its initial cd failed.
        let first_line = output.lines().map(str::trim).find(|line| !line.is_empty());
        if !exit.is_some_and(|code| code == 0 || code > 0 && first_line.is_some()) {
            return None;
        }
        if first_line.is_some_and(|line| {
            let diagnostic = line.strip_prefix("cd:").or_else(|| {
                let (name, rest) = line.split_once(':')?;
                if std::path::Path::new(name).file_name() != std::path::Path::new(shell).file_name()
                {
                    return None;
                }
                rest.trim_start()
                    .strip_prefix("cd:")
                    .or_else(|| rest.split_once(": cd:").map(|(_, msg)| msg))
            });
            diagnostic.is_some_and(|msg| msg.contains(&dir))
        }) || dir.contains("[REDACTED_SECRET]")
        {
            return None;
        }
        cwd?.join(&dir).ok().map(Into::into)
    });
    if effective_cwd.is_some() {
        segments.remove(0);
    }
    strip_decorative_segments(&mut segments);
    let (step_kinds, step_subjects, step_details) = collect_shell_steps(&segments);
    let skill_reads = confirmed_skill_reads(&script);
    Some(CommandDisplay {
        step_kinds,
        step_subjects,
        step_details,
        segments: segments.into_iter().map(str::to_owned).collect(),
        script,
        effective_cwd,
        omit_from_transcript: false,
        skill_reads,
    })
}

impl CommandDisplay {
    /// Clears transcript omission for user-authored or failed/declined runs.
    pub fn apply_item_context(
        &mut self,
        source: CommandExecutionSource,
        status: &CommandExecutionStatus,
    ) {
        if source == CommandExecutionSource::UserShell
            || matches!(
                status,
                CommandExecutionStatus::Failed | CommandExecutionStatus::Declined
            )
        {
            self.omit_from_transcript = false;
        }
    }

    /// Restore missing details, variable reads and truncated list/search targets.
    pub fn restore_step_display(&mut self) {
        if self.skill_reads.is_empty() && !self.script.is_empty() {
            self.skill_reads = confirmed_skill_reads(&self.script);
        }
        if self.script.is_empty() && self.segments.is_empty() {
            return;
        }
        let possible_variable_read = self.step_kinds.contains(&CommandStepKind::Run)
            && self.script.contains('$')
            && self.script.contains("mcat");
        if !self.step_subjects.is_empty()
            && !self.step_details.is_empty()
            && !possible_variable_read
        {
            // Older displays stored only the final path component. Refresh
            // affected steps without reparsing unrelated commands in history.
            for (i, kind) in self.step_kinds.iter().enumerate() {
                if !matches!(kind, CommandStepKind::List | CommandStepKind::Search) {
                    continue;
                }
                let source = self.segments.get(i).unwrap_or(&self.script);
                if !source.contains(['/', '\\']) {
                    continue;
                }
                let (Some(subject), Some(detail)) =
                    (self.step_subjects.get_mut(i), self.step_details.get_mut(i))
                else {
                    continue;
                };
                let target = match detail {
                    Some(CommandStepDetail::Reads { targets, .. }) if targets.len() == 1 => {
                        &targets[0].path
                    }
                    Some(CommandStepDetail::Search { targets, .. }) if targets.len() == 1 => {
                        &targets[0]
                    }
                    None => match subject {
                        Some(s) => s,
                        None => continue,
                    },
                    _ => continue,
                };
                if !target.contains(['/', '\\']) {
                    let (new_kind, new_subject, new_detail) = shell_step(source);
                    if new_kind == *kind {
                        *subject = new_subject;
                        *detail = new_detail;
                    }
                }
            }
            return;
        }
        let steps: Vec<&str> = if self.segments.is_empty() {
            vec![self.script.as_str()]
        } else {
            self.segments.iter().map(String::as_str).collect()
        };
        (self.step_kinds, self.step_subjects, self.step_details) = collect_shell_steps(&steps);
    }
}

type StepClassification = (CommandStepKind, Option<String>, Option<CommandStepDetail>);

fn collect_shell_steps(
    steps: &[&str],
) -> (
    Vec<CommandStepKind>,
    Vec<Option<String>>,
    Vec<Option<CommandStepDetail>>,
) {
    let mut kinds = Vec::with_capacity(steps.len());
    let mut subjects = Vec::with_capacity(steps.len());
    let mut details = Vec::with_capacity(steps.len());
    for step in steps {
        let (kind, subject, detail) = shell_step(step);
        kinds.push(kind);
        subjects.push(subject);
        details.push(detail);
    }
    (kinds, subjects, details)
}

/// Drops decorative echo/printf separator and section-label steps when
/// paired with at least one non-decorative operation. Print-only scripts stay
/// intact so standalone output commands are never hidden.
fn strip_decorative_segments(segments: &mut Vec<&str>) {
    if segments.len() < 2 {
        return;
    }
    let decorative: Vec<bool> = segments
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let next = segments.get(index + 1).copied();
            is_decorative_separator_step(step)
                || is_decorative_section_label_step(step, next)
                || is_noop_true_step(step)
        })
        .collect();
    if decorative.iter().any(|&is_dec| is_dec) && decorative.iter().any(|&is_dec| !is_dec) {
        let mut index = 0;
        segments.retain(|_| {
            let keep = !decorative[index];
            index += 1;
            keep
        });
    }
}

fn echo_heading_text(args: &[String]) -> Option<String> {
    let mut rest = args;
    while let Some(arg) = rest.first() {
        if arg == "--" {
            rest = &rest[1..];
            break;
        }
        if let Some(flags) = arg.strip_prefix('-')
            && !flags.is_empty()
            && flags.chars().all(|ch| matches!(ch, 'e' | 'E' | 'n'))
        {
            rest = &rest[1..];
            continue;
        }
        break;
    }
    (!rest.is_empty()).then(|| rest.join(" "))
}

fn is_noop_true_step(step: &str) -> bool {
    literal_command_words(step)
        .as_deref()
        .and_then(unwrap_command_wrappers)
        .is_some_and(|words| {
            matches!(
                words,
                [cmd]
                    if cmd == ":"
                        || Path::new(cmd).file_name().and_then(|n| n.to_str()) == Some("true")
            )
        })
}

fn is_clean_probe_outcome(exit: Option<i32>, output: &str) -> bool {
    exit.is_none_or(|code| code == 0) && output.trim().is_empty()
}

fn is_noop_true_argv(command: &[String], exit: Option<i32>, output: &str) -> bool {
    is_clean_probe_outcome(exit, output)
        && matches!(command, [cmd] if Path::new(cmd).file_name().and_then(|n| n.to_str()) == Some("true"))
}

fn is_noop_true_script(script: &str, exit: Option<i32>, output: &str) -> bool {
    is_clean_probe_outcome(exit, output) && is_noop_true_step(script)
}

fn is_decorative_separator_step(step: &str) -> bool {
    let Some(argv) = literal_command_words(step) else {
        return false;
    };
    let Some(argv) = unwrap_command_wrappers(&argv) else {
        return false;
    };
    let Some((program, args)) = argv.split_first() else {
        return false;
    };
    let Some(program) = Path::new(program).file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let (raw_heading, allow_plain_title, allow_success_marker) = match program {
        "echo" => {
            let Some(heading) = echo_heading_text(args) else {
                return false;
            };
            let framed = heading.starts_with(r"\n") && heading.ends_with(r"\n");
            (heading, framed, true)
        }
        "printf" => match args {
            [fmt, arg] if matches!(fmt.as_str(), r"%s\n" | r"\n%s\n") => {
                (arg.clone(), false, false)
            }
            [fmt] if !fmt.contains('%') => {
                let framed = fmt.starts_with(r"\n") && fmt.ends_with(r"\n");
                let terminated = fmt.ends_with(r"\n");
                (fmt.clone(), framed, terminated)
            }
            _ => return false,
        },
        _ => return false,
    };
    let normalized = raw_heading.replace(r"\n", "\n");
    let heading = normalized.trim();
    if heading.is_empty() || heading.contains(['\r', '\n', '\\']) {
        return false;
    }
    for border in ["---", "===", "###"] {
        if heading.starts_with(border) && heading.ends_with(border) {
            return true;
        }
    }
    if allow_success_marker && is_success_marker(heading) {
        return true;
    }
    if allow_plain_title && is_plain_heading(heading) {
        return true;
    }
    heading
        .strip_suffix(':')
        .is_some_and(|label| !label.trim().is_empty())
}

fn is_decorative_section_label_step(step: &str, next: Option<&str>) -> bool {
    let Some(next) = next else {
        return false;
    };
    let Some(argv) = literal_command_words(step) else {
        return false;
    };
    let Some(argv) = unwrap_command_wrappers(&argv) else {
        return false;
    };
    let Some((program, args)) = argv.split_first() else {
        return false;
    };
    let Some(program) = Path::new(program).file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let raw_label = match program {
        "printf" => match args {
            [fmt] => match fmt.strip_suffix(r"\n") {
                Some(label) => label.to_owned(),
                None => return false,
            },
            _ => return false,
        },
        "echo" => {
            let Some(heading) = echo_heading_text(args) else {
                return false;
            };
            let trimmed = heading.replace(r"\n", "\n");
            trimmed.trim().to_owned()
        }
        _ => return false,
    };
    if !is_section_label(&raw_label) {
        return false;
    }
    let Some(next_prog) = leading_command_name(next) else {
        return false;
    };
    let Some(next_prog) = Path::new(&next_prog).file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    !matches!(next_prog, "printf" | "echo" | "mrun")
}

fn is_plain_heading_word(word: &str, upper_only: bool) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if upper_only {
        first.is_ascii_uppercase()
            && word
                .chars()
                .all(|c| c.is_ascii_uppercase() || matches!(c, '/' | '-'))
    } else {
        first.is_ascii_alphabetic()
            && chars.all(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '-'))
    }
}

fn is_plain_heading(heading: &str) -> bool {
    let words: Vec<&str> = heading.split(' ').collect();
    if words.len() == 1 {
        words[0].len() >= 2 && is_plain_heading_word(words[0], true)
    } else {
        words[0]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase())
            && words.iter().all(|w| is_plain_heading_word(w, false))
    }
}

fn is_success_marker(heading: &str) -> bool {
    let Some(prefix) = heading
        .strip_suffix(" checks passed.")
        .or_else(|| heading.strip_suffix(" evidence remains available."))
    else {
        return false;
    };
    let words: Vec<&str> = prefix.split(' ').collect();
    !words.is_empty()
        && words[0]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase())
        && words.iter().all(|w| is_plain_heading_word(w, false))
}

fn is_section_label(label: &str) -> bool {
    if label.contains(['\r', '\n', '\\']) || !label.chars().any(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    let words: Vec<&str> = label.split(' ').collect();
    words.len() >= 2
        && words.iter().all(|word| {
            let mut chars = word.chars();
            chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
                && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-'))
        })
}

fn plain_read_targets(paths: &[String]) -> Vec<CommandReadTarget> {
    paths
        .iter()
        .map(|path| CommandReadTarget {
            path: path.clone(),
            ranges: Vec::new(),
        })
        .collect()
}

fn skill_names_from_paths(paths: &[String]) -> Option<Vec<String>> {
    paths
        .iter()
        .map(|arg| {
            let path = Path::new(arg);
            (path.file_name()?.to_str()? == "SKILL.md")
                .then_some(path.parent()?.file_name()?.to_str()?.to_owned())
        })
        .collect()
}

// Unwraps transparent execution wrappers (mrun, timeout, env) so wrapped
// commands receive the same semantic classification as direct invocations.
fn unwrap_command_wrappers(mut argv: &[String]) -> Option<&[String]> {
    loop {
        let (program, args) = argv.split_first()?;
        let name = Path::new(program).file_name()?.to_str()?;
        match name {
            "mrun" => {
                let mut idx = 0;
                while idx < args.len() {
                    let arg = args[idx].as_str();
                    if arg == "--" {
                        idx += 1;
                        break;
                    }
                    if matches!(arg, "-n" | "--max-lines" | "--max-tokens" | "-t") {
                        idx += 2;
                        continue;
                    }
                    if arg.starts_with('-') {
                        idx += 1;
                        continue;
                    }
                    break;
                }
                if idx >= args.len() {
                    return Some(argv);
                }
                argv = &args[idx..];
            }
            "timeout" => {
                let mut idx = 0;
                while idx < args.len() {
                    let arg = args[idx].as_str();
                    if arg == "--" {
                        idx += 1;
                        break;
                    }
                    if matches!(arg, "-k" | "--kill-after" | "-s" | "--signal") {
                        idx += 2;
                        continue;
                    }
                    if arg.starts_with('-') {
                        idx += 1;
                        continue;
                    }
                    break;
                }
                // Skip the required duration operand before the wrapped command.
                idx += 1;
                if idx >= args.len() {
                    return Some(argv);
                }
                argv = &args[idx..];
            }
            "env" => {
                let mut idx = 0;
                while idx < args.len() {
                    let arg = args[idx].as_str();
                    if arg == "--" {
                        idx += 1;
                        break;
                    }
                    if matches!(arg, "-u" | "--unset") {
                        idx += 2;
                        continue;
                    }
                    if arg == "-"
                        || (arg.starts_with("-u") && arg.len() > 2)
                        || arg.starts_with("--unset=")
                        || matches!(arg, "--ignore-environment" | "--null" | "--debug")
                        || arg.strip_prefix('-').is_some_and(|flags| {
                            !flags.is_empty()
                                && flags.chars().all(|ch| matches!(ch, 'i' | '0' | 'v'))
                        })
                    {
                        idx += 1;
                        continue;
                    }
                    if arg.starts_with('-') {
                        return Some(argv);
                    }
                    if arg.contains('=') && !arg.starts_with('=') {
                        idx += 1;
                        continue;
                    }
                    break;
                }
                if idx >= args.len() {
                    return Some(argv);
                }
                argv = &args[idx..];
            }
            _ => return Some(argv),
        }
    }
}

// Keep Mekugi presentation labels out of stock command parsing and approvals.
fn authored_command_step(argv: &[String]) -> Option<StepClassification> {
    use CommandStepKind::*;

    let argv = unwrap_command_wrappers(argv)?;
    let (program, args) = argv.split_first()?;
    let program = Path::new(program).file_name()?.to_str()?;
    match (program, args) {
        ("skills-mgr", [verb, name, rest @ ..]) if verb == "get" && rest.len() <= 1 => {
            let detail = match rest {
                [range] => format!("{name} {range}"),
                _ => name.clone(),
            };
            let targets = vec![CommandReadTarget {
                path: detail.clone(),
                ranges: Vec::new(),
            }];
            Some((
                Skill,
                (!detail.is_empty()).then_some(detail),
                Some(CommandStepDetail::Reads {
                    targets,
                    non_file: true,
                }),
            ))
        }
        ("skills-mgr", [verb, name, ..]) if verb == "run" => {
            Some((Skill, (!name.is_empty()).then_some(name.clone()), None))
        }
        ("fs.readFile", [_, ..]) => {
            let paths: Vec<String> = args.iter().filter(|arg| !arg.is_empty()).cloned().collect();
            if paths.is_empty() {
                return None;
            }
            let targets = plain_read_targets(&paths);
            Some((
                CommandStepKind::Read,
                Some(shlex_join(&paths)),
                Some(CommandStepDetail::Reads {
                    targets,
                    non_file: false,
                }),
            ))
        }
        ("cat", [_, ..]) => cat_command_step(args),
        ("mcat", [_, ..]) => mcat_command_step(args),
        ("head" | "tail", [_, ..]) => head_tail_command_step(args),
        ("nl", [flag, path]) if flag == "-ba" && !path.is_empty() && !path.starts_with('-') => {
            let targets = plain_read_targets(std::slice::from_ref(path));
            Some((
                Read,
                Some(path.clone()),
                Some(CommandStepDetail::Reads {
                    targets,
                    non_file: false,
                }),
            ))
        }
        ("sed", args) => sed_command_step(args),
        ("ls", args) => ls_command_step(args),
        ("rg" | "grep", args) => search_command_step(program, args),
        ("find", args) => find_command_step(args),
        ("mfinspect" | "inspect_file", args) => inspect_command_step(program, args),
        ("command", [flag, name]) if flag == "-v" && !name.is_empty() && !name.starts_with('-') => {
            let targets = vec![CommandReadTarget {
                path: name.clone(),
                ranges: Vec::new(),
            }];
            Some((
                Inspect,
                Some(name.clone()),
                Some(CommandStepDetail::Reads {
                    targets,
                    non_file: true,
                }),
            ))
        }
        ("msymbol", args) => {
            let args = match args {
                [flag, _, rest @ ..] if flag == "--workspace" => rest,
                _ => args,
            };
            let args = match args {
                [flag, rest @ ..] if flag == "--" => rest,
                _ => args,
            };
            match args {
                [mode, rest @ ..] if rest.len() >= 2 && mode == "refs" => {
                    let subject = shlex_join(rest);
                    Some((
                        Search,
                        (!subject.is_empty()).then_some(subject.clone()),
                        Some(CommandStepDetail::Search {
                            query: subject,
                            targets: Vec::new(),
                            exit_one_is_no_match: false,
                        }),
                    ))
                }
                [mode, rest @ ..] if rest.len() >= 2 && mode == "def" => {
                    let subject = shlex_join(rest);
                    let targets = vec![CommandReadTarget {
                        path: subject.clone(),
                        ranges: Vec::new(),
                    }];
                    Some((
                        Read,
                        (!subject.is_empty()).then_some(subject),
                        Some(CommandStepDetail::Reads {
                            targets,
                            non_file: true,
                        }),
                    ))
                }
                _ => None,
            }
        }
        ("git", args) => {
            let mut args = args.iter();
            let kind = loop {
                match args.next()?.as_str() {
                    "-C" | "-c" | "--git-dir" | "--work-tree" => {
                        args.next()?;
                    }
                    "--no-pager" | "--paginate" | "--literal-pathspecs" => {}
                    arg if arg.starts_with("--git-dir=") || arg.starts_with("--work-tree=") => {}
                    "add" => break Stage,
                    "commit" => break Commit,
                    _ => return None,
                }
            };
            let args = args.as_slice();
            let subject = match (kind, args) {
                (Commit, [flag, message]) if flag == "-m" || flag == "--message" => message.clone(),
                _ => shlex_join(args),
            };
            Some((kind, (!subject.is_empty()).then_some(subject), None))
        }
        _ => None,
    }
}

fn cat_command_step(args: &[String]) -> Option<StepClassification> {
    let mut operands = Vec::new();
    let mut options = true;
    for arg in args {
        match arg.as_str() {
            "--" if options => options = false,
            arg if options && arg.starts_with('-') => return None,
            "" => return None,
            _ => operands.push(arg.clone()),
        }
    }
    if operands.is_empty() {
        return None;
    }
    if let Some(skills) = skill_names_from_paths(&operands) {
        let targets = plain_read_targets(&skills);
        Some((
            CommandStepKind::Skill,
            Some(shlex_join(&skills)),
            Some(CommandStepDetail::Reads {
                targets,
                non_file: true,
            }),
        ))
    } else {
        let targets = plain_read_targets(&operands);
        Some((
            CommandStepKind::Read,
            Some(shlex_join(&operands)),
            Some(CommandStepDetail::Reads {
                targets,
                non_file: false,
            }),
        ))
    }
}

fn mcat_command_step(args: &[String]) -> Option<StepClassification> {
    let mut operands = Vec::new();
    let mut iter = args.iter();
    let mut options = true;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--" if options => options = false,
            "-n" | "--max-tokens" if options => {
                iter.next()?;
            }
            arg if options && arg.starts_with("--max-tokens=") => {}
            "--number" | "--tail" if options => {}
            arg if options && arg.starts_with('-') => return None,
            "" => return None,
            _ => operands.push(arg.clone()),
        }
    }
    if operands.is_empty() {
        return None;
    }
    let mut targets: Vec<CommandReadTarget> = Vec::new();
    let mut subject_tokens = Vec::new();
    for operand in &operands {
        if let Some(range) = parse_mcat_line_range(operand) {
            let last = targets.last_mut()?;
            last.ranges.push(range.clone());
            subject_tokens.push(range);
            continue;
        }
        targets.push(CommandReadTarget {
            path: operand.clone(),
            ranges: Vec::new(),
        });
        subject_tokens.push(operand.clone());
    }
    let paths: Vec<String> = targets.iter().map(|t| t.path.clone()).collect();
    if let Some(skills) = skill_names_from_paths(&paths) {
        let skill_targets: Vec<CommandReadTarget> = skills
            .iter()
            .zip(targets)
            .map(|(name, mut target)| {
                target.path = name.clone();
                target
            })
            .collect();
        Some((
            CommandStepKind::Skill,
            Some(shlex_join(&skills)),
            Some(CommandStepDetail::Reads {
                targets: skill_targets,
                non_file: true,
            }),
        ))
    } else {
        Some((
            CommandStepKind::Read,
            Some(shlex_join(&subject_tokens)),
            Some(CommandStepDetail::Reads {
                targets,
                non_file: false,
            }),
        ))
    }
}

fn parse_mcat_line_range(operand: &str) -> Option<String> {
    let (start_str, end_str) = operand
        .split_once(':')
        .or_else(|| operand.split_once('-'))?;
    if start_str.is_empty()
        || end_str.is_empty()
        || !start_str.bytes().all(|b| b.is_ascii_digit())
        || !end_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let start: u64 = start_str.parse().ok()?;
    let end: u64 = end_str.parse().ok()?;
    (start <= end).then(|| format!("{start}:{end}"))
}

fn head_tail_command_step(args: &[String]) -> Option<StepClassification> {
    let mut idx = 0;
    if idx >= args.len() {
        return None;
    }
    if args[idx] == "-n" {
        idx += 1;
        let bound = args.get(idx)?;
        if bound.is_empty() || !bound.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        bound.parse::<u64>().ok()?;
        idx += 1;
    } else if let Some(rest) = args[idx].strip_prefix("-n")
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        rest.parse::<u64>().ok()?;
        idx += 1;
    } else if let Some(rest) = args[idx].strip_prefix('-')
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        rest.parse::<u64>().ok()?;
        idx += 1;
    } else {
        return None;
    }
    let mut paths = Vec::new();
    for arg in &args[idx..] {
        if arg.is_empty() || arg.starts_with('-') {
            return None;
        }
        paths.push(arg.clone());
    }
    if paths.is_empty() {
        return None;
    }
    let targets = plain_read_targets(&paths);
    Some((
        CommandStepKind::Read,
        Some(shlex_join(&paths)),
        Some(CommandStepDetail::Reads {
            targets,
            non_file: false,
        }),
    ))
}

fn sed_command_step(args: &[String]) -> Option<StepClassification> {
    let [flag, program, path] = args else {
        return None;
    };
    if flag != "-n" || path.is_empty() || path.starts_with('-') {
        return None;
    }
    let ranges = parse_sed_print_spans(program)?;
    let mut subject_tokens = vec![path.clone()];
    subject_tokens.extend(ranges.iter().cloned());
    Some((
        CommandStepKind::Read,
        Some(shlex_join(&subject_tokens)),
        Some(CommandStepDetail::Reads {
            targets: vec![CommandReadTarget {
                path: path.clone(),
                ranges,
            }],
            non_file: false,
        }),
    ))
}

fn parse_sed_print_spans(program: &str) -> Option<Vec<String>> {
    let mut ranges = Vec::new();
    for part in program.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let body = part.strip_suffix('p')?;
        let (start, end) = if let Some((s, e)) = body.split_once(',') {
            (parse_positive_u64(s)?, parse_positive_u64(e)?)
        } else {
            let line = parse_positive_u64(body)?;
            (line, line)
        };
        if start > end {
            return None;
        }
        ranges.push(format!("{start}:{end}"));
    }
    (!ranges.is_empty()).then_some(ranges)
}

fn parse_positive_u64(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u64 = text.parse().ok()?;
    (n > 0).then_some(n)
}

fn inspect_command_step(program: &str, args: &[String]) -> Option<StepClassification> {
    let mut options = true;
    let mut operands = Vec::new();
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        if options && arg == "--" {
            options = false;
            idx += 1;
            continue;
        }
        if options && arg.starts_with('-') {
            let (name, inline) = match arg.split_once('=') {
                Some((n, _)) => (n, true),
                None => (arg.as_str(), false),
            };
            if name == "--json" && !inline {
                idx += 1;
                continue;
            }
            if program == "inspect_file" && name == "--max-tokens" {
                if !inline {
                    idx += 1;
                    if idx >= args.len() {
                        return None;
                    }
                }
                idx += 1;
                continue;
            }
            return None;
        }
        if arg.is_empty() {
            return None;
        }
        operands.push(arg.clone());
        idx += 1;
    }
    if operands.is_empty() {
        return None;
    }
    let targets = plain_read_targets(&operands);
    Some((
        CommandStepKind::Inspect,
        Some(shlex_join(&operands)),
        Some(CommandStepDetail::Reads {
            targets,
            non_file: false,
        }),
    ))
}

fn ls_command_step(args: &[String]) -> Option<StepClassification> {
    const VALUED_LONG: &[&str] = &[
        "--block-size",
        "--format",
        "--hide",
        "--ignore",
        "--indicator-style",
        "--quoting-style",
        "--sort",
        "--tabsize",
        "--time",
        "--time-style",
        "--width",
    ];
    let mut operands = Vec::new();
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        if arg == "--" {
            operands.extend(args[idx + 1..].iter().cloned());
            break;
        }
        if arg == "-" || !arg.starts_with('-') {
            operands.push(arg.clone());
            idx += 1;
            continue;
        }
        if arg.starts_with("--") {
            if arg.contains('=') {
                idx += 1;
                continue;
            }
            if VALUED_LONG.contains(&arg.as_str()) {
                idx += 2;
                continue;
            }
            if VALUED_LONG.iter().any(|opt| opt.starts_with(arg.as_str())) {
                return None;
            }
            idx += 1;
            continue;
        }
        let cluster = &arg[1..];
        if let Some(pos) = cluster.find(['I', 'T', 'w'])
            && pos == cluster.len() - 1
        {
            idx += 2;
            continue;
        }
        idx += 1;
    }
    if operands.is_empty() {
        operands.push(".".to_owned());
    }
    let targets = plain_read_targets(&operands);
    Some((
        CommandStepKind::List,
        Some(shlex_join(&operands)),
        Some(CommandStepDetail::Reads {
            targets,
            non_file: false,
        }),
    ))
}

fn find_command_step(args: &[String]) -> Option<StepClassification> {
    if args.is_empty() {
        return None;
    }
    for arg in args {
        if matches!(
            arg.as_str(),
            "-delete"
                | "-exec"
                | "-execdir"
                | "-ok"
                | "-okdir"
                | "-fprint"
                | "-fprint0"
                | "-fprintf"
                | "-fls"
        ) {
            return Some((CommandStepKind::Run, None, None));
        }
    }
    let query = shlex_join(args);
    Some((
        CommandStepKind::Search,
        Some(query.clone()),
        Some(CommandStepDetail::Search {
            query,
            targets: Vec::new(),
            exit_one_is_no_match: false,
        }),
    ))
}

enum SearchFlagKind {
    Switch,
    OptionValue,
    PatternValue,
    ListFiles,
}

fn search_flag_kind(program: &str, flag: &str) -> Option<SearchFlagKind> {
    use SearchFlagKind::*;
    match flag {
        "--files" if program == "rg" => Some(ListFiles),
        "-E" | "-r" | "-T" | "--color" | "--colour" => {
            Some(if program == "rg" { OptionValue } else { Switch })
        }
        "-e" | "--regexp" | "-f" | "--file" => Some(PatternValue),
        "-g"
        | "--glob"
        | "--iglob"
        | "-t"
        | "--type"
        | "--type-not"
        | "--type-add"
        | "--type-clear"
        | "-m"
        | "--max-count"
        | "-A"
        | "--after-context"
        | "-B"
        | "--before-context"
        | "-C"
        | "--context"
        | "--max-depth"
        | "--max-filesize"
        | "--encoding"
        | "--engine"
        | "--threads"
        | "-j"
        | "--sort"
        | "--sortr"
        | "--colors"
        | "--path-separator"
        | "--context-separator"
        | "--include"
        | "--exclude"
        | "--exclude-dir"
        | "--exclude-from"
        | "--label"
        | "-d"
        | "--directories"
        | "-D"
        | "--devices"
        | "--replace"
        | "--pre"
        | "--pre-glob"
        | "--ignore-file"
        | "--binary-files"
        | "-M"
        | "--max-columns" => Some(OptionValue),
        "-n"
        | "-N"
        | "-F"
        | "-G"
        | "-P"
        | "-i"
        | "-s"
        | "-S"
        | "-w"
        | "-x"
        | "-v"
        | "-l"
        | "-L"
        | "-c"
        | "-o"
        | "-q"
        | "-a"
        | "-b"
        | "-H"
        | "-h"
        | "-I"
        | "-U"
        | "-u"
        | "-z"
        | "-Z"
        | "-R"
        | "--line-number"
        | "--no-line-number"
        | "--fixed-strings"
        | "--ignore-case"
        | "--smart-case"
        | "--case-sensitive"
        | "--word-regexp"
        | "--line-regexp"
        | "--invert-match"
        | "--files-with-matches"
        | "--files-without-match"
        | "--count"
        | "--count-matches"
        | "--only-matching"
        | "--quiet"
        | "--text"
        | "--byte-offset"
        | "--with-filename"
        | "--no-filename"
        | "--hidden"
        | "--no-ignore"
        | "--no-ignore-vcs"
        | "--no-ignore-parent"
        | "--no-ignore-global"
        | "--no-messages"
        | "--no-heading"
        | "--heading"
        | "--no-config"
        | "--follow"
        | "--pcre2"
        | "--multiline"
        | "--multiline-dotall"
        | "--null"
        | "--null-data"
        | "--json"
        | "--stats"
        | "--trim"
        | "--vimgrep"
        | "--column"
        | "--recursive"
        | "--dereference-recursive"
        | "--extended-regexp"
        | "--basic-regexp"
        | "--perl-regexp" => Some(Switch),
        _ => None,
    }
}

fn search_command_step(program: &str, args: &[String]) -> Option<StepClassification> {
    let mut queries = Vec::new();
    let mut paths = Vec::new();
    let mut files = false;
    let mut explicit = false;
    let mut options_ended = false;
    let mut idx = 0;
    while idx < args.len() {
        let mut arg = args[idx].as_str();
        if !options_ended && arg == "--" {
            options_ended = true;
            idx += 1;
            continue;
        }
        if !options_ended && arg.starts_with('-') && arg != "-" {
            let mut next_arg: String;
            while !arg.is_empty() {
                let (flag, attached_value, remainder) = if arg.starts_with("--") {
                    match arg.split_once('=') {
                        Some((f, v)) => (f, Some(v), ""),
                        None => (arg, None, ""),
                    }
                } else {
                    let mut chars = arg.chars();
                    let dash = chars.next()?;
                    let short = chars.next()?;
                    let flag_len = dash.len_utf8() + short.len_utf8();
                    let rem = &arg[flag_len..];
                    (&arg[..flag_len], (!rem.is_empty()).then_some(rem), rem)
                };
                let kind = search_flag_kind(program, flag)?;
                match kind {
                    SearchFlagKind::Switch | SearchFlagKind::ListFiles => {
                        files = files || matches!(kind, SearchFlagKind::ListFiles);
                        if remainder.is_empty() {
                            arg = "";
                        } else {
                            next_arg = format!("-{remainder}");
                            arg = next_arg.as_str();
                        }
                    }
                    SearchFlagKind::OptionValue | SearchFlagKind::PatternValue => {
                        let value = if let Some(val) = attached_value {
                            val
                        } else {
                            idx += 1;
                            args.get(idx)?.as_str()
                        };
                        if matches!(kind, SearchFlagKind::PatternValue) {
                            explicit = true;
                            queries.push(value.to_owned());
                        }
                        arg = "";
                    }
                }
            }
            idx += 1;
            continue;
        }
        paths.push(arg.to_owned());
        idx += 1;
    }
    if files {
        if paths.is_empty() {
            paths.push(".".to_owned());
        }
        let targets = plain_read_targets(&paths);
        return Some((
            CommandStepKind::List,
            Some(shlex_join(&paths)),
            Some(CommandStepDetail::Reads {
                targets,
                non_file: false,
            }),
        ));
    }
    if !explicit && !paths.is_empty() {
        queries.push(paths.remove(0));
    }
    if queries.is_empty() {
        return None;
    }
    let query = queries.join(" | ");
    let mut subject_parts = vec![query.clone()];
    subject_parts.extend(paths.iter().cloned());
    Some((
        CommandStepKind::Search,
        Some(shlex_join(&subject_parts)),
        Some(CommandStepDetail::Search {
            query,
            targets: paths,
            exit_one_is_no_match: true,
        }),
    ))
}

fn shell_step(script: &str) -> StepClassification {
    if let Some(argv) = display_command_words(script, |words| {
        unwrap_command_wrappers(words)
            .and_then(|argv| argv.first())
            .is_some_and(|program| Path::new(program).ends_with("mcat"))
    }) && let Some(step) = authored_command_step(&argv)
    {
        return step;
    }
    parsed_step(&parse_shell_script(script), script)
}

fn parsed_step(actions: &[ParsedCommand], script: &str) -> StepClassification {
    use CommandStepKind::*;

    let mut kind = None;
    let mut subjects = Vec::new();
    let mut read_targets = Vec::new();
    let mut search_detail: Option<(String, Vec<String>)> = None;
    for action in actions {
        let (next, subject) = match action {
            ParsedCommand::Read { path, .. } => {
                let p = path.to_string_lossy().into_owned();
                if !p.is_empty() && !read_targets.iter().any(|t: &CommandReadTarget| t.path == p) {
                    read_targets.push(CommandReadTarget {
                        path: p.clone(),
                        ranges: Vec::new(),
                    });
                }
                (Read, p)
            }
            ParsedCommand::Search { query, path, .. } => {
                if let Some(q) = query {
                    let entry = search_detail.get_or_insert_with(|| (q.clone(), Vec::new()));
                    if let Some(p) = path
                        && !entry.1.contains(p)
                    {
                        entry.1.push(p.clone());
                    }
                }
                (
                    Search,
                    shlex_join(&query.iter().chain(path).cloned().collect::<Vec<_>>()),
                )
            }
            ParsedCommand::ListFiles { path, .. } => {
                let p: String = path.as_deref().unwrap_or(".").into();
                if !read_targets.iter().any(|t| t.path == p) {
                    read_targets.push(CommandReadTarget {
                        path: p.clone(),
                        ranges: Vec::new(),
                    });
                }
                (List, p)
            }
            ParsedCommand::Unknown { .. } => return (Run, None, None),
        };
        if kind.is_some_and(|kind| kind != next) {
            return (Run, None, None);
        }
        kind = Some(next);
        if !subject.is_empty() && !subjects.contains(&subject) {
            subjects.push(subject);
        }
    }
    let kind = kind.unwrap_or(Run);
    let detail = match kind {
        Read | List | Inspect | Skill if !read_targets.is_empty() => {
            Some(CommandStepDetail::Reads {
                targets: read_targets,
                non_file: kind == Skill,
            })
        }
        Search => search_detail.map(|(query, targets)| CommandStepDetail::Search {
            query,
            targets,
            exit_one_is_no_match: search_exit_one_is_no_match(script),
        }),
        _ => None,
    };
    (
        kind,
        (!subjects.is_empty()).then(|| subjects.join(", ")),
        detail,
    )
}

pub(crate) fn review_output_text(output: Option<&ReviewOutputEvent>) -> String {
    output
        .map(render_review_output_text)
        .unwrap_or_else(|| REVIEW_FALLBACK_MESSAGE.to_string())
}

pub fn build_file_change_approval_request_item(
    payload: &ApplyPatchApprovalRequestEvent,
) -> ThreadItemPayload {
    ThreadItemPayload::FileChange {
        id: payload.call_id.clone(),
        changes: convert_patch_changes(&payload.changes),
        status: PatchApplyStatus::InProgress,
    }
}

pub fn build_file_change_begin_item(payload: &PatchApplyBeginEvent) -> ThreadItemPayload {
    ThreadItemPayload::FileChange {
        id: payload.call_id.clone(),
        changes: convert_patch_changes(&payload.changes),
        status: PatchApplyStatus::InProgress,
    }
}

pub fn build_file_change_end_item(payload: &PatchApplyEndEvent) -> ThreadItemPayload {
    ThreadItemPayload::FileChange {
        id: payload.call_id.clone(),
        changes: convert_patch_changes(&payload.changes),
        status: (&payload.status).into(),
    }
}

pub fn build_command_execution_begin_item(payload: &ExecCommandBeginEvent) -> ThreadItemPayload {
    let mut presentation = CommandExecutionPresentation::from_raw(
        &payload.command,
        &payload.parsed_cmd,
        &payload.cwd,
        None,
        "",
    );
    let source: CommandExecutionSource = payload.source.into();
    let status = CommandExecutionStatus::InProgress;
    if let Some(display) = presentation.display.as_mut() {
        display.apply_item_context(source, &status);
    }
    ThreadItemPayload::CommandExecution {
        model_context: None,
        sandbox_type: None,
        id: payload.call_id.clone(),
        plugin_id: payload.plugin_id.clone(),
        script_path: payload.script_path.clone(),
        command: presentation.command,
        cwd: payload.cwd.clone().into(),
        process_id: payload.process_id.clone(),
        source,
        status,
        display: presentation.display,
        command_actions: presentation.command_actions,
        aggregated_output: None,
        exit_code: None,
        duration_ms: None,
    }
}

pub fn build_command_execution_end_item(payload: &ExecCommandEndEvent) -> ThreadItemPayload {
    let aggregated_output = if payload.aggregated_output.is_empty() {
        None
    } else {
        Some(payload.aggregated_output.clone())
    };
    let duration_ms = i64::try_from(payload.duration.as_millis()).unwrap_or(i64::MAX);
    let mut presentation = CommandExecutionPresentation::from_raw(
        &payload.command,
        &payload.parsed_cmd,
        &payload.cwd,
        Some(payload.exit_code),
        &payload.aggregated_output,
    );
    let source: CommandExecutionSource = payload.source.into();
    let status: CommandExecutionStatus = (&payload.status).into();
    if let Some(display) = presentation.display.as_mut() {
        display.apply_item_context(source, &status);
    }

    ThreadItemPayload::CommandExecution {
        model_context: None,
        sandbox_type: None,
        id: payload.call_id.clone(),
        plugin_id: payload.plugin_id.clone(),
        script_path: payload.script_path.clone(),
        command: presentation.command,
        cwd: payload.cwd.clone().into(),
        process_id: payload.process_id.clone(),
        source,
        status,
        display: presentation.display,
        command_actions: presentation.command_actions,
        aggregated_output,
        exit_code: Some(payload.exit_code),
        duration_ms: Some(duration_ms),
    }
}

fn command_actions_for_path_uri(parsed_cmd: &[ParsedCommand], cwd: &PathUri) -> Vec<CommandAction> {
    parsed_cmd
        .iter()
        .cloned()
        .filter_map(|parsed| match parsed {
            ParsedCommand::Read { cmd, name, path } => {
                // Resolve against the executor's URI, not the app-server's filesystem. POSIX
                // non-UTF-8 paths are percent-encoded, not opaque. Expanding `~` or resolving a
                // genuinely opaque cwd would require executor-native state unavailable here.
                match cwd.join(path.to_string_lossy().as_ref()) {
                    Ok(path) => Some(CommandAction::Read {
                        command: redact_secrets(cmd),
                        name,
                        path: path.into(),
                    }),
                    Err(error) => {
                        warn!(
                            command = cmd,
                            %cwd,
                            file_path = %path.display(),
                            %error,
                            "omitting read action: invalid file path or cwd"
                        );
                        None
                    }
                }
            }
            ParsedCommand::ListFiles { cmd, path } => Some(CommandAction::ListFiles {
                command: redact_secrets(cmd),
                path,
            }),
            ParsedCommand::Search { cmd, query, path } => Some(CommandAction::Search {
                command: redact_secrets(cmd),
                query: query.map(redact_secrets),
                path,
            }),
            ParsedCommand::Unknown { cmd } => Some(CommandAction::Unknown {
                command: redact_secrets(cmd),
            }),
        })
        .collect()
}

/// Build a guardian-derived [`ThreadItem`].
///
/// Currently this only synthesizes [`ThreadItem::CommandExecution`] for
/// [`GuardianAssessmentAction::Command`] and [`GuardianAssessmentAction::Execve`].
/// Stdin reviews are child approvals and must not change the parent item lifecycle.
pub fn build_item_from_guardian_event(
    assessment: &GuardianAssessmentEvent,
    status: CommandExecutionStatus,
) -> Option<ThreadItemPayload> {
    match &assessment.action {
        GuardianAssessmentAction::Command { command, cwd, .. } => {
            let id = assessment.target_item_id.as_ref()?;
            let command = command.clone();
            let command_actions = vec![CommandAction::Unknown {
                command: command.clone(),
            }];
            Some(ThreadItemPayload::CommandExecution {
                id: id.clone(),
                model_context: assessment.model_context.clone(),
                sandbox_type: None,
                plugin_id: assessment.plugin_id.clone(),
                script_path: assessment.script_path.clone(),
                command,
                cwd: cwd.clone(),
                process_id: None,
                source: CommandExecutionSource::Agent,
                status,
                display: None,
                command_actions,
                aggregated_output: None,
                exit_code: None,
                duration_ms: None,
            })
        }
        GuardianAssessmentAction::Execve {
            program, argv, cwd, ..
        } => {
            let id = assessment.target_item_id.as_ref()?;
            let argv = if argv.is_empty() {
                vec![program.clone()]
            } else {
                std::iter::once(program.clone())
                    .chain(argv.iter().skip(1).cloned())
                    .collect::<Vec<_>>()
            };
            let command = shlex_join(&argv);
            let parsed_cmd = parse_command(&argv);
            let command_actions = if parsed_cmd.is_empty() {
                vec![CommandAction::Unknown {
                    command: command.clone(),
                }]
            } else {
                parsed_cmd
                    .into_iter()
                    .map(|parsed| CommandAction::from_core_with_cwd(parsed, cwd))
                    .collect()
            };
            Some(ThreadItemPayload::CommandExecution {
                id: id.clone(),
                model_context: assessment.model_context.clone(),
                sandbox_type: None,
                plugin_id: assessment.plugin_id.clone(),
                script_path: assessment.script_path.clone(),
                command,
                cwd: cwd.clone().into(),
                process_id: None,
                source: CommandExecutionSource::Agent,
                status,
                display: command_display(&argv, Some(&PathUri::from(cwd.clone())), None, ""),
                command_actions,
                aggregated_output: None,
                exit_code: None,
                duration_ms: None,
            })
        }
        GuardianAssessmentAction::WriteStdin { .. }
        | GuardianAssessmentAction::ApplyPatch { .. }
        | GuardianAssessmentAction::NetworkAccess { .. }
        | GuardianAssessmentAction::McpToolCall { .. }
        | GuardianAssessmentAction::RequestPermissions { .. } => None,
    }
}

pub fn guardian_auto_approval_review_notification(
    conversation_id: &ThreadId,
    event_turn_id: &str,
    assessment: &GuardianAssessmentEvent,
) -> ServerNotification {
    let turn_id = if assessment.turn_id.is_empty() {
        event_turn_id.to_string()
    } else {
        assessment.turn_id.clone()
    };
    let review = GuardianApprovalReview {
        status: match assessment.status {
            codex_protocol::protocol::GuardianAssessmentStatus::InProgress => {
                GuardianApprovalReviewStatus::InProgress
            }
            codex_protocol::protocol::GuardianAssessmentStatus::Approved => {
                GuardianApprovalReviewStatus::Approved
            }
            codex_protocol::protocol::GuardianAssessmentStatus::Denied => {
                GuardianApprovalReviewStatus::Denied
            }
            codex_protocol::protocol::GuardianAssessmentStatus::TimedOut => {
                GuardianApprovalReviewStatus::TimedOut
            }
            codex_protocol::protocol::GuardianAssessmentStatus::Aborted => {
                GuardianApprovalReviewStatus::Aborted
            }
        },
        risk_level: assessment.risk_level.map(Into::into),
        user_authorization: assessment.user_authorization.map(Into::into),
        rationale: assessment.rationale.clone(),
    };
    let action = assessment.action.clone().into();
    match assessment.status {
        codex_protocol::protocol::GuardianAssessmentStatus::InProgress => {
            ServerNotification::ItemGuardianApprovalReviewStarted(
                ItemGuardianApprovalReviewStartedNotification {
                    thread_id: conversation_id.to_string(),
                    turn_id,
                    review_id: assessment.id.clone(),
                    started_at_ms: assessment.started_at_ms,
                    target_item_id: assessment.target_item_id.clone(),
                    review,
                    action,
                },
            )
        }
        codex_protocol::protocol::GuardianAssessmentStatus::Approved
        | codex_protocol::protocol::GuardianAssessmentStatus::Denied
        | codex_protocol::protocol::GuardianAssessmentStatus::TimedOut
        | codex_protocol::protocol::GuardianAssessmentStatus::Aborted => {
            ServerNotification::ItemGuardianApprovalReviewCompleted(
                ItemGuardianApprovalReviewCompletedNotification {
                    thread_id: conversation_id.to_string(),
                    turn_id,
                    review_id: assessment.id.clone(),
                    started_at_ms: assessment.started_at_ms,
                    completed_at_ms: assessment
                        .completed_at_ms
                        .unwrap_or(assessment.started_at_ms),
                    target_item_id: assessment.target_item_id.clone(),
                    decision_source: assessment
                        .decision_source
                        .map(AutoReviewDecisionSource::from)
                        .unwrap_or(AutoReviewDecisionSource::Agent),
                    review,
                    action,
                },
            )
        }
    }
}

pub fn convert_patch_changes(changes: &HashMap<PathBuf, FileChange>) -> Vec<FileUpdateChange> {
    let mut converted: Vec<FileUpdateChange> = changes
        .iter()
        .map(|(path, change)| FileUpdateChange {
            path: path.to_string_lossy().into_owned(),
            kind: map_patch_change_kind(change),
            diff: format_file_change_diff(change),
        })
        .collect();
    converted.sort_by(|a, b| a.path.cmp(&b.path));
    converted
}

fn map_patch_change_kind(change: &FileChange) -> PatchChangeKind {
    match change {
        FileChange::Add { .. } => PatchChangeKind::Add,
        FileChange::Delete { .. } => PatchChangeKind::Delete,
        FileChange::Update { move_path, .. } => PatchChangeKind::Update {
            move_path: move_path.clone(),
        },
    }
}

fn format_file_change_diff(change: &FileChange) -> String {
    match change {
        FileChange::Add { content } => content.clone(),
        FileChange::Delete { content } => content.clone(),
        FileChange::Update {
            unified_diff,
            move_path,
        } => {
            if let Some(path) = move_path {
                format!("{unified_diff}\n\nMoved to: {}", path.display())
            } else {
                unified_diff.clone()
            }
        }
    }
}

#[cfg(test)]
#[path = "item_builders_tests.rs"]
mod tests;
