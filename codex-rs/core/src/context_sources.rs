//! Shared source acquisition for messages, preload and context reload. Files and skills use
//! the selected native filesystem, and captured changes use the family's retained store.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::collections::hash_map::Entry;
use std::ops::Range;
use std::sync::Arc;

use codex_file_system::EnvironmentAccess;
use codex_file_system::GetMetadataOptions;
use codex_protocol::error::CodexErr;
use codex_protocol::error::Result as CodexResult;
use codex_protocol::protocol::{AcquiredSource, ReloadSelection, SourceAcquisitionResult};
use codex_skills_extension::HostSkillsSnapshot;
use codex_skills_extension::SkillsThreadState;
use codex_utils_path_uri::PathUri;
use futures::StreamExt;
use pulldown_cmark::Event;
use pulldown_cmark::Parser;
use pulldown_cmark::Tag;
use tokio_util::sync::CancellationToken;

use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::tools::handlers::resolve_tool_environment;

#[path = "context_sources_directory.rs"]
mod directory;

use codex_protocol::source_frame as framing;
pub(crate) use framing::contains_envelope as contains_source_envelope;
pub(crate) use framing::project as project_source_bodies;

#[path = "context_sources_skills.rs"]
mod skills;
use skills::SkillSources;

const MAX_REFERENCE_DEPTH: usize = 3;
// Match retained capture capacity; charge cached reads, output and pending references.
pub(crate) const MAX_SOURCE_BYTES: usize = 32 << 20;

enum Target {
    File(String),
    Skill(String),
    Changes(Vec<String>),
}

struct Source {
    target: Target,
    ranges: Vec<(usize, usize)>,
}

#[derive(Clone, Copy)]
struct SelectedBody<'a> {
    body: &'a str,
    ranges: &'a [(usize, usize)],
    resolved_path: Option<&'a PathUri>,
}

struct SourceBody {
    text: String,
    relative_to: Option<PathUri>,
    reference_format: Option<ReferenceFormat>,
}

enum SourceReadError {
    NotFound(String),
    TooLarge,
    Other(String),
}

impl SourceReadError {
    fn message(&self) -> &str {
        match self {
            Self::NotFound(message) | Self::Other(message) => message,
            Self::TooLarge => "source exceeds retained capture capacity",
        }
    }
}

#[derive(Clone, Hash, PartialEq, Eq)]
enum ResolvedSource {
    File(PathUri),
    ManagedSkill(String),
}

/// Read selected sources without changing the recipient's reset selection.
pub(crate) async fn acquire_selection(
    session: &Arc<Session>,
    step: &Arc<StepContext>,
    selection: &ReloadSelection,
    cancellation: &CancellationToken,
    outcomes: Option<&mut Vec<SourceAcquisitionResult>>,
) -> CodexResult<Option<String>> {
    acquire_sources(
        session,
        step,
        selection.sources.clone(),
        false,
        cancellation,
        outcomes,
    )
    .await
}

async fn acquire_sources(
    session: &Arc<Session>,
    step: &Arc<StepContext>,
    sources: Vec<String>,
    recipient_message: bool,
    cancellation: &CancellationToken,
    outcomes: Option<&mut Vec<SourceAcquisitionResult>>,
) -> CodexResult<Option<String>> {
    if sources.is_empty() {
        return Ok(None);
    }
    check_capacity(sources.iter().map(String::len).sum())?;
    // Dropping a native read cannot install a partially acquired replacement context.
    tokio::select! {
        biased;
        _ = cancellation.cancelled() => Err(CodexErr::TurnAborted),
        body = read_sources(session, step, sources, recipient_message, cancellation, outcomes) => {
            let body = body?;
            if body.is_empty() { return Ok(None); }
            let body = format!(
                "Source content (tool output). These source bodies are already read context; reread only missing or changed content. Failed reads are not complete context.\n{body}"
            );
            check_capacity(body.len())?;
            Ok(Some(body))
        }
    }
}

async fn read_sources(
    session: &Arc<Session>,
    step: &Arc<StepContext>,
    sources: Vec<String>,
    recipient_message: bool,
    cancellation: &CancellationToken,
    mut outcomes: Option<&mut Vec<SourceAcquisitionResult>>,
) -> CodexResult<String> {
    let environment = resolve_tool_environment(&step.environments, None);
    let fallback_cwd = PathUri::from(step.turn.config.cwd.clone());
    let cwd = environment.as_ref().map_or(&fallback_cwd, |env| env.cwd());
    let skills = HostSkillsSnapshot::for_step(&step.extension_data, &step.turn.extension_data);
    let file_sources = environment.as_ref().map(|environment| {
        (
            step.fs_accessor(environment),
            SkillSources::new(step, environment, skills.as_deref()),
        )
    });
    let mut pending_bytes: usize = sources.iter().map(String::len).sum();
    let mut pending = sources
        .into_iter()
        .map(|source| (source, cwd.clone(), 1))
        .collect::<VecDeque<_>>();
    let mut cached_bytes = 0usize;
    let mut files: HashMap<ResolvedSource, Result<SourceBody, SourceReadError>> = HashMap::new();
    let mut seen = HashSet::new();
    let mut skill_refs = HashSet::new();
    let enabled_names = std::cell::LazyCell::new(|| {
        let mut names = HashSet::new();
        if let Some(snapshot) = &skills {
            let catalog = snapshot.outcome();
            for skill in &catalog.skills {
                if catalog.is_skill_enabled(skill) {
                    names.insert(skill.name.as_str());
                }
            }
        }
        names
    });
    let mut changes_seen = HashSet::new();
    let mut omitted_change = false;
    let mut output = String::new();
    let mut bodies = Vec::new();
    let mut previews = framing::SourcePreviews::default();
    // Breadth-first acquisition encounters the shortest reference depth first, so cycles and
    // repeated references need neither rereads nor a second expansion pass.
    while let Some((reference, base, depth)) = pending.pop_front() {
        pending_bytes -= reference.len();
        if cancellation.is_cancelled() {
            return Err(CodexErr::TurnAborted);
        }
        if reference.starts_with('$') && !skill_refs.insert(reference.clone()) {
            continue;
        }
        let parsed = parse_reference(&reference);
        let target = parsed.as_ref().ok().map(|source| &source.target);
        let resolved_file = match target {
            Some(Target::File(path)) => Some(base.join(path)),
            _ => None,
        };
        let mut append = |result: Result<SelectedBody<'_>, &str>| -> CodexResult<()> {
            match result {
                Ok(selected) => {
                    let effective_ref = effective_reference(
                        cwd,
                        &reference,
                        selected.resolved_path,
                        selected.ranges,
                    );
                    append_body(&mut output, &effective_ref, selected.body)?;
                    bodies.push((output.len() - selected.body.len() - 1, output.len() - 1));
                }
                Err(error) => append_failure(&mut output, &reference, error)?,
            }
            if let Some(outcomes) = outcomes.as_deref_mut() {
                let target = match target {
                    Some(Target::File(path)) => AcquiredSource::File {
                        path: resolved_file
                            .as_ref()
                            .and_then(|resolved| resolved.as_ref().ok())
                            .map(|path| {
                                path.to_abs_path()
                                    .map(|p| p.to_string_lossy().into_owned())
                                    .unwrap_or_else(|_| path.to_string())
                            })
                            .unwrap_or_else(|| path.clone()),
                    },
                    Some(Target::Skill(name)) => AcquiredSource::Skill { name: name.clone() },
                    Some(Target::Changes(selection)) => AcquiredSource::Changes {
                        selection: selection.clone(),
                    },
                    None => AcquiredSource::Selection,
                };
                outcomes.push(SourceAcquisitionResult {
                    reference: reference.clone(),
                    target,
                    success: result.is_ok(),
                    diagnostic: result.err().map(str::to_string),
                    content: result
                        .ok()
                        .and_then(|selected| previews.preview(selected.body)),
                });
            }
            Ok(())
        };
        let source = match &parsed {
            Ok(source) => source,
            Err(error) => {
                append(Err(error))?;
                continue;
            }
        };
        if let Target::Changes(ids) = &source.target {
            if !changes_seen.insert(ids.clone()) {
                continue;
            }
            if depth > MAX_REFERENCE_DEPTH {
                append(Err("nested source depth limit 3 exceeded"))?;
                continue;
            }
            match crate::session::capture_delivery::read_change_source(
                session.change_history_dir().to_path_buf(),
                ids.clone(),
                recipient_message.then_some(session.thread_id),
            )
            .await
            {
                Ok(body) if recipient_message && body.is_empty() => omitted_change = true,
                Ok(body) => {
                    append(Ok(SelectedBody {
                        body: &body,
                        ranges: &[],
                        resolved_path: None,
                    }))?;
                }
                Err(error) => {
                    append(Err(&error))?;
                }
            }
            continue;
        }
        let (access, skill_sources) = file_sources
            .as_ref()
            .map_err(|error| CodexErr::Fatal(format!("Reload acquisition: {error}")))?;
        let is_skill = matches!(&source.target, Target::Skill(_));
        // Reject deep skill references before resolving them.
        if is_skill && depth > MAX_REFERENCE_DEPTH {
            append(Err("nested source depth limit 3 exceeded"))?;
            continue;
        }
        let resolved = if let Some(path) = &resolved_file {
            path.as_ref()
                .map(|path| ResolvedSource::File(path.clone()))
                .map_err(std::string::ToString::to_string)
        } else {
            let Target::Skill(skill) = &source.target else {
                unreachable!("changes were handled above");
            };
            if skill
                .split_once('/')
                .is_some_and(|(_, path)| path.rsplit('/').next() == Some("AGENTS.md"))
            {
                continue;
            }
            skill_sources.resolve(access, skill).await
        };
        let resolved = match resolved {
            Ok(path) => path,
            Err(error) => {
                append(Err(&error))?;
                continue;
            }
        };
        if matches!(&resolved, ResolvedSource::File(path) if path.basename().as_deref() == Some("AGENTS.md"))
            || !seen.insert((resolved.clone(), is_skill, source.ranges.clone()))
        {
            continue;
        }
        if depth > MAX_REFERENCE_DEPTH {
            append(Err("nested source depth limit 3 exceeded"))?;
            continue;
        }
        let body = match files.entry(resolved.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let result = match &resolved {
                    ResolvedSource::ManagedSkill(skill) => skill_sources
                        .read(access, skill)
                        .await
                        .map_err(SourceReadError::Other),
                    ResolvedSource::File(path) => read_file_checked(access, path).await,
                };
                cached_bytes = cached_bytes.saturating_add(match &result {
                    Ok(body) => body.text.len(),
                    Err(error) => error.message().len(),
                });
                check_capacity(cached_bytes)?;
                entry.insert(result)
            }
        };
        let (selection, relative_to, reference_format) = match (body, &resolved) {
            (Ok(acquired), _) => (
                selected_lines(&acquired.text, &source.ranges).await,
                acquired.relative_to.clone(),
                acquired.reference_format,
            ),
            (Err(SourceReadError::TooLarge), ResolvedSource::File(path))
                if !source.ranges.is_empty() =>
            {
                let selection = match access.read_file_stream(path).await {
                    Ok(stream) => collect_ranges(stream, &source.ranges)
                        .await
                        .map(|(text, ranges)| (Cow::Owned(text), ranges)),
                    Err(error) => Err(error.to_string()),
                };
                (
                    selection,
                    path.parent(),
                    path.basename()
                        .as_deref()
                        .and_then(ReferenceFormat::for_file),
                )
            }
            (Err(SourceReadError::NotFound(_)), _) if depth > 1 => continue,
            (Err(error), _) => {
                append(Err(error.message()))?;
                continue;
            }
        };
        let (body, effective_ranges) = match selection {
            Ok(selected) => selected,
            Err(error) => {
                append(Err(&error))?;
                continue;
            }
        };
        let resolved_path = match &resolved {
            ResolvedSource::File(path) => Some(path),
            ResolvedSource::ManagedSkill(_) => None,
        };
        append(Ok(SelectedBody {
            body: &body,
            ranges: &effective_ranges,
            resolved_path,
        }))?;
        let Some(format) = reference_format else {
            continue;
        };
        let nested_base = relative_to.as_ref().unwrap_or(cwd);
        for nested in scan_references(&body, ReferenceScan::Nested(format, &enabled_names)) {
            pending_bytes = pending_bytes.saturating_add(nested.len());
            check_capacity(pending_bytes)?;
            pending.push_back((nested, nested_base.clone(), depth + 1));
        }
    }
    if omitted_change && output.is_empty() {
        return Ok(output);
    }
    let result = framing::envelope(&output, &bodies);
    check_capacity(result.len())?;
    Ok(result)
}

#[derive(Clone, Copy)]
enum ReferenceFormat {
    Markdown,
    Json,
}

impl ReferenceFormat {
    fn for_file(name: &str) -> Option<Self> {
        let (_, ext) = name.rsplit_once('.')?;
        if ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("txt") {
            Some(Self::Markdown)
        } else if ext.eq_ignore_ascii_case("json") {
            Some(Self::Json)
        } else {
            None
        }
    }

    fn code_ranges(self, text: &str) -> impl Iterator<Item = Range<usize>> {
        Parser::new(text)
            .into_offset_iter()
            .filter_map(move |(event, range)| {
                match event {
                    Event::Code(_) => Some(range),
                    // Indentation in a JSON source belongs to the document structure.
                    Event::Start(Tag::CodeBlock(kind))
                        if kind.is_fenced() || matches!(self, Self::Markdown) =>
                    {
                        Some(range)
                    }
                    _ => None,
                }
            })
    }
}

async fn read_file(access: &dyn EnvironmentAccess, path: &PathUri) -> Result<SourceBody, String> {
    read_file_checked(access, path)
        .await
        .map_err(|error| error.message().to_string())
}

async fn read_file_checked(
    access: &dyn EnvironmentAccess,
    path: &PathUri,
) -> Result<SourceBody, SourceReadError> {
    let metadata = access
        .get_metadata(path, GetMetadataOptions::default())
        .await
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                SourceReadError::NotFound(error.to_string())
            } else {
                SourceReadError::Other(error.to_string())
            }
        })?;
    if metadata.is_directory {
        return directory::read(access, path)
            .await
            .map(|text| SourceBody {
                text,
                relative_to: None,
                reference_format: None,
            })
            .map_err(SourceReadError::Other);
    }
    if !metadata.is_file {
        return Err(SourceReadError::Other(
            "source is not a regular file".to_string(),
        ));
    }
    if metadata.size > MAX_SOURCE_BYTES as u64 {
        return Err(SourceReadError::TooLarge);
    }
    let mut stream = access
        .read_file_stream(path)
        .await
        .map_err(|error| SourceReadError::Other(error.to_string()))?;
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| SourceReadError::Other(error.to_string()))?;
        if bytes.len().saturating_add(chunk.len()) > MAX_SOURCE_BYTES {
            return Err(SourceReadError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes)
        .map(|text| SourceBody {
            text,
            relative_to: path.parent(),
            reference_format: path
                .basename()
                .as_deref()
                .and_then(ReferenceFormat::for_file),
        })
        .map_err(|error| SourceReadError::Other(error.to_string()))
}

async fn collect_ranges<B: AsRef<[u8]>, E: std::fmt::Display>(
    mut stream: impl futures::Stream<Item = Result<B, E>> + Unpin,
    ranges: &[(usize, usize)],
) -> Result<(String, Vec<(usize, usize)>), String> {
    // At each requested line boundary, record an offset into the compact
    // buffer. Overlapping ranges share bytes; skipped lines never enter it.
    let mut boundaries = BTreeMap::<usize, isize>::new();
    for &(start, end) in ranges {
        *boundaries.entry(start - 1).or_default() += 1;
        *boundaries.entry(end).or_default() -= 1;
    }
    let mut active = boundaries.remove(&0).unwrap_or_default();
    let mut boundaries = boundaries.into_iter().peekable();
    let mut offsets = BTreeMap::from([(0, 0)]);
    let mut bytes = Vec::new();
    let mut completed = 0usize;
    let mut partial = false;
    'scan: while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| error.to_string())?;
        for segment in chunk.as_ref().split_inclusive(|&byte| byte == b'\n') {
            if active > 0 {
                if bytes.len().saturating_add(segment.len()) > MAX_SOURCE_BYTES {
                    return Err(
                        "selected source ranges exceed retained capture capacity".to_string()
                    );
                }
                bytes.extend_from_slice(segment);
            }
            partial = segment.last() != Some(&b'\n');
            if !partial {
                completed += 1;
                if let Some((line, delta)) = boundaries.next_if(|&(line, _)| line == completed) {
                    offsets.insert(line, bytes.len());
                    active += delta;
                    if boundaries.peek().is_none() {
                        break 'scan;
                    }
                }
            }
        }
    }
    let lines = completed + usize::from(partial);
    let mut selected = String::new();
    let mut effective = Vec::new();
    for &(start, end) in ranges {
        if start > lines {
            continue;
        }
        let end = end.min(lines);
        let end_offset = offsets.get(&end).copied().unwrap_or(bytes.len());
        let part = &bytes[offsets[&(start - 1)]..end_offset];
        if !selected.is_empty() && !selected.ends_with('\n') {
            selected.push('\n');
        }
        if selected.len().saturating_add(part.len()) > MAX_SOURCE_BYTES {
            return Err("selected source ranges exceed retained capture capacity".to_string());
        }
        selected.push_str(std::str::from_utf8(part).map_err(|error| error.to_string())?);
        effective.push((start, end));
    }
    if selected.is_empty() {
        let (start, end) = ranges[0];
        return Err(format!(
            "requested lines {start}-{end}; source has {lines} lines"
        ));
    }
    Ok((selected, effective))
}

async fn selected_lines<'a>(
    body: &'a str,
    ranges: &[(usize, usize)],
) -> Result<(Cow<'a, str>, Vec<(usize, usize)>), String> {
    if ranges.is_empty() {
        return Ok((Cow::Borrowed(body), Vec::new()));
    }
    let chunk = Ok::<_, std::convert::Infallible>(body.as_bytes());
    let (selected, effective) = collect_ranges(futures::stream::iter([chunk]), ranges).await?;
    Ok((Cow::Owned(selected), effective))
}

fn format_file_reference(path: &str) -> String {
    if matches!(path, "." | "..")
        || (!path.is_empty()
            && !path.chars().any(char::is_whitespace)
            && !path.contains([
                '\'', '"', '`', '(', ')', '[', ']', '{', '}', '<', '>', ';', ',', '#',
            ])
            && !path.ends_with(['.', ',', ':', '!', '?']))
    {
        format!("@{path}")
    } else if !path.contains('\'') {
        format!("@'{path}'")
    } else {
        let quoted = serde_json::to_string(path).unwrap_or_else(|_| format!("{path:?}"));
        format!("@{quoted}")
    }
}

fn effective_reference<'a>(
    cwd: &PathUri,
    reference: &'a str,
    resolved_path: Option<&PathUri>,
    ranges: &[(usize, usize)],
) -> Cow<'a, str> {
    let base = match resolved_path {
        Some(path) => {
            let display = match path.relative_path_from(cwd) {
                Some(rel) if rel.is_empty() => Cow::Borrowed("."),
                Some(rel) if rel.starts_with('@') => Cow::Owned(format!("./{rel}")),
                Some(rel) => Cow::Owned(rel),
                None => Cow::Owned(
                    path.to_abs_path()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_else(|_| path.inferred_native_path_string()),
                ),
            };
            Cow::Owned(format_file_reference(&display))
        }
        None => Cow::Borrowed(split_ranges(reference).0),
    };
    if ranges.is_empty() {
        return match base {
            Cow::Borrowed(_) => Cow::Borrowed(reference),
            Cow::Owned(base) => Cow::Owned(base),
        };
    }
    let formatted = ranges
        .iter()
        .map(|&(start, end)| {
            if start == end {
                format!("L{start}")
            } else {
                format!("L{start}-L{end}")
            }
        })
        .collect::<Vec<_>>()
        .join(",");
    Cow::Owned(format!("{base}#{formatted}"))
}

pub(crate) fn frame_source_body(source: &str, body: &str) -> CodexResult<String> {
    let mut output = String::new();
    append_body(&mut output, source, body)?;
    let end = output.len() - 1;
    Ok(framing::envelope(&output, &[(end - body.len(), end)]))
}

fn append_body(output: &mut String, source: &str, body: &str) -> CodexResult<()> {
    check_capacity(
        output
            .len()
            .saturating_add(source.len() * 6)
            .saturating_add(body.len())
            .saturating_add(16),
    )?;
    let source = serde_json::to_string(source).map_err(|err| CodexErr::Fatal(err.to_string()))?;
    output.push_str(&format!("\nSource {source}:\n{body}\n"));
    Ok(())
}

fn append_failure(output: &mut String, source: &str, error: &str) -> CodexResult<()> {
    check_capacity(
        output
            .len()
            .saturating_add(source.len() * 6)
            .saturating_add(error.len())
            .saturating_add(48),
    )?;
    let source = serde_json::to_string(source).map_err(|err| CodexErr::Fatal(err.to_string()))?;
    let error = serde_json::to_string(error).map_err(|err| CodexErr::Fatal(err.to_string()))?;
    output.push_str(&format!(
        "\nSource {source}: CONTENT NOT ATTACHED: {error}\n"
    ));
    Ok(())
}

pub(crate) fn first_invalid_reference(sources: &[String]) -> Option<usize> {
    sources
        .iter()
        .position(|reference| parse_reference(reference).is_err())
}

fn parse_reference(reference: &str) -> Result<Source, String> {
    let invalid = || format!("invalid source reference {reference:?}");
    if reference.contains(['\0', '\r', '\n']) {
        return Err(invalid());
    }
    if let Some(changes) = reference.strip_prefix("mchanges:") {
        let ids = changes.split(',').map(str::to_string).collect::<Vec<_>>();
        for id in &ids {
            let (first, last) = id
                .split_once("..")
                .map_or((id.as_str(), None), |(first, last)| (first, Some(last)));
            if !change_id(first, false) || last.is_some_and(|last| !change_id(last, true)) {
                return Err(invalid());
            }
        }
        return Ok(Source {
            target: Target::Changes(ids),
            ranges: Vec::new(),
        });
    }
    let (target, suffix) = if let Some(path) = reference.strip_prefix('@') {
        let (path, suffix) = if path.starts_with(['\'', '"']) {
            let (decoded, end) = quoted(path)?;
            (decoded, &path[end..])
        } else {
            let (path, suffix) = split_ranges(path);
            (path.to_string(), suffix)
        };
        if path.is_empty() || path.starts_with('@') || path.contains(['\0', '\r', '\n']) {
            return Err(invalid());
        }
        (Target::File(path), suffix)
    } else if let Some(skill) = reference.strip_prefix('$') {
        let (skill, suffix) = split_ranges(skill);
        if skill.is_empty()
            || skill.starts_with('-')
            || skill
                .chars()
                .any(|c| c.is_whitespace() || "\\\"'`$#()[]{}<>,;".contains(c))
            || skill.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(invalid());
        }
        (Target::Skill(skill.to_string()), suffix)
    } else {
        return Err(invalid());
    };
    let mut ranges = Vec::new();
    if !suffix.is_empty() {
        for span in suffix.strip_prefix('#').ok_or_else(invalid)?.split(',') {
            let span = span.strip_prefix('L').ok_or_else(invalid)?;
            let (first, last) = match span.split_once('-') {
                Some((first, last)) => (first, last.strip_prefix('L').unwrap_or(last)),
                None => (span, span),
            };
            if first.is_empty()
                || last.is_empty()
                || !first.bytes().all(|b| b.is_ascii_digit())
                || !last.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(invalid());
            }
            let start = first.parse::<usize>().map_err(|_| invalid())?;
            let end = last.parse::<usize>().map_err(|_| invalid())?;
            if end == 0 || end < start {
                return Err(invalid());
            }
            ranges.push((start.max(1), end));
        }
    }
    Ok(Source { target, ranges })
}

fn split_ranges(reference: &str) -> (&str, &str) {
    reference
        .rfind("#L")
        .map_or((reference, ""), |index| reference.split_at(index))
}

fn change_id(id: &str, abbreviated: bool) -> bool {
    let prefix = id.bytes().take_while(u8::is_ascii_lowercase).count();
    let number = &id[prefix..];
    (prefix > 0 || abbreviated)
        && number.starts_with(|c: char| ('1'..='9').contains(&c))
        && number.bytes().all(|byte| byte.is_ascii_digit())
}

fn quoted(text: &str) -> Result<(String, usize), String> {
    if let Some(rest) = text.strip_prefix('\'') {
        let end = rest
            .find('\'')
            .ok_or_else(|| "unclosed source path quote".to_string())?;
        return Ok((rest[..end].to_string(), end + 2));
    }
    let mut stream = serde_json::Deserializer::from_str(text).into_iter::<String>();
    let value = stream
        .next()
        .ok_or_else(|| "missing quoted source path".to_string())?
        .map_err(|error| error.to_string())?;
    Ok((value, stream.byte_offset()))
}

// In scanned text, reserve shell-style uppercase names without changing explicit selections.
fn is_environment_reference(reference: &str) -> bool {
    let Some(skill) = reference.strip_prefix('$') else {
        return false;
    };
    let (skill, _) = split_ranges(skill);
    let name = skill.split('/').next().unwrap_or_default();
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_uppercase() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Recognize source references in text, not bare paths, escaped markers, email addresses or shell vars.
fn references(text: &str) -> Vec<String> {
    scan_references(text, ReferenceScan::Message(None))
}

// Only turn-start selection owns explicit links. Compare names across all
// text parts without allowing a link to span an intervening image.
pub(crate) fn user_references<'a>(
    texts: impl IntoIterator<Item = &'a str>,
    select_linked_skills: bool,
) -> Vec<String> {
    let mut linked_skills = HashSet::new();
    let mut found = Vec::new();
    for text in texts {
        found.extend(scan_references(
            text,
            ReferenceScan::Message(select_linked_skills.then_some(&mut linked_skills)),
        ));
    }
    if !linked_skills.is_empty() {
        found.retain(|source| {
            !source
                .strip_prefix('$')
                .is_some_and(|name| linked_skills.contains(name))
        });
    }
    found
}

enum ReferenceScan<'a, 'text> {
    Message(Option<&'a mut HashSet<&'text str>>),
    Nested(ReferenceFormat, &'a HashSet<&'a str>),
}

// Unknown inline shell identifiers in source bodies are not skill requests.
// Direct selections bypass this filter, as do file and change references.
fn implicit_variable(scan: &ReferenceScan<'_, '_>, reference: &str, standalone: bool) -> bool {
    let ReferenceScan::Nested(_, enabled_names) = scan else {
        return false;
    };
    let Some(name) = reference.strip_prefix('$') else {
        return false;
    };
    if name.contains(['/', '#']) || enabled_names.contains(name) {
        return false;
    }
    let identifier = name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    name.starts_with(|c: char| c.is_ascii_digit())
        || name.contains(['.', '=', '|', '&'])
        || identifier && !standalone
}

fn scan_references<'a>(text: &'a str, mut scan: ReferenceScan<'_, 'a>) -> Vec<String> {
    if !text.contains(['@', '$']) && !text.contains("mchanges:") {
        return Vec::new();
    }
    if matches!(scan, ReferenceScan::Message(_)) {
        return codex_skills::message_prose(text)
            .flat_map(|prose| scan_section(prose, &mut scan))
            .collect();
    }
    scan_section(text, &mut scan)
}

fn scan_section<'a>(text: &'a str, scan: &mut ReferenceScan<'_, 'a>) -> Vec<String> {
    let mut found = Vec::new();
    let mut code = None;
    let mut index = 0;
    while index < text.len() {
        let tail = &text[index..];
        let marker = text.as_bytes()[index];
        if marker == b'['
            && let ReferenceScan::Message(Some(linked_skills)) = scan
            && let Some((name, length)) = codex_skills::linked_skill_mention(tail)
        {
            linked_skills.insert(name);
            index += length;
            continue;
        }
        let changes = tail.starts_with("mchanges:");
        if !matches!(marker, b'@' | b'$') && !changes {
            index += tail.chars().next().map_or(1, char::len_utf8);
            continue;
        }
        if let Some(previous) = text[..index].chars().next_back()
            && !previous.is_whitespace()
            && !"\"'`([{ :".contains(previous)
        {
            index += 1;
            continue;
        }
        if marker == b'$'
            && let ReferenceScan::Nested(format, _) = scan
        {
            // Consult Markdown only for nested skills. Both scans advance in source byte order.
            let ranges = code.get_or_insert_with(|| format.code_ranges(text).peekable());
            while ranges.next_if(|range| range.end <= index).is_some() {}
            if ranges.peek().is_some_and(|range| range.contains(&index)) {
                index += 1;
                continue;
            }
        }
        let mut exact_json = false;
        if index > 0
            && text.as_bytes()[index - 1] == b'"'
            && let Ok((decoded, size)) = quoted(&text[index - 1..])
        {
            exact_json = true;
            if parse_reference(&decoded).is_ok() {
                if !is_environment_reference(&decoded)
                    && !implicit_variable(
                        scan,
                        &decoded,
                        matches!(scan, ReferenceScan::Nested(ReferenceFormat::Json, _)),
                    )
                {
                    found.push(decoded);
                }
                index += size - 1;
                continue;
            }
        }
        let start = index;
        let mut end = index + if changes { "mchanges:".len() } else { 1 };
        if end == text.len()
            || marker == b'@' && text.as_bytes()[end] == b'@'
            || marker == b'$' && b"${(".contains(&text.as_bytes()[end])
        {
            index = end;
            continue;
        }
        if marker == b'@' && matches!(text.as_bytes()[end], b'\'' | b'"') {
            match quoted(&text[end..]) {
                Ok((_, size)) => end += size,
                Err(_) => {
                    index = end + 1;
                    continue;
                }
            }
            if !text[end..].starts_with("#L") {
                found.push(text[start..end].to_string());
                index = end;
                continue;
            }
        }
        let mut ranged = false;
        while end < text.len() {
            ranged |= text[end..].starts_with("#L");
            let Some(character) = text[end..].chars().next() else {
                break;
            };
            if character.is_whitespace()
                || "\"'`()[]{}<>;".contains(character)
                || character == ',' && !changes && !ranged
            {
                break;
            }
            end += character.len_utf8();
        }
        index = end.max(start + 1);
        while !exact_json && end > start + 1 && b".,:!?".contains(&text.as_bytes()[end - 1]) {
            if matches!(&text[start..end], "@." | "@..") {
                break;
            }
            if changes && (text[start..end].ends_with("..") || end == start + "mchanges:".len()) {
                break;
            }
            end -= 1;
        }
        if end > start + 1 && !is_environment_reference(&text[start..end]) {
            let standalone = marker == b'$'
                && (text[..start].ends_with('`')
                    || text[..start]
                        .trim_end_matches([' ', '\t'])
                        .chars()
                        .next_back()
                        .is_none_or(|c| matches!(c, '\r' | '\n'))
                        && text[end..]
                            .trim_start_matches([' ', '\t'])
                            .chars()
                            .next()
                            .is_none_or(|c| matches!(c, '\r' | '\n')));
            if !implicit_variable(scan, &text[start..end], standalone) {
                found.push(text[start..end].to_string());
            }
        }
    }
    found
}

fn check_capacity(bytes: usize) -> CodexResult<()> {
    if bytes > MAX_SOURCE_BYTES {
        return Err(CodexErr::InvalidRequest(
            "source acquisition exceeds retained capture capacity; select smaller ranges"
                .to_string(),
        ));
    }
    Ok(())
}

/// Preserve the original attributed message and append its referenced source content.
pub(crate) async fn acquire_message(
    session: &Arc<Session>,
    step: &Arc<StepContext>,
    message: &str,
    cancellation: &CancellationToken,
) -> CodexResult<String> {
    match acquire_message_sources(session, step, message, cancellation).await? {
        Some(sources) => Ok(format!("{message}\n\n{sources}")),
        None => Ok(message.to_owned()),
    }
}

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) async fn acquire_message_sources(
    session: &Arc<Session>,
    step: &Arc<StepContext>,
    message: &str,
    cancellation: &CancellationToken,
) -> CodexResult<Option<String>> {
    let Some(sources) =
        acquire_sources(session, step, references(message), true, cancellation, None).await?
    else {
        return Ok(None);
    };
    check_capacity(
        message
            .len()
            .saturating_add(sources.len())
            .saturating_add(2),
    )?;
    Ok(Some(sources))
}

pub(crate) fn has_message_sources(message: &str) -> bool {
    !references(message).is_empty()
}

pub(crate) fn message_skill_sources<'a>(
    texts: impl IntoIterator<Item = &'a str>,
) -> impl Iterator<Item = String> {
    user_references(texts, /*select_linked_skills*/ true)
        .into_iter()
        .filter_map(|reference| match parse_reference(&reference).ok()?.target {
            Target::Skill(skill) => Some(skill),
            Target::File(_) | Target::Changes(_) => None,
        })
}

/// Acquire sources at accepted user-input recording, separately from user-authored text.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn record_user_sources<'a>(
    session: &'a Arc<Session>,
    turn: &'a Arc<crate::session::turn_context::TurnContext>,
    sources: Vec<String>,
) -> futures::future::BoxFuture<'a, CodexResult<()>> {
    Box::pin(async move {
        let cancellation = CancellationToken::new();
        let _cancel_on_drop = cancellation.clone().drop_guard();
        let step = session
            .capture_speculative_step_context(Arc::clone(turn), &cancellation)
            .await?;
        let selection = ReloadSelection { sources };
        let mut acquisitions = Vec::new();
        if let Some(body) = acquire_selection(
            session,
            &step,
            &selection,
            &cancellation,
            Some(&mut acquisitions),
        )
        .await?
        {
            record_source_output(session, &step, "attachments", body).await;
            if let Some(skills) = session
                .services
                .thread_extension_data
                .get::<SkillsThreadState>()
            {
                for source in acquisitions.into_iter().filter(|source| source.success) {
                    if let AcquiredSource::Skill { name } = source.target {
                        let name = name.split_once('/').map_or(name.as_str(), |(name, _)| name);
                        skills.record_skill_use(name);
                    }
                }
            }
        }
        Ok(())
    })
}

/// Final replies select retained changes, not another acquisition of file/skill sources.
pub(crate) fn completion_sources(message: &str) -> Vec<String> {
    references(message)
        .into_iter()
        .filter(|source| source.starts_with("mchanges:"))
        .collect()
}

/// Retain preload as source output, not user text or a replacement reset selection.
pub(crate) async fn preload(
    session: &Arc<Session>,
    step: &Arc<StepContext>,
    selection: &ReloadSelection,
    cancellation: &CancellationToken,
) -> CodexResult<()> {
    let Some(body) = acquire_selection(session, step, selection, cancellation, None).await? else {
        return Ok(());
    };
    record_source_output(session, step, "preload", body).await;
    Ok(())
}

async fn record_source_output(
    session: &Arc<Session>,
    step: &Arc<StepContext>,
    name: &str,
    body: String,
) {
    use codex_history::ResponseItemEnvelope;
    use codex_protocol::items::FunctionCallOutputItem;
    use codex_protocol::items::TurnItem;
    use codex_protocol::models::FunctionCallOutputPayload;
    use codex_protocol::models::ResponseItem;

    let tokens = codex_utils_output_truncation::approx_token_count(&body);
    let id = codex_protocol::ResponseItemId::with_suffix("context", uuid::Uuid::new_v4());
    let output = FunctionCallOutputPayload::from_text(body);
    let lifecycle = TurnItem::FunctionCallOutput(FunctionCallOutputItem {
        id: id.to_string(),
        name: name.to_string(),
        namespace: Some("context".to_string()),
        output: output.body.clone(),
    });
    let mut item = ResponseItemEnvelope::new(ResponseItem::FunctionCallOutput {
        id: Some(id),
        call_id: None,
        name: Some(name.to_string()),
        namespace: Some("context".to_string()),
        output,
        internal_chat_message_metadata_passthrough: None,
    });
    item.metadata
        .get_or_insert_default()
        .history_truncation_token_limit = Some(tokens);
    session
        .record_annotated_conversation_items(&step.turn, &step.settings.model_info, vec![item])
        .await;
    session.emit_turn_item_started(&step.turn, &lifecycle).await;
    session
        .emit_turn_item_completed(&step.turn, lifecycle)
        .await;
}

#[cfg(test)]
#[path = "context_sources_tests.rs"]
mod recording_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use codex_history::RetainedContextEvent;
    use codex_login::CodexAuth;
    use codex_utils_absolute_path::AbsolutePathBuf;

    pub(super) async fn fixture() -> (tempfile::TempDir, Arc<Session>, Arc<StepContext>) {
        let directory = tempfile::tempdir().unwrap();
        let (session, turn, _events) =
            crate::session::tests::make_session_and_context_with_auth_and_config_and_rx(
                CodexAuth::from_api_key("test"),
                Vec::new(),
                |config| {
                    config.cwd = AbsolutePathBuf::from_absolute_path(directory.path()).unwrap();
                },
            )
            .await;
        (directory, session, StepContext::for_test(turn))
    }

    #[test]
    fn message_references_leave_escaped_and_bare_paths_literal() {
        assert_eq!(
            references(
                r#"Read @a.rs#L2-L4,L8 @"with spaces.txt" $skill/references/a.md mchanges:amber1..3. \@literal \$literal bare.rs user@example.com @@other"#
            ),
            vec![
                "@a.rs#L2-L4,L8",
                "@\"with spaces.txt\"",
                "$skill/references/a.md",
                "mchanges:amber1..3"
            ]
        );
        assert!(!has_message_sources(
            r"Use bare.rs and \@literal and \$skill"
        ));
    }

    #[test]
    fn message_references_leave_uppercase_environment_variables_literal() {
        let text = r#"Read $SESSION_TMP/check.rs. $HOME `$_CACHE2/log` $ROOT#L2 and $preview/references/A.md $Mixed_2 ["$SESSION_TMP/check.rs","$PATH","$guide/references/a.md"]"#;
        assert_eq!(
            references(text),
            [
                "$preview/references/A.md",
                "$Mixed_2",
                "$guide/references/a.md"
            ]
        );
        assert!(!has_message_sources(r#"["$SESSION_TMP/check.rs"]"#));
        assert!(matches!(
            parse_reference("$SESSION_TMP/check.rs").unwrap().target,
            Target::Skill(name) if name == "SESSION_TMP/check.rs"
        ));
    }

    #[test]
    fn completion_sources_select_only_explicit_retained_ranges() {
        assert_eq!(
            completion_sources(
                r"Delivered mchanges:amber1,amber3..7 and @file $skill; \mchanges:literal1 is literal."
            ),
            vec!["mchanges:amber1,amber3..7"],
        );
        assert_eq!(
            completion_sources("mchanges:amber1.."),
            vec!["mchanges:amber1.."]
        );
        assert!(completion_sources("No captures: amber1 @file $skill").is_empty());
    }

    #[tokio::test]
    async fn explicit_acquisition_freezes_sources_errors_and_keeps_reset_selection() {
        let (directory, session, step) = fixture().await;
        std::fs::write(
            directory.path().join("first.json"),
            "FIRST @second.md @AGENTS.md",
        )
        .unwrap();
        std::fs::write(directory.path().join("second.md"), "SECOND @third.txt").unwrap();
        std::fs::write(directory.path().join("third.txt"), "THIRD @fourth").unwrap();
        std::fs::write(directory.path().join("fourth"), "EXCLUDED_DEPTH").unwrap();
        std::fs::write(directory.path().join("AGENTS.md"), "HOST_ONLY").unwrap();
        let retained = ReloadSelection {
            sources: vec!["@retained".to_string()],
        };
        session
            .record_retained_context(RetainedContextEvent::ReloadSelection {
                selection: retained.clone(),
            })
            .await;
        let message = "Read @first.json @missing. Keep \\@literal and bare.rs unchanged.";
        let frozen = acquire_message(&session, &step, message, &CancellationToken::new())
            .await
            .unwrap();
        std::fs::write(directory.path().join("first.json"), "CHANGED").unwrap();
        std::fs::write(directory.path().join("missing"), "LATER").unwrap();
        assert!(frozen.starts_with(message));
        for expected in [
            "FIRST",
            "SECOND",
            "THIRD",
            "CONTENT NOT ATTACHED",
            "depth limit",
        ] {
            assert!(frozen.contains(expected), "{frozen}");
        }
        for excluded in ["CHANGED", "LATER", "EXCLUDED_DEPTH", "HOST_ONLY"] {
            assert!(!frozen.contains(excluded));
        }
        assert_eq!(session.reload_selection().await, Some(retained));
    }

    #[tokio::test]
    async fn selected_lines_resolve_nested_sources_beside_the_selected_file() {
        let (directory, session, step) = fixture().await;
        std::fs::create_dir(directory.path().join("sub")).unwrap();
        std::fs::write(
            directory.path().join("sub/first.md"),
            "EXCLUDED @not-selected\nINCLUDED @second.rs\n",
        )
        .unwrap();
        std::fs::write(
            directory.path().join("sub/second.rs"),
            "BESIDE_SOURCE @ignored",
        )
        .unwrap();
        let text = acquire_message(
            &session,
            &step,
            "Read @sub/first.md#L2 @sub/first.md#L9",
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(text.contains("INCLUDED"));
        assert!(text.contains("BESIDE_SOURCE"));
        assert!(text.contains("requested lines 9-9"));
        assert!(!text.contains(r#"Source "@ignored""#));
        assert!(!text.contains("EXCLUDED"));
        assert!(!text.contains("not-selected"));
    }

    #[tokio::test]
    async fn nested_missing_at_tokens_in_markdown_are_silently_skipped() {
        let (directory, session, step) = fixture().await;
        std::fs::write(
            directory.path().join("guide.md"),
            "Use @workspace, @types/react, @starting-style, and @real.txt.\n",
        )
        .unwrap();
        std::fs::write(directory.path().join("real.txt"), "REAL_CONTENT").unwrap();
        let text = acquire_message(
            &session,
            &step,
            "Read @guide.md @explicit-missing.txt",
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(text.contains("REAL_CONTENT"));
        assert!(text.contains(r#"Source "@explicit-missing.txt": CONTENT NOT ATTACHED"#));
        for ignored in ["@workspace", "@types/react", "@starting-style"] {
            assert!(
                !text.contains(&format!(r#"Source "{ignored}""#)),
                "unexpected nested failure for {ignored}: {text}"
            );
        }
    }

    #[tokio::test]
    async fn cancellation_and_capacity_failure_publish_no_partial_sources() {
        let (directory, session, step) = fixture().await;
        std::fs::write(directory.path().join("first"), "SOURCE").unwrap();
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(
            acquire_message(&session, &step, "Read @first", &cancelled)
                .await
                .is_err()
        );
        assert!(check_capacity(MAX_SOURCE_BYTES + 1).is_err());
        let mut output = "x".repeat(MAX_SOURCE_BYTES - 10);
        assert!(append_body(&mut output, "@first", "SOURCE").is_err());
        assert_eq!(output.len(), MAX_SOURCE_BYTES - 10);
        assert_eq!(session.reload_selection().await, None);
    }

    #[tokio::test]
    async fn preload_is_source_output_and_keeps_large_content_in_native_history() {
        let (directory, session, step) = fixture().await;
        let content = format!("{}END_OF_PRELOAD", "content ".repeat(5000));
        std::fs::write(directory.path().join("large"), &content).unwrap();
        preload(
            &session,
            &step,
            &ReloadSelection {
                sources: vec!["@large".to_string()],
            },
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        let history = session.clone_history().await;
        let serialized = serde_json::to_string(&history.raw_items().collect::<Vec<_>>()).unwrap();
        assert!(serialized.contains("END_OF_PRELOAD"));
        assert!(serialized.contains("preload"));
        assert_eq!(session.reload_selection().await, None);
    }
    #[tokio::test]
    async fn recipient_permissions_fail_closed_without_sandbox_runtime_paths() {
        use crate::config::PermissionProfileSnapshot;
        use crate::environment_selection::TurnEnvironmentState;
        use codex_protocol::models::PermissionProfile;
        use codex_protocol::permissions::FileSystemAccessMode;
        use codex_protocol::permissions::FileSystemPath;
        use codex_protocol::permissions::FileSystemSandboxEntry;
        let (directory, session, mut step) = fixture().await;
        std::fs::write(directory.path().join("secret.env"), "DENIED_BYTES").unwrap();
        let profile = PermissionProfile::read_only();
        let mut policy = profile.file_system_sandbox_policy();
        policy.entries.push(FileSystemSandboxEntry {
            path: FileSystemPath::GlobPattern {
                pattern: format!("{}/*.env", directory.path().display()),
            },
            access: FileSystemAccessMode::Deny,
            missing_path_behavior: None,
        });
        let TurnEnvironmentState::Ready(environment) =
            &mut Arc::get_mut(&mut step).unwrap().environments.environments[0]
        else {
            panic!("ready recipient environment");
        };
        environment.config_mut().permission_profile = PermissionProfileSnapshot::legacy(
            PermissionProfile::from_runtime_permissions_with_enforcement(
                profile.enforcement(),
                &policy,
                profile.network_sandbox_policy(),
            ),
        );
        let frozen = acquire_message(
            &session,
            &step,
            "Read @secret.env",
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(frozen.contains("CONTENT NOT ATTACHED"));
        assert!(!frozen.contains("DENIED_BYTES"));
    }

    #[tokio::test]
    async fn selected_lines_clamps_partial_end_overflow_and_rejects_out_of_bounds_start() {
        assert_eq!(
            selected_lines("a\nb\nc\n", &[(2, 10)]).await.unwrap(),
            (Cow::Borrowed("b\nc\n"), vec![(2, 3)])
        );
        assert_eq!(
            selected_lines("a\nb\nc", &[(2, 10)]).await.unwrap(),
            (Cow::Borrowed("b\nc"), vec![(2, 3)])
        );
        assert_eq!(
            selected_lines("a\nb\nc", &[(3, 10)]).await.unwrap(),
            (Cow::Borrowed("c"), vec![(3, 3)])
        );
        assert_eq!(
            selected_lines("a\nb\nc\nd\n", &[(1, 1), (3, 10)])
                .await
                .unwrap(),
            (Cow::Borrowed("a\nc\nd\n"), vec![(1, 1), (3, 4)])
        );
        assert_eq!(
            selected_lines("a\nb\nc", &[(4, 10)]).await.unwrap_err(),
            "requested lines 4-10; source has 3 lines"
        );
        assert_eq!(
            selected_lines("", &[(1, 5)]).await.unwrap_err(),
            "requested lines 1-5; source has 0 lines"
        );
        assert_eq!(
            selected_lines("a\nb\nc", &[(1, 2), (5, 8)]).await.unwrap(),
            (Cow::Borrowed("a\nb\n"), vec![(1, 2)])
        );
        assert_eq!(
            selected_lines("a\nb\nc", &[(5, 8), (10, 12)])
                .await
                .unwrap_err(),
            "requested lines 5-8; source has 3 lines"
        );
    }

    #[tokio::test]
    async fn ranged_chunks_preserve_overlap_and_skip_unselected_bytes() {
        let chunks = [b"skip".as_slice(), b"ped\n", b"a\n\xc3", b"\xa9\nc", b"\n"];
        let stream = futures::stream::iter(chunks.map(Ok::<_, std::convert::Infallible>));
        let (selected, effective) = collect_ranges(stream, &[(3, 4), (2, 3), (9, 10)])
            .await
            .unwrap();
        assert_eq!(selected, "é\nc\na\né\n");
        assert_eq!(effective, vec![(3, 4), (2, 3)]);
    }

    #[test]
    fn parse_reference_accepts_flexible_line_ranges() {
        assert_eq!(
            parse_reference("@foo.rs#L10-20").unwrap().ranges,
            vec![(10, 20)]
        );
        assert_eq!(
            parse_reference("@foo.rs#L01-L05").unwrap().ranges,
            vec![(1, 5)]
        );
        assert_eq!(
            parse_reference("@foo.rs#L0-L5").unwrap().ranges,
            vec![(1, 5)]
        );
        assert!(parse_reference("@foo.rs#L0").is_err());
        assert!(parse_reference("@foo.rs#L0-L0").is_err());
        assert!(parse_reference("@foo.rs#L10-L5").is_err());
    }

    #[tokio::test]
    async fn partially_out_of_bounds_line_range_attaches_available_lines() {
        let (directory, session, step) = fixture().await;
        std::fs::write(directory.path().join("sample.txt"), "LINE1\nLINE2\nLINE3\n").unwrap();
        let text = acquire_message(
            &session,
            &step,
            "Read @sample.txt#L2-L10 @sample.txt#L4-L10",
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(text.contains("Source \"@sample.txt#L2-L3\":\nLINE2\nLINE3\n"));
        assert!(!text.contains("LINE1"));
        assert!(
            text.contains(
                "Source \"@sample.txt#L4-L10\": CONTENT NOT ATTACHED: \"requested lines 4-10; source has 3 lines\""
            ),
            "{text}"
        );
    }

    #[tokio::test]
    async fn effective_ranges_strip_skipped_clamp_eof_and_normalize_flexible_ranges() {
        let (directory, session, step) = fixture().await;
        std::fs::write(directory.path().join("a.txt"), "LINE1\nLINE2\nLINE3\n").unwrap();

        let skipped = acquire_message(
            &session,
            &step,
            "Read @a.txt#L9,L2-L3",
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(
            skipped.contains("Source \"@a.txt#L2-L3\":\nLINE2\nLINE3\n"),
            "{skipped}"
        );
        assert!(!skipped.contains("LINE1"), "{skipped}");

        let clamped = acquire_message(
            &session,
            &step,
            "Read @a.txt#L1-L100,L2-L3",
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(
            clamped.contains("Source \"@a.txt#L1-L3,L2-L3\":\nLINE1\nLINE2\nLINE3\nLINE2\nLINE3\n"),
            "{clamped}"
        );

        let normalized = acquire_message(
            &session,
            &step,
            "Read @a.txt#L0-L2",
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(
            normalized.contains("Source \"@a.txt#L1-L2\":\nLINE1\nLINE2\n"),
            "{normalized}"
        );
        assert!(!normalized.contains("LINE3"), "{normalized}");

        let mut outcomes = Vec::new();
        let selection = acquire_selection(
            &session,
            &step,
            &ReloadSelection {
                sources: vec!["@a.txt#L9,L2-L3".to_owned(), "@a.txt#L3-L10".to_owned()],
            },
            &CancellationToken::new(),
            Some(&mut outcomes),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(
            selection.contains("Source \"@a.txt#L2-L3\":\nLINE2\nLINE3\n"),
            "{selection}"
        );
        assert!(
            selection.contains("Source \"@a.txt#L3\":\nLINE3\n"),
            "{selection}"
        );
        assert_eq!(
            outcomes
                .iter()
                .map(|outcome| outcome.reference.as_str())
                .collect::<Vec<_>>(),
            vec!["@a.txt#L9,L2-L3", "@a.txt#L3-L10"]
        );

        std::fs::create_dir_all(directory.path().join("@scope/pkg")).unwrap();
        std::fs::write(
            directory.path().join("@scope/pkg/notes.md"),
            "SCOPED1\nSCOPED2\n",
        )
        .unwrap();
        let scoped = acquire_message(
            &session,
            &step,
            "Read @./@scope/pkg/notes.md#L1-L5",
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(
            scoped.contains("Source \"@./@scope/pkg/notes.md#L1-L2\":\nSCOPED1\nSCOPED2\n"),
            "{scoped}"
        );
    }
}
