use super::*;
use pretty_assertions::assert_eq;

#[test]
fn answer_ui_shared_view_streams_before_the_answer_finishes() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../../testdata/intelligent-ui.json")).unwrap();
    let source = fixture["source"].as_str().unwrap();
    let mut response = format!("Start\n```mekugi-ui\n{source}\n```\nEnd");
    let mut stream = AnswerStream::default();
    let mut visible = String::new();
    for c in response.chars() {
        visible.push_str(&stream.push_str(&c.to_string()).visible_text);
    }
    assert_eq!(stream.finish(), AssistantTextChunk::default());
    let frozen = visible
        .strip_prefix("Start\n```mekugi-view\n")
        .unwrap()
        .strip_suffix("\n```\nEnd")
        .unwrap();
    let view: serde_json::Value = serde_json::from_str(frozen).unwrap();
    assert_eq!(view, fixture["view"]);
    compile_answer(&mut response);
    assert_eq!(visible, response);
}

#[test]
fn answer_ui_keeps_ordinary_text_live_and_examples_literal() {
    let mut parser = AnswerStream::default();
    assert_eq!(parser.push_str("Write ").visible_text, "Write ");
    let prose = "`example`\n  ~~~md\n```mekugi-ui\n<Text>quoted</Text>\n```\n  ~~~\n";
    let mut streamed = String::new();
    for c in prose.chars() {
        streamed.push_str(&parser.push_str(&c.to_string()).visible_text);
    }
    assert_eq!(streamed, prose);
    let mut example = format!("Write {prose}");
    compile_answer(&mut example);
    assert_eq!(example, format!("Write {prose}"));
    let chunk = parser.push_str("```mekugi-ui\r\n<Text>Hello</Text>\r\n```\r\n");
    assert!(chunk.visible_text.starts_with("```mekugi-view\n"));
    assert!(chunk.visible_text.ends_with("\n```\n"));
}

#[test]
fn answer_ui_bad_or_incomplete_blocks_emit_ui_error() {
    for source in [
        "```mekugi-ui\n<Text>".to_string(),
        "```mekugi-ui\n<Unknown />\n```\nAfter".to_string(),
        format!(
            "```mekugi-ui\n{}\n```",
            "x".repeat(MAX_FIGURE_JSON_BYTES + 1)
        ),
    ] {
        let mut actual = source.clone();
        let compiled = compile_answer_with_errors(&mut actual);
        assert!(!compiled.errors.is_empty(), "expected error for {source}");
        assert!(actual.contains("```mekugi-view\n"), "{actual}");
        assert!(actual.contains("\"type\":\"ui_error\""), "{actual}");
        assert!(!actual.contains("```jsx\n"), "{actual}");
    }
    let mut raw = "```mekugi-view\n{}\n```".to_string();
    compile_answer(&mut raw);
    assert_eq!(raw, "```json\n{}\n```");
}

#[test]
fn answer_ui_exposes_partial_lines_before_the_closing_fence() {
    let mut stream = AnswerStream::default();
    let start = stream.push_str("Before\n```mekugi-ui\n<Stack><Heading>半");
    assert_eq!(start.visible_text, "Before\n");
    let first = stream.preview().unwrap();
    assert_eq!((first.revision, first.start, first.remove), (1, 0, 0));
    let mut raw = first.insert;
    assert!(raw.contains("半"));
    assert!(stream.preview_deadline().is_none());
    for (i, delta) in [
        "径",
        "</Heading>\n<Metric label=\"n\" value={12",
        "3}/></Stack>\n``",
    ]
    .iter()
    .enumerate()
    {
        assert!(stream.push_str(delta).is_empty());
        let part = stream.preview().unwrap();
        assert_eq!(part.revision, i as u32 + 2);
        let start = part.start as usize;
        raw.replace_range(start..start + part.remove as usize, &part.insert);
        let data: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(raw.contains("半径"));
        if i == 1 {
            assert_eq!(data["nodes"][0]["children"][1]["kind"], "Pending");
            assert!(!raw.contains("12"));
        }
    }
    let sealed = stream.push_str("`\nAfter");
    assert!(sealed.visible_text.contains("123"));
    assert!(sealed.visible_text.ends_with("\n```\nAfter"));
    assert_eq!(stream.preview(), None);
}

#[test]
fn answer_ui_recovery_keeps_usable_widgets_and_unparsed_source() {
    for ending in ["", "\n```\n"] {
        let source = format!("```mekugi-ui\n<Text>Earlier</Text>\n<Metric value={{123{ending}");
        let mut stream = AnswerStream::default();
        let mut visible = String::new();
        for ch in source.chars() {
            visible.push_str(&stream.push_str(&ch.to_string()).visible_text);
        }
        visible.push_str(&stream.finish().visible_text);
        let mut replay = source.clone();
        compile_answer(&mut replay);
        assert_eq!(visible, replay);
        assert!(visible.starts_with("```mekugi-view\n"));
        assert!(visible.contains("Earlier"));
        assert!(visible.contains("\"type\":\"ui_error\""));
        assert!(visible.contains("<Metric value={123"));
        assert!(!visible.contains("```jsx\n"));
        assert!(!visible.contains("Pending"));
    }
}

#[test]
fn core_ref_resolver_resolves_workspace_code_and_images() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src_dir = dir.path().join("src");
    std::fs::create_dir_all(&src_dir).expect("mkdir");
    std::fs::write(
        src_dir.join("main.rs"),
        "fn first() {}\nfn second() {}\nfn third() {}\n",
    )
    .expect("write rs");
    std::fs::write(
        dir.path().join("shot.png"),
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR",
    )
    .expect("write png");

    let resolver = std::sync::Arc::new(CoreRefResolver::new(
        dir.path().to_path_buf(),
        dir.path().to_path_buf(),
        None,
        None,
    ));
    let mut stream = AnswerStream::with_resolver(resolver);
    let source = concat!(
        "```mekugi-ui\n",
        "<Code path=\"src/main.rs\" lines=\"2-3\" />\n",
        "<Image src=\"shot.png\" alt=\"Shot\" />\n",
        "<Code path=\"../escape.rs\" />\n",
        "```\n",
    );
    let mut out = stream.push_str(source).visible_text;
    out.push_str(&stream.finish().visible_text);
    assert!(out.contains("fn second() {}\\nfn third() {}"));
    assert!(out.contains("\"title\":\"src/main.rs:2-3\""));
    assert!(out.contains("shot.png"));
    // Unresolved path outside workspace must not gain a resolved text prop.
    assert!(!out.contains("\"path\":\"../escape.rs\",\"text\""));
}
