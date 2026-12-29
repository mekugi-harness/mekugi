//! A recovery edits one in-memory module. Hunk coordinates always refer to
//! the failed revision, not the output of an earlier hunk.

use std::cell::LazyCell;

pub(super) fn apply(source: &str, diff: &str) -> Result<String, String> {
    let lines: Vec<_> = source.split_inclusive('\n').collect();
    let searchable = LazyCell::new(|| line_key(&lines));
    let mut patch = diff.lines().peekable();
    if patch.next_if_eq(&"*** Begin Patch").is_some() && patch.next_back() != Some("*** End Patch")
    {
        return Err("expected *** End Patch".into());
    }
    let mut output = String::with_capacity(source.len());
    let mut cursor = 0;
    while let Some(header) = patch.next() {
        let mut before = Vec::new();
        let mut after = Vec::new();
        while let Some(line) = patch.next_if(|s| !s.starts_with("@@")) {
            if ["--- ", "+++ ", "---\t", "+++\t"]
                .iter()
                .any(|prefix| line.starts_with(prefix))
            {
                return Err("recovery edits one script; omit file headers".into());
            }
            match line.as_bytes().first() {
                Some(b'-') => before.push(&line[1..]),
                Some(b'+') => after.push((&line[1..], before.len().saturating_sub(1))),
                Some(b' ') => {
                    // Keep the exact line ending of each context line.
                    after.push((&line[1..], before.len()));
                    before.push(&line[1..]);
                }
                _ => return Err("expected -old, +new or space-prefixed context".into()),
            }
        }
        if before.iter().eq(after.iter().map(|(line, _)| line)) {
            return Err("each recovery hunk must change the script".into());
        }
        let start = if header == "@@" {
            unique_start(&searchable, &before)?
        } else {
            numbered_start(&lines, header, &before)?
        };
        if start < cursor {
            return Err("recovery hunks must be ordered and non-overlapping".into());
        }
        output.extend(lines[cursor..start].iter().copied());
        cursor = start + before.len();
        for (line, offset) in after {
            let ending = lines.get(start + offset).or_else(|| lines.last());
            let newline = if ending.is_some_and(|line| line.ends_with("\r\n")) {
                "\r\n"
            } else {
                "\n"
            };
            // An insertion after an unterminated final line needs a separator.
            if !output.is_empty() && !output.ends_with('\n') {
                output.push_str(newline);
            }
            output.push_str(line);
            output.push_str(newline);
        }
    }
    output.extend(lines[cursor..].iter().copied());
    if !source.ends_with('\n') && output.ends_with('\n') {
        output.truncate(without_ending(&output).len());
    }
    if output == source || output.trim().is_empty() {
        return Err("recovery requires a nonempty, changed script".into());
    }
    // A smaller failed revision must not retain the old allocation.
    output.shrink_to_fit();
    Ok(output)
}

fn without_ending(line: &str) -> &str {
    line.strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .unwrap_or(line)
}

// Frame complete lines so substring search cannot match partial lines. A
// forward and reverse search also detect overlapping matches without
// comparing a long repeated prefix at every possible starting line.
fn line_key(lines: &[&str]) -> String {
    let mut key = String::from("\n");
    for line in lines {
        key.push_str(without_ending(line));
        key.push('\n');
    }
    key
}

fn unique_start(source: &str, before: &[&str]) -> Result<usize, String> {
    if before.is_empty() {
        return Err("an insertion needs @@ <line> or unique context".into());
    }
    let needle = line_key(before);
    let offset = source.find(&needle).ok_or("recovery context not found")?;
    if source.rfind(&needle) != Some(offset) {
        return Err("ambiguous recovery context; use @@ <line>".into());
    }
    Ok(source[..offset].bytes().filter(|&b| b == b'\n').count())
}

fn numbered_start(lines: &[&str], header: &str, before: &[&str]) -> Result<usize, String> {
    let Some(index) = header
        .strip_prefix("@@ ")
        .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1))
    else {
        return Err("expected @@ or @@ <1-based line>".into());
    };
    let window = lines.get(index..).and_then(|tail| tail.get(..before.len()));
    if let Some(window) = window
        && window
            .iter()
            .map(|line| without_ending(line))
            .eq(before.iter().copied())
    {
        return Ok(index);
    }
    Err(format!("recovery mismatch at line {}", index + 1))
}

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;
