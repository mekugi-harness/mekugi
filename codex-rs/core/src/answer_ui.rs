use codex_answer_ui::LocalRefResolver;
#[cfg(test)]
use codex_answer_ui::MAX_FIGURE_JSON_BYTES;
use codex_answer_ui::ViewStream;
#[cfg(test)]
pub(crate) use codex_answer_ui::compile_answer;
pub(crate) use codex_answer_ui::compile_answer_with_errors;
use codex_answer_ui::parse_line_range;
use codex_answer_ui::resolve_answer_refs;
use codex_change_history::ChangeHistoryStore;
use codex_change_history::ChangeId;
use codex_change_history::compose_diff;
use codex_protocol::ThreadId;
use codex_protocol::protocol::AgentUiPatch;
use codex_protocol::shell_environment::change_history_path;
use codex_utils_stream_parser::AssistantTextChunk;
use codex_utils_stream_parser::AssistantTextStreamParser;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::time::Instant;

const MAX_RESOLVED_FILE_BYTES: u64 = 256 * 1024;
const MAX_RESOLVED_SNIPPET_BYTES: usize = 16 * 1024;
const MAX_RESOLVED_LINES: usize = 200;

#[derive(Clone, Debug)]
pub(crate) struct CoreRefResolver {
    cwd: PathBuf,
    codex_home: PathBuf,
    thread_id: Option<ThreadId>,
    session_tmp: Option<PathBuf>,
}

impl CoreRefResolver {
    pub(crate) fn new(
        cwd: PathBuf,
        codex_home: PathBuf,
        thread_id: Option<ThreadId>,
        session_tmp: Option<PathBuf>,
    ) -> Self {
        Self {
            cwd,
            codex_home,
            thread_id,
            session_tmp,
        }
    }
}

fn has_raster_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || (bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
}

impl LocalRefResolver for CoreRefResolver {
    fn resolve_change(&self, change_id: &str) -> Option<(String, String)> {
        let thread_id = self.thread_id?;
        let id: ChangeId = change_id.trim().parse().ok()?;
        let dir = change_history_path(&self.codex_home, thread_id.into());
        let store = ChangeHistoryStore::open_existing(dir).ok()?;
        let record = store.get_record(&id).ok()?;
        let diffs = compose_diff(&store, &[record], &[]).ok()?;
        if diffs.is_empty() {
            return None;
        }
        let title = if diffs.len() == 1 {
            diffs[0].stats.rel_path.clone()
        } else {
            format!("{change_id} ({} files)", diffs.len())
        };
        let mut combined = String::new();
        for item in &diffs {
            if !combined.is_empty() {
                combined.push('\n');
            }
            if combined.len() + item.unified_diff.len() > MAX_RESOLVED_SNIPPET_BYTES {
                break;
            }
            combined.push_str(&item.unified_diff);
        }
        (!combined.is_empty()).then_some((title, combined))
    }

    fn resolve_file(&self, path: &str, lines: Option<&str>) -> Option<(String, String)> {
        let canon_cwd = std::fs::canonicalize(&self.cwd).ok()?;
        let candidate = if Path::new(path).is_absolute() {
            PathBuf::from(path)
        } else {
            self.cwd.join(path)
        };
        let canon = std::fs::canonicalize(candidate).ok()?;
        if !canon.starts_with(&canon_cwd) {
            return None;
        }
        let meta = std::fs::metadata(&canon).ok()?;
        if !meta.is_file() || meta.len() > MAX_RESOLVED_FILE_BYTES {
            return None;
        }
        let raw = std::fs::read_to_string(&canon).ok()?;
        let all_lines: Vec<&str> = raw.lines().collect();
        let (start, end) = match lines.and_then(parse_line_range) {
            Some((s, e)) => (s, e.min(s.saturating_add(MAX_RESOLVED_LINES - 1))),
            None => (1, all_lines.len().min(MAX_RESOLVED_LINES)),
        };
        if start == 0 || start > all_lines.len() {
            return None;
        }
        let end = end.min(all_lines.len());
        let mut snippet = all_lines[start - 1..end].join("\n");
        if snippet.len() > MAX_RESOLVED_SNIPPET_BYTES {
            let cut = snippet.floor_char_boundary(MAX_RESOLVED_SNIPPET_BYTES);
            snippet.truncate(cut);
        }
        let rel = canon
            .strip_prefix(&canon_cwd)
            .ok()
            .and_then(|p| p.to_str())
            .unwrap_or(path);
        let title = match lines {
            Some(spec) => format!("{rel}:{spec}"),
            None => rel.to_owned(),
        };
        Some((title, snippet))
    }

    fn resolve_image(&self, src: &str) -> Option<String> {
        let trimmed = src.trim();
        let candidate = if let Some(rest) = trimmed
            .strip_prefix("SESSION_TMP/")
            .or_else(|| trimmed.strip_prefix("$SESSION_TMP/"))
        {
            self.session_tmp.as_ref()?.join(rest)
        } else if Path::new(trimmed).is_absolute() {
            PathBuf::from(trimmed)
        } else {
            self.cwd.join(trimmed)
        };
        let canon = std::fs::canonicalize(candidate).ok()?;
        let in_cwd = std::fs::canonicalize(&self.cwd)
            .ok()
            .is_some_and(|root| canon.starts_with(root));
        let in_tmp = self
            .session_tmp
            .as_ref()
            .and_then(|dir| std::fs::canonicalize(dir).ok())
            .is_some_and(|root| canon.starts_with(root));
        if !in_cwd && !in_tmp {
            return None;
        }
        let header = std::fs::read(&canon).ok()?;
        if !has_raster_magic(&header) {
            return None;
        }
        canon.to_str().map(str::to_owned)
    }
}

#[derive(Debug, Default)]
pub(crate) struct AnswerStream {
    text: AssistantTextStreamParser,
    views: ViewStream,
    resolver: Option<Arc<CoreRefResolver>>,
}

impl AnswerStream {
    pub(crate) fn with_resolver(resolver: Arc<CoreRefResolver>) -> Self {
        Self {
            text: AssistantTextStreamParser::default(),
            views: ViewStream::default(),
            resolver: Some(resolver),
        }
    }

    pub(crate) fn push_str(&mut self, delta: &str) -> AssistantTextChunk {
        let mut chunk = self.text.push_str(delta);
        self.views.process(&mut chunk.visible_text, false);
        if let Some(resolver) = &self.resolver {
            resolve_answer_refs(&mut chunk.visible_text, resolver.as_ref());
        }
        chunk
    }

    pub(crate) fn preview_deadline(&self) -> Option<Instant> {
        self.views.preview_deadline()
    }

    pub(crate) fn preview(&mut self) -> Option<AgentUiPatch> {
        self.views.preview().map(|patch| AgentUiPatch {
            revision: patch.revision,
            start: patch.start,
            remove: patch.remove,
            insert: patch.insert,
        })
    }

    pub(crate) fn finish(&mut self) -> AssistantTextChunk {
        let mut chunk = self.text.finish();
        self.views.process(&mut chunk.visible_text, true);
        if let Some(resolver) = &self.resolver {
            resolve_answer_refs(&mut chunk.visible_text, resolver.as_ref());
        }
        chunk
    }
}

#[cfg(test)]
#[path = "answer_ui_tests.rs"]
mod tests;
