use codex_code_mode_protocol::CodeModeToolResult;

use super::CompletionState;
use super::RuntimeState;
use super::value::json_to_v8;
use super::value::value_to_error_text;

pub(super) fn evaluate_main_module(
    scope: &mut v8::PinScope<'_, '_>,
    source_text: &str,
) -> Result<Option<v8::Global<v8::Promise>>, String> {
    let tc = std::pin::pin!(v8::TryCatch::new(scope));
    let mut tc = tc.init();
    let source = v8::String::new(&tc, source_text)
        .ok_or_else(|| "failed to allocate exec source".to_string())?;
    let origin = script_origin(&mut tc, "exec_main.mjs")?;
    let mut source = v8::script_compiler::Source::new(source, Some(&origin));
    let module = v8::script_compiler::compile_module(&tc, &mut source).ok_or_else(|| {
        let base = tc
            .exception()
            .map(|exception| value_to_error_text(&mut tc, exception))
            .unwrap_or_else(|| "unknown code mode exception".to_string());
        let location = tc.message().and_then(|msg| {
            let line = msg.get_line_number(&tc)?;
            let col = msg.get_start_column() + 1;
            let src_line = msg
                .get_source_line(&tc)
                .map(|s| s.to_rust_string_lossy(&tc))
                .or_else(|| {
                    source_text
                        .lines()
                        .nth(line.saturating_sub(1))
                        .map(str::to_string)
                });
            Some((line, col, src_line))
        });
        format_compile_syntax_error(&base, location, source_text)
    })?;
    module
        .instantiate_module(&tc, resolve_module_callback)
        .ok_or_else(|| {
            tc.exception()
                .map(|exception| value_to_error_text(&mut tc, exception))
                .unwrap_or_else(|| "unknown code mode exception".to_string())
        })?;
    let result = match module.evaluate(&tc) {
        Some(result) => result,
        None => {
            if let Some(exception) = tc.exception() {
                return Err(value_to_error_text(&mut tc, exception));
            }
            return Err("unknown code mode exception".to_string());
        }
    };
    tc.perform_microtask_checkpoint();

    if result.is_promise() {
        let promise = v8::Local::<v8::Promise>::try_from(result)
            .map_err(|_| "failed to read exec promise".to_string())?;
        return Ok(Some(v8::Global::new(&tc, promise)));
    }

    Ok(None)
}

pub(super) fn resolve_tool_response(
    scope: &mut v8::PinScope<'_, '_>,
    id: &str,
    response: Result<CodeModeToolResult, String>,
) -> Result<(), String> {
    let resolver = {
        let state = scope
            .get_slot_mut::<RuntimeState>()
            .ok_or_else(|| "runtime state unavailable".to_string())?;
        state.pending_tool_calls.remove(id)
    }
    .ok_or_else(|| format!("unknown tool call `{id}`"))?;

    // Release delivery handles before the cell ends; live promises retain their results.
    v8::scope!(let scope, scope);
    let tc = std::pin::pin!(v8::TryCatch::new(scope));
    let mut tc = tc.init();
    let resolver = v8::Local::new(&tc, &resolver);
    match response {
        Ok(result) => {
            let value = match result {
                CodeModeToolResult::Shell { value, headers } => {
                    super::shell_result::to_v8(&mut tc, value, &headers)
                }
                CodeModeToolResult::McpCallToolResult(value) => json_to_v8(&mut tc, &value)
                    .inspect(|result| super::mcp_result::mark(&mut tc, *result)),
                CodeModeToolResult::Json(value) => json_to_v8(&mut tc, &value),
            }
            .ok_or_else(|| "failed to serialize tool response".to_string())?;
            resolver.resolve(&tc, value);
        }
        Err(error_text) => {
            let value = v8::String::new(&tc, &error_text)
                .ok_or_else(|| "failed to allocate tool error".to_string())?;
            resolver.reject(&tc, value.into());
        }
    }
    if tc.has_caught() {
        return Err(tc
            .exception()
            .map(|exception| value_to_error_text(&mut tc, exception))
            .unwrap_or_else(|| "unknown code mode exception".to_string()));
    }
    Ok(())
}

pub(super) fn completion_state(
    scope: &mut v8::PinScope<'_, '_>,
    pending_promise: Option<&v8::Global<v8::Promise>>,
) -> CompletionState {
    // Termination during a microtask can leave the module promise pending.
    // This isolate belongs to the exiting cell; never pump or await it again.
    if scope
        .get_slot::<RuntimeState>()
        .is_some_and(|state| state.exit_requested)
    {
        return CompletionState::Completed { error_text: None };
    }

    let Some(pending_promise) = pending_promise else {
        return CompletionState::Completed { error_text: None };
    };

    let promise = v8::Local::new(scope, pending_promise);
    match promise.state() {
        v8::PromiseState::Pending => CompletionState::Pending,
        v8::PromiseState::Fulfilled => CompletionState::Completed { error_text: None },
        v8::PromiseState::Rejected => {
            let result = promise.result(scope);
            CompletionState::Completed {
                error_text: Some(value_to_error_text(scope, result)),
            }
        }
    }
}

pub(super) fn script_origin<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    resource_name_: &str,
) -> Result<v8::ScriptOrigin<'s>, String> {
    let resource_name = v8::String::new(scope, resource_name_)
        .ok_or_else(|| "failed to allocate script origin".to_string())?;
    let source_map_url = v8::String::new(scope, resource_name_)
        .ok_or_else(|| "failed to allocate source map url".to_string())?;
    Ok(v8::ScriptOrigin::new(
        scope,
        resource_name.into(),
        0,
        0,
        true,
        0,
        Some(source_map_url.into()),
        true,
        false,
        true,
        None,
    ))
}

fn resolve_module_callback<'s>(
    context: v8::Local<'s, v8::Context>,
    specifier: v8::Local<'s, v8::String>,
    _import_attributes: v8::Local<'s, v8::FixedArray>,
    _referrer: v8::Local<'s, v8::Module>,
) -> Option<v8::Local<'s, v8::Module>> {
    v8::callback_scope!(unsafe scope, context);
    let specifier = specifier.to_rust_string_lossy(scope);
    resolve_module(scope, &specifier)
}

pub(super) fn dynamic_import_callback<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _host_defined_options: v8::Local<'s, v8::Data>,
    _resource_name: v8::Local<'s, v8::Value>,
    specifier: v8::Local<'s, v8::String>,
    _import_attributes: v8::Local<'s, v8::FixedArray>,
) -> Option<v8::Local<'s, v8::Promise>> {
    let specifier = specifier.to_rust_string_lossy(scope);
    let resolver = v8::PromiseResolver::new(scope)?;

    match resolve_module(scope, &specifier) {
        Some(module) => {
            if module.get_status() == v8::ModuleStatus::Uninstantiated
                && module
                    .instantiate_module(scope, resolve_module_callback)
                    .is_none()
            {
                let error = v8::String::new(scope, "failed to instantiate module")
                    .map(Into::into)
                    .unwrap_or_else(|| v8::undefined(scope).into());
                resolver.reject(scope, error);
                return Some(resolver.get_promise(scope));
            }
            if matches!(
                module.get_status(),
                v8::ModuleStatus::Instantiated | v8::ModuleStatus::Evaluated
            ) && module.evaluate(scope).is_none()
            {
                let error = v8::String::new(scope, "failed to evaluate module")
                    .map(Into::into)
                    .unwrap_or_else(|| v8::undefined(scope).into());
                resolver.reject(scope, error);
                return Some(resolver.get_promise(scope));
            }
            let namespace = module.get_module_namespace();
            resolver.resolve(scope, namespace);
            Some(resolver.get_promise(scope))
        }
        None => {
            let error = v8::String::new(scope, "unsupported import in exec")
                .map(Into::into)
                .unwrap_or_else(|| v8::undefined(scope).into());
            resolver.reject(scope, error);
            Some(resolver.get_promise(scope))
        }
    }
}

fn resolve_module<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    specifier: &str,
) -> Option<v8::Local<'s, v8::Module>> {
    if let Some(message) =
        v8::String::new(scope, &format!("Unsupported import in exec: {specifier}"))
    {
        scope.throw_exception(message.into());
    } else {
        scope.throw_exception(v8::undefined(scope).into());
    }
    None
}

#[cfg(test)]
#[path = "module_loader_tests.rs"]
mod tests;

fn format_compile_syntax_error(
    base: &str,
    location: Option<(usize, usize, Option<String>)>,
    source_text: &str,
) -> String {
    let mut out = String::new();
    let mut matched_line: Option<String> = None;
    if let Some((line, col, src_line)) = location {
        out.push_str(&format!("{base} (line {line}, column {col})"));
        if let Some(raw_line) = src_line {
            let trimmed = raw_line.trim_end();
            if !trimmed.is_empty() {
                const MAX_EXCERPT_CHARS: usize = 160;
                let excerpt: String = if trimmed.chars().count() > MAX_EXCERPT_CHARS {
                    let mut s: String = trimmed.chars().take(MAX_EXCERPT_CHARS).collect();
                    s.push('…');
                    s
                } else {
                    trimmed.to_string()
                };
                out.push_str(&format!("\n  {line} | {excerpt}"));
                matched_line = Some(raw_line);
            }
        }
    } else {
        out.push_str(base);
    }
    let base_lower = base.to_ascii_lowercase();
    let mentions_template = base_lower.contains("template");
    let mentions_escape = base_lower.contains("octal") || base_lower.contains("escape");
    let has_backtick =
        matched_line.as_deref().unwrap_or("").contains('`') || source_text.contains('`');
    if base.starts_with("SyntaxError:") && (mentions_template || has_backtick) {
        if mentions_escape {
            out.push_str(
                "\nTip: Use String.raw`...` for scripts/regexes containing backslashes (e.g. \\1, \\d, \\s), or double backslashes (\\\\1). Note that String.raw still interpolates ${...} and ends at unescaped backticks.",
            );
        } else {
            out.push_str(
                "\nTip: JS template literals interpolate ${...}, interpret \\ escapes, and end at unescaped backticks; use String.raw`...` for scripts with backslashes, escape \\${ and \\`, or pass lines as a quoted array joined with \"\\n\".",
            );
        }
    }
    out
}
