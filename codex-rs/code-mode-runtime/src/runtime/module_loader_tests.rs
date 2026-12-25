//! Checks that tool response delivery preserves live results without rooting discarded values.

use std::collections::HashMap;
use std::sync::mpsc as std_mpsc;

use codex_code_mode_protocol::CodeModeToolResult;
use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::sync::mpsc;

use super::super::RuntimeState;
use super::super::value::v8_value_to_json;
use super::evaluate_main_module;
use super::resolve_tool_response;
use crate::v8_init::ensure_v8_initialized;

#[test]
fn discarded_tool_response_is_collectible_before_cell_ends() {
    ensure_v8_initialized().expect("initialize V8");
    let isolate = &mut v8::Isolate::new(v8::CreateParams::default());
    v8::scope!(let scope, isolate);
    let context = v8::Context::new(scope, Default::default());
    let scope = &mut v8::ContextScope::new(scope, context);
    let (event_tx, _event_rx) = mpsc::unbounded_channel();
    let (runtime_command_tx, _runtime_command_rx) = std_mpsc::channel();
    scope.set_slot(RuntimeState {
        event_tx: event_tx.into(),
        pending_tool_calls: HashMap::new(),
        pending_timeouts: HashMap::new(),
        stored_values: HashMap::new(),
        stored_value_writes: HashMap::new(),
        enabled_tools: Default::default(),
        next_tool_call_id: 1,
        next_timeout_id: 1,
        tool_call_id: "cell".to_string(),
        runtime_command_tx,
        exit_requested: false,
        deferred_errors: Vec::new(),
        omitted_deferred_errors: 0,
    });

    let promise = {
        v8::scope!(let scope, scope);
        let resolver = v8::PromiseResolver::new(scope).expect("create tool promise");
        let promise = resolver.get_promise(scope);
        let resolver = v8::Global::new(scope, resolver);
        scope
            .get_slot_mut::<RuntimeState>()
            .expect("runtime state")
            .pending_tool_calls
            .insert("tool".to_string(), resolver);
        v8::Global::new(scope, promise)
    };
    let response = json!({"content": [{"type": "text", "text": "tool result"}]});
    let result = CodeModeToolResult::McpCallToolResult(response.clone());
    resolve_tool_response(scope, "tool", Ok(result)).expect("resolve tool promise");
    scope.perform_microtask_checkpoint();
    scope.low_memory_notification();

    let weak_result = {
        v8::scope!(let scope, scope);
        let promise = v8::Local::new(scope, &promise);
        assert_eq!(promise.state(), v8::PromiseState::Fulfilled);
        let result = promise.result(scope);
        assert!(super::super::mcp_result::can_omit_fallback(scope, result));
        assert_eq!(v8_value_to_json(scope, result), Ok(Some(response)));
        v8::Weak::new(scope, result)
    };
    drop(promise);
    scope.low_memory_notification();

    assert!(weak_result.is_empty(), "discarded response is still rooted");
}

#[test]
fn compile_syntax_error_includes_line_column_excerpt_and_template_hint() {
    ensure_v8_initialized().expect("initialize V8");
    let isolate = &mut v8::Isolate::new(v8::CreateParams::default());
    v8::scope!(let scope, isolate);
    let context = v8::Context::new(scope, Default::default());
    let scope = &mut v8::ContextScope::new(scope, context);

    let err = evaluate_main_module(scope, "const a = 1;\nconst s = `echo ${foo bar}`;\n")
        .expect_err("expected template syntax error");
    assert!(err.contains("SyntaxError:"), "missing SyntaxError: {err}");
    assert!(err.contains("line 2, column"), "missing line/col: {err}");
    assert!(
        err.contains("2 | const s ="),
        "missing source excerpt: {err}"
    );
    assert!(
        err.contains("Tip: JS template literals interpolate"),
        "missing template hint: {err}"
    );
}

#[test]
fn compile_syntax_error_without_backticks_omits_template_hint() {
    ensure_v8_initialized().expect("initialize V8");
    let isolate = &mut v8::Isolate::new(v8::CreateParams::default());
    v8::scope!(let scope, isolate);
    let context = v8::Context::new(scope, Default::default());
    let scope = &mut v8::ContextScope::new(scope, context);

    let err = evaluate_main_module(scope, "const x = ;\n").expect_err("expected syntax error");
    assert!(err.contains("SyntaxError:"), "missing SyntaxError: {err}");
    assert!(err.contains("line 1, column"), "missing line/col: {err}");
    assert!(
        err.contains("1 | const x = ;"),
        "missing source excerpt: {err}"
    );
    assert!(
        !err.contains("Tip: JS template literals interpolate"),
        "unexpected template hint: {err}"
    );
}

#[test]
fn compile_syntax_error_octal_escape_in_template_recommends_string_raw() {
    ensure_v8_initialized().expect("initialize V8");
    let isolate = &mut v8::Isolate::new(v8::CreateParams::default());
    v8::scope!(let scope, isolate);
    let context = v8::Context::new(scope, Default::default());
    let scope = &mut v8::ContextScope::new(scope, context);

    let err = evaluate_main_module(scope, "const cmd = `sed -E 's/(foo)/\\1/'`;\n")
        .expect_err("expected octal escape syntax error");
    assert!(err.contains("SyntaxError:"), "missing SyntaxError: {err}");
    assert!(
        err.contains("String.raw`...`"),
        "missing String.raw tip: {err}"
    );
    assert!(
        err.contains("backslashes"),
        "missing backslash explanation: {err}"
    );
}
