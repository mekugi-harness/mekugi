use std::path::Path;

/// Sentinel marking a shell word whose value is only known at runtime.
pub(crate) const DYNAMIC: &str = "\0";

/// Result of unwrapping command-dispatching wrappers (`env`, `command`, `timeout`, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnwrappedCommand {
    pub index: usize,
    pub default_path: bool,
    pub env_cleared_path: bool,
    pub overrides_argv0: bool,
    pub exec_clears_env: bool,
}

fn wrapper_operands(wrapper: &str) -> Option<&'static [&'static str]> {
    match wrapper {
        "env" => Some(&["-u", "--unset", "-C", "--chdir", "-a", "--argv0"]),
        "command" => Some(&[]),
        "exec" => Some(&[]),
        "nohup" => Some(&[]),
        "time" => Some(&[]),
        "builtin" => Some(&[]),
        "timeout" => Some(&["-k", "--kill-after", "-s", "--signal"]),
        "nice" => Some(&["-n", "--adjustment"]),
        "xargs" => Some(&[
            "-a",
            "--arg-file",
            "-d",
            "--delimiter",
            "-E",
            "-I",
            "-L",
            "-n",
            "--max-args",
            "-P",
            "--max-procs",
            "-s",
            "--max-chars",
        ]),
        _ => None,
    }
}

pub(crate) fn basename(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
}

/// Unwraps wrapper commands without confusing option operands with the target executable.
/// Lookup-only invocations (`command -v`, `command -V`) return `None`.
pub(crate) fn command_word(words: &[String]) -> Option<UnwrappedCommand> {
    let mut default_path = false;
    let mut env_cleared_path = false;
    let mut overrides_argv0 = false;
    let mut exec_clears_env = false;
    let mut i = 0;

    while i < words.len() {
        let value = &words[i];
        if value.contains(DYNAMIC) {
            return Some(UnwrappedCommand {
                index: i,
                default_path,
                env_cleared_path,
                overrides_argv0,
                exec_clears_env,
            });
        }
        let wrapper = basename(value);
        let Some(operands) = wrapper_operands(wrapper) else {
            return Some(UnwrappedCommand {
                index: i,
                default_path,
                env_cleared_path,
                overrides_argv0,
                exec_clears_env,
            });
        };
        i += 1;
        let mut options_done = false;
        while i < words.len() {
            let arg = &words[i];
            if wrapper == "env" && !arg.starts_with('-') && arg.contains('=') {
                if arg.starts_with("PATH=") {
                    env_cleared_path = true;
                }
                i += 1;
                continue;
            }
            if arg.contains(DYNAMIC) && wrapper != "timeout" {
                return Some(UnwrappedCommand {
                    index: i,
                    default_path,
                    env_cleared_path,
                    overrides_argv0,
                    exec_clears_env,
                });
            }
            if !options_done && arg == "--" {
                i += 1;
                if wrapper != "env" {
                    break;
                }
                options_done = true;
                continue;
            }
            if options_done || !arg.starts_with('-') || arg == "-" {
                break;
            }
            if wrapper == "command" && (arg.contains('v') || arg.contains('V')) {
                return None;
            }
            if wrapper == "command" && arg.contains('p') {
                default_path = true;
            }
            let mut takes_operand = operands.contains(&arg.as_str());
            if wrapper == "env" {
                if arg == "--split-string" || arg.starts_with("--split-string=") {
                    return None;
                }
                if arg == "--argv0" || arg.starts_with("--argv0=") {
                    overrides_argv0 = true;
                }
                if arg == "--ignore-environment" || arg == "--unset=PATH" {
                    env_cleared_path = true;
                }
                if arg == "--unset" && words.get(i + 1).is_some_and(|next| next == "PATH") {
                    env_cleared_path = true;
                }
                if let Some(short_flags) = arg.strip_prefix('-')
                    && !short_flags.starts_with('-')
                {
                    for (idx, ch) in short_flags.char_indices() {
                        let rest = &short_flags[idx + ch.len_utf8()..];
                        match ch {
                            'i' => env_cleared_path = true,
                            'S' => return None,
                            'a' => {
                                overrides_argv0 = true;
                                if rest.is_empty() {
                                    takes_operand = true;
                                }
                                break;
                            }
                            'C' => {
                                if rest.is_empty() {
                                    takes_operand = true;
                                }
                                break;
                            }
                            'u' => {
                                if rest.is_empty() {
                                    takes_operand = true;
                                    if words.get(i + 1).is_some_and(|next| next == "PATH") {
                                        env_cleared_path = true;
                                    }
                                } else if rest == "PATH" {
                                    env_cleared_path = true;
                                }
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
            if wrapper == "exec"
                && let Some(flags) = arg.strip_prefix('-')
            {
                let (flags, name) = flags
                    .split_once('a')
                    .map_or((flags, None), |(flags, name)| (flags, Some(name)));
                overrides_argv0 |= name.is_some() || flags.contains('l');
                exec_clears_env |= flags.contains('c');
                takes_operand = name == Some("");
            }
            i += 1;
            if takes_operand {
                i += 1;
            }
        }
        if wrapper == "timeout" {
            i += 1; // Duration operand.
        }
    }
    None
}
