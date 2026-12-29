use super::*;
use codex_code_mode_protocol::MAX_RECOVERY_BYTES;
use pretty_assertions::assert_eq;

fn padded(source: &str, chars: usize, padding: char) -> String {
    format!(
        "{source}\n//{}",
        padding
            .to_string()
            .repeat(chars - source.chars().count() - 3)
    )
}

async fn assert_eligible(
    source: String,
    delegate: Arc<dyn CodeModeSessionDelegate>,
    tools: Vec<ToolDefinition>,
    expected: bool,
) {
    let request = ExecuteRequest {
        enabled_tools: tools,
        yield_time_ms: None,
        ..execute_request(&source)
    };
    let response = InProcessCodeModeSession::new()
        .execute(request, delegate, None)
        .await
        .unwrap()
        .initial_response()
        .await
        .unwrap();
    let RuntimeResponse::Result {
        can_recover,
        error_text: Some(_),
        ..
    } = response
    else {
        panic!("expected a failed cell: {response:?}");
    };
    assert_eq!(can_recover, expected, "{}", source.lines().next().unwrap());
}

#[tokio::test]
async fn eligibility_is_based_on_executed_effects_not_source_text_or_error_classes() {
    for (source, expected) in [
        ("store('x', 1); const invalid = ;", true),
        ("text(load('x')); missing()", true),
        ("await fs.readFile('x','utf8'); missing()", true),
        ("await utils.replaceFile('x', 'not present', 'y')", true),
        ("store('x', 1); missing()", false),
        ("store('x', 1); throw new SyntaxError()", false),
        ("await fs.writeFile('x','changed'); missing()", false),
        ("fs.rm('x'); missing()", false),
        ("await fs.copyFile('x', 'y'); missing()", false),
        ("await fs.rename('x','y'); missing()", false),
        ("await fs.chmod('x', 0o644); missing()", false),
        ("await fs.mkdir('x'); missing()", false),
    ] {
        assert_eligible(
            padded(source, 1500, 'x'),
            Arc::new(RecordingFsDelegate::default()),
            vec![],
            expected,
        )
        .await;
    }
}

#[tokio::test]
async fn eligibility_counts_characters_but_caps_retained_bytes() {
    for (size, pad, expected) in [
        (1499, 'x', false),
        (1499, '好', false),
        (1500, '好', true),
        (MAX_RECOVERY_BYTES, 'x', true),
        (MAX_RECOVERY_BYTES + 1, 'x', false),
    ] {
        assert_eligible(
            padded("missing()", size, pad),
            Arc::new(NoopCodeModeSessionDelegate),
            vec![],
            expected,
        )
        .await;
    }
}

#[tokio::test]
async fn shell_messaging_and_unknown_tools_disable_recovery_even_if_not_awaited() {
    for tool in [
        ToolName::plain("exec_command"),
        ToolName::plain("send_message_to_user_async"),
        ToolName::namespaced("sbx", "write"),
        ToolName::namespaced("mcp", "view_image"),
    ] {
        let definition = ToolDefinition {
            tool_name: tool,
            ..echo_tool()
        };
        assert_eligible(
            padded("tools.echo({}); throw new Error('late')", 1500, 'x'),
            Arc::new(ReleasableToolDelegate::default()),
            vec![definition],
            false,
        )
        .await;
    }
}
