//! Model-visible hook context, attributed by the executor that produced it.

use codex_protocol::models::ContentItemMetadata;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookContext {
    pub name: String,
    pub event: codex_protocol::protocol::HookEventName,
    pub text: String,
    pub metadata: ContentItemMetadata,
}

impl HookContext {
    pub fn event_name(&self) -> &'static str {
        crate::engine::dispatcher::hook_event_name_label(self.event)
    }

    /// Use only the executable or script basename, not the command line.
    pub fn command_name(command: &str) -> String {
        fn word(input: &str) -> (&str, &str) {
            let input = input.trim_start();
            if let Some(quote @ ('\'' | '"')) = input.chars().next() {
                return input[1..].split_once(quote).unwrap_or_default();
            }
            input.split_once(char::is_whitespace).unwrap_or((input, ""))
        }
        let (program, args) = word(command);
        let executable = program.rsplit(['/', '\\']).next().unwrap_or_default();
        let path = match executable {
            "python" | "python3" | "bash" | "sh" | "zsh" | "node" | "bun" => {
                let (script, _) = word(args);
                if script.is_empty() || script.starts_with('-') {
                    program
                } else {
                    script
                }
            }
            _ => program,
        };
        if path.contains('=') {
            return "command".to_string();
        }
        path.rsplit(['/', '\\'])
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or("command")
            .to_owned()
    }

    pub fn harness(
        text: String,
        name: &str,
        event: codex_protocol::protocol::HookEventName,
    ) -> Self {
        Self {
            name: name.to_owned(),
            event,
            text,
            metadata: ContentItemMetadata::harness(),
        }
    }
}
