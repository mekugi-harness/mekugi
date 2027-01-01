use super::*;
use pretty_assertions::assert_eq;

fn stream(parts: &[&str]) -> Vec<String> {
    let mut title = ReasoningTitle::default();
    let mut seen = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        for ch in part.chars() {
            if title.append("r", index as i64, ch.encode_utf8(&mut [0; 4])) {
                seen.extend(title.get().map(str::to_owned));
            }
        }
    }
    let parts: Vec<_> = parts.iter().map(|part| (*part).to_owned()).collect();
    title.complete("r", &parts);
    if seen.last().map(String::as_str) != title.get() {
        seen.extend(title.get().map(str::to_owned));
    }
    seen
}

#[test]
fn streamed_titles_publish_once_complete() {
    for (parts, expected) in [
        (
            &[
                "**Inspecting `parser`**\n\nBody text.",
                "**Checking tests**\n\n<!-- -->",
            ][..],
            &["Inspecting parser", "Checking tests"][..],
        ),
        (
            &["**First**\n\nBody.\n\n## Second ##\n\nMore.\n**Note** inline"],
            &["First", "Second"],
        ),
        (
            &["Tracing the producer\n\nDetails."],
            &["Tracing the producer"],
        ),
        (&["No newline yet"], &["No newline yet"]),
        (
            &["- a bullet\n1. a step\n```\n**code**\n```\nReading the roster\n"],
            &["Reading the roster"],
        ),
        (&["", "\n\n"], &[]),
    ] {
        assert_eq!(stream(parts), expected, "{parts:?}");
    }
}

#[test]
fn long_paragraphs_publish_one_bounded_title() {
    let titles = stream(&["界 checking ".repeat(100).as_str()]);
    assert_eq!(titles.len(), 1);
    assert!(titles[0].len() <= MAX_LABEL_BYTES && titles[0].ends_with('…'));
}

#[test]
fn a_new_part_completes_an_open_line() {
    let mut title = ReasoningTitle::default();
    assert!(!title.append("r", 0, "Tracing the producer"));
    assert!(title.append("r", 1, ""));
    assert_eq!(title.get(), Some("Tracing the producer"));
}

#[test]
fn empty_reasoning_keeps_the_previous_title() {
    let mut title = ReasoningTitle::default();
    title.complete("a", &["**Reading specs**".into()]);
    title.append("b", 0, "");
    title.complete("b", &[]);
    assert_eq!(title.get(), Some("Reading specs"));
}
