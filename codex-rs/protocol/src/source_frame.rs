//! Byte-delimited source bodies. Headers and nested marker lookalikes are not source text.

use std::ops::Range;

use crate::models::FunctionCallOutputBody;
use crate::models::FunctionCallOutputContentItem;

const OPEN: &str = "<mekugi-source-v1 bytes=\"";
const CLOSE: &str = "\n</mekugi-source-v1>";

struct Body {
    reference: String,
    range: Range<usize>,
}

/// Frame source text while keeping headers and diagnostics outside source bytes.
pub fn envelope(payload: &str, bodies: &[(usize, usize)]) -> String {
    let ranges = bodies
        .iter()
        .map(|(start, end)| format!("{start}:{end}"))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{OPEN}{}\" bodies=\"{ranges}\">\n{payload}{CLOSE}",
        payload.len()
    )
}

/// Projects only validated source bodies, retaining framing and failures verbatim.
/// Returns `None` when the text contains no complete source envelope.
pub fn project(text: &str, mut project_body: impl FnMut(&str, &str) -> String) -> Option<String> {
    let mut cursor = 0;
    let mut result = String::new();
    let mut found = false;
    while let Some(relative) = text[cursor..].find(OPEN) {
        let start = cursor + relative;
        let Some((payload, bodies, end)) = parse(&text[start..]) else {
            // A malformed outer envelope must not expose nested lookalikes as sources.
            break;
        };
        found = true;
        result.push_str(&text[cursor..start]);
        let mut output = String::new();
        let mut ranges = Vec::new();
        let mut position = 0;
        for body in bodies {
            output.push_str(&payload[position..body.range.start]);
            let replacement = project_body(&body.reference, &payload[body.range.clone()]);
            let start = output.len();
            output.push_str(&replacement);
            ranges.push((start, output.len()));
            position = body.range.end;
        }
        output.push_str(&payload[position..]);
        result.push_str(&envelope(&output, &ranges));
        cursor = start + end;
    }
    if !found {
        return None;
    }
    result.push_str(&text[cursor..]);
    Some(result)
}

/// Older foreign mail appended a source frame without recording the authored length.
pub fn split_appended_sources(text: &str) -> (&str, &str) {
    for (start, _) in text.match_indices(OPEN) {
        let Some((authored, preamble)) = text[..start].rsplit_once("\n\n") else {
            continue;
        };
        // The single-line preamble was renamed from "Reloaded context" to "Source content".
        if preamble.is_empty()
            || preamble.strip_suffix('\n').is_some_and(|line| {
                !line.contains('\n')
                    && (line.starts_with("Reloaded context (tool output).")
                        || line.starts_with("Source content (tool output)."))
            })
        {
            return (authored, &text[start..]);
        }
    }
    (text, "")
}

pub fn contains_envelope(text: &str) -> bool {
    text.find(OPEN)
        .is_some_and(|start| parse(&text[start..]).is_some())
}

/// A source belongs to this item only. Output ranges are UTF-8 bytes in the
/// original string (null part) or the indexed input_text part. Image indices
/// address input_image parts, never paths. Mail and reload omit the original
/// output, so they carry a bounded excerpt and the full source byte count.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
    ts_rs::TS,
)]
#[serde(tag = "type", rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub enum SourceContent {
    Output {
        part: Option<usize>,
        start: usize,
        end: usize,
    },
    Image {
        part: usize,
    },
    Preview {
        text: String,
        bytes: usize,
    },
}

/// Bound the extra transcript bytes across all sources in one delivery.
#[derive(Default)]
pub struct SourcePreviews {
    used: usize,
}

impl SourcePreviews {
    pub fn preview(&mut self, body: &str) -> Option<SourceContent> {
        let limit = (64 * 1024 - self.used).min(8 * 1024);
        let end = body.floor_char_boundary(limit);
        if end == 0 && !body.is_empty() {
            return None;
        }
        self.used += end;
        Some(SourceContent::Preview {
            text: body[..end].to_owned(),
            bytes: body.len(),
        })
    }

    pub fn receipts(&mut self, text: &str) -> Vec<SourceReceipt> {
        receipts(text, |range| self.preview(&text[range]))
    }
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
    ts_rs::TS,
)]
#[ts(export_to = "v2/")]
pub struct SourceReceipt {
    pub reference: String,
    pub diagnostic: Option<String>,
    #[serde(default)]
    pub content: Option<SourceContent>,
}

/// Keep large outputs in place, including the original media metadata.
pub fn output_receipts(output: &FunctionCallOutputBody) -> Vec<SourceReceipt> {
    let text_receipts = |text: &str, part| {
        receipts(text, |Range { start, end }| {
            Some(SourceContent::Output { part, start, end })
        })
    };
    match output {
        FunctionCallOutputBody::Text(text) => text_receipts(text, None),
        FunctionCallOutputBody::ContentItems(parts) => {
            let mut sources = Vec::new();
            for (part, item) in parts.iter().enumerate() {
                let (kind, content) = match item {
                    FunctionCallOutputContentItem::InputText { text } if text.contains(OPEN) => {
                        sources.extend(text_receipts(text, Some(part)));
                        continue;
                    }
                    FunctionCallOutputContentItem::InputText { text } => (
                        "Text",
                        SourceContent::Output {
                            part: Some(part),
                            start: 0,
                            end: text.len(),
                        },
                    ),
                    FunctionCallOutputContentItem::InputImage { .. } => {
                        ("Image", SourceContent::Image { part })
                    }
                    FunctionCallOutputContentItem::EncryptedContent { .. }
                    | FunctionCallOutputContentItem::InputAudio { .. } => continue,
                };
                sources.push(SourceReceipt {
                    reference: format!("{kind} {}", part + 1),
                    diagnostic: None,
                    content: Some(content),
                });
            }
            sources
        }
    }
}

/// Read receipts from host-supplied source context only. Skip each body by
/// its validated byte range: source files may themselves contain frames.
fn receipts(
    text: &str,
    mut content: impl FnMut(Range<usize>) -> Option<SourceContent>,
) -> Vec<SourceReceipt> {
    let mut receipts = Vec::new();
    let mut offset = 0;
    while let Some(relative) = text[offset..].find(OPEN) {
        let start = offset + relative;
        let Some((payload, bodies, end)) = parse(&text[start..]) else {
            break;
        };
        let base = start + end - CLOSE.len() - payload.len();
        let mut cursor = 0;
        for body in bodies {
            failed_receipts(&payload[cursor..body.range.start], &mut receipts);
            receipts.push(SourceReceipt {
                reference: body.reference,
                diagnostic: None,
                content: content(base + body.range.start..base + body.range.end),
            });
            cursor = body.range.end;
        }
        failed_receipts(&payload[cursor..], &mut receipts);
        offset = start + end;
    }
    receipts
}

fn failed_receipts(headers: &str, receipts: &mut Vec<SourceReceipt>) {
    for line in headers
        .lines()
        .filter_map(|line| line.strip_prefix("Source "))
    {
        let mut reference = serde_json::Deserializer::from_str(line).into_iter::<String>();
        if let Some(Ok(name)) = reference.next()
            && let Some(error) =
                line[reference.byte_offset()..].strip_prefix(": CONTENT NOT ATTACHED: ")
            && let Ok(diagnostic) = serde_json::from_str(error)
        {
            receipts.push(SourceReceipt {
                reference: name,
                diagnostic: Some(diagnostic),
                content: None,
            });
        }
    }
}

fn parse(text: &str) -> Option<(&str, Vec<Body>, usize)> {
    let header_end = text.find(">\n")?;
    let header = text.get(OPEN.len()..header_end)?.strip_suffix('"')?;
    let (length, ranges) = header.split_once("\" bodies=\"")?;
    let length = length.parse::<usize>().ok()?;
    let payload_start = header_end.checked_add(2)?;
    let payload_end = payload_start.checked_add(length)?;
    let payload = text.get(payload_start..payload_end)?;
    if !text.get(payload_end..)?.starts_with(CLOSE) {
        return None;
    }
    let mut bodies = Vec::new();
    let mut previous = 0;
    for range in ranges.split(',').filter(|range| !range.is_empty()) {
        let (start, end) = range.split_once(':')?;
        let start = start.parse::<usize>().ok()?;
        let end = end.parse::<usize>().ok()?;
        if start < previous || start > end || payload.get(start..end).is_none() {
            return None;
        }
        let prefix = payload.get(previous..start)?.strip_suffix(":\n")?;
        let (_, reference) = prefix.rsplit_once("\nSource ")?;
        let reference = serde_json::from_str::<String>(reference).ok()?;
        bodies.push(Body {
            reference,
            range: start..end,
        });
        previous = end;
    }
    Some((payload, bodies, payload_end + CLOSE.len()))
}

#[cfg(test)]
#[path = "source_frame_tests.rs"]
mod tests;
