use crate::session_runtime::OutputItem;
use std::sync::Arc;

use super::RuntimeEvent;
use super::RuntimeState;
use super::timers;
use super::value::json_to_v8;
use super::value::normalize_output_audio;
use super::value::normalize_output_content;
use super::value::normalize_output_image;
use super::value::serialize_output_text;
use super::value::throw_type_error;
use super::value::v8_value_to_json;

pub(super) fn tool_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    let input = if args.length() == 0 {
        Ok(None)
    } else {
        v8_value_to_json(scope, args.get(0))
    };
    let input = match input {
        Ok(input) => input,
        Err(error_text) => {
            throw_type_error(scope, &error_text);
            return;
        }
    };

    let tool_index = v8::Local::<v8::Uint32>::try_from(args.data()).ok();
    let (tool_name, tool_kind, pauses_cell_deadline) = {
        let Some(state) = scope.get_slot::<RuntimeState>() else {
            throw_type_error(scope, "runtime state unavailable");
            return;
        };
        // Input serialization can call exit() from a getter or toJSON.
        if state.exit_requested {
            return;
        }
        // Only the private fs callback is constructed without tool index data.
        if let Some(index) = tool_index {
            let Some(tool) = state.enabled_tools.get(index.value() as usize) else {
                throw_type_error(scope, "tool callback data is out of range");
                return;
            };
            (tool.tool_name.clone(), tool.kind, tool.pauses_cell_deadline)
        } else {
            (
                codex_protocol::ToolName::namespaced("__mekugi_fs", "call"),
                codex_code_mode_protocol::CodeModeToolKind::Function,
                true,
            )
        }
    };

    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        throw_type_error(scope, "failed to create tool promise");
        return;
    };
    let promise = resolver.get_promise(scope);
    let resolver = v8::Global::new(scope, resolver);

    let Some(state) = scope.get_slot_mut::<RuntimeState>() else {
        throw_type_error(scope, "runtime state unavailable");
        return;
    };
    let id = format!("tool-{}", state.next_tool_call_id);
    state.next_tool_call_id = state.next_tool_call_id.saturating_add(1);
    let event_tx = state.event_tx.clone();
    state.pending_tool_calls.insert(id.clone(), resolver);
    let _ = event_tx.blocking_send(RuntimeEvent::ToolCall {
        id,
        name: tool_name,
        kind: tool_kind,
        input,
        pauses_cell_deadline,
    });
    retval.set(promise.into());
}

pub(super) fn text_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    let value = if args.length() == 0 {
        v8::undefined(scope).into()
    } else {
        args.get(0)
    };
    let can_omit_fallback = super::mcp_result::can_omit_fallback(scope, value);
    let text = match serialize_output_text(scope, value) {
        Ok(text) if can_omit_fallback => super::mcp_result::without_fallback(&text).unwrap_or(text),
        Ok(text) => text,
        Err(error_text) => {
            throw_type_error(scope, &error_text);
            return;
        }
    };
    emit_output_item(scope, OutputItem::InputText { text });
    retval.set(v8::undefined(scope).into());
}

pub(super) fn content_block_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue<v8::Value>,
) {
    match normalize_output_content(scope, args.get(0)) {
        Ok(item) => emit_output_item(scope, item),
        Err(message) => throw_type_error(scope, &message),
    }
}

pub(super) fn audio_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    let value = if args.length() == 0 {
        v8::undefined(scope).into()
    } else {
        args.get(0)
    };
    let audio_item = match normalize_output_audio(scope, value) {
        Ok(audio_item) => audio_item,
        Err(()) => return,
    };
    emit_output_item(scope, audio_item);
    retval.set(v8::undefined(scope).into());
}

fn reject_non_finite_numbers(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<v8::Value>,
    depth: usize,
) -> Result<(), String> {
    if depth > 8 {
        return Err("figure payload nesting exceeds limit".to_string());
    }
    if value.is_number() {
        if !value.number_value(scope).is_some_and(f64::is_finite) {
            return Err("figure numbers must be finite".to_string());
        }
        return Ok(());
    }
    if let Ok(array) = v8::Local::<v8::Array>::try_from(value) {
        for idx in 0..array.length() {
            if let Some(elem) = array.get_index(scope, idx) {
                reject_non_finite_numbers(scope, elem, depth + 1)?;
            }
        }
        return Ok(());
    }
    if value.is_object()
        && !value.is_function()
        && let Ok(obj) = v8::Local::<v8::Object>::try_from(value)
        && let Some(keys) = obj.get_own_property_names(scope, v8::GetPropertyNamesArgs::default())
    {
        for idx in 0..keys.length() {
            if let Some(key) = keys.get_index(scope, idx)
                && let Some(prop) = obj.get(scope, key)
            {
                reject_non_finite_numbers(scope, prop, depth + 1)?;
            }
        }
    }
    Ok(())
}

pub(super) fn figure_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    if args.length() == 0 {
        throw_type_error(scope, "figure requires a spec object");
        return;
    }
    if let Err(error_text) = reject_non_finite_numbers(scope, args.get(0), 0) {
        throw_type_error(scope, &error_text);
        return;
    }
    let raw = match serialize_output_text(scope, args.get(0)) {
        Ok(raw) => raw,
        Err(error_text) => {
            throw_type_error(scope, &error_text);
            return;
        }
    };
    let json = match codex_code_mode_protocol::validate_figure_json(&raw) {
        Ok(json) => json,
        Err(error_text) => {
            throw_type_error(scope, &error_text);
            return;
        }
    };
    emit_output_item(scope, OutputItem::InputFigure { json });
    retval.set(v8::undefined(scope).into());
}

pub(super) fn image_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    let value = if args.length() == 0 {
        v8::undefined(scope).into()
    } else {
        args.get(0)
    };
    let detail_override = (args.length() > 1).then(|| args.get(1));
    let image_item = match normalize_output_image(scope, value, detail_override) {
        Ok(image_item) => image_item,
        Err(()) => return,
    };
    emit_output_item(scope, image_item);
    retval.set(v8::undefined(scope).into());
}

fn emit_output_item(scope: &v8::PinScope<'_, '_>, item: OutputItem) {
    if let Some(state) = scope.get_slot::<RuntimeState>()
        && !state.exit_requested
    {
        let _ = state
            .event_tx
            .blocking_send(RuntimeEvent::ContentItem(item));
    }
}

pub(super) fn generated_image_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    let value = if args.length() == 0 {
        v8::undefined(scope).into()
    } else {
        args.get(0)
    };
    let output_hint = match generated_image_output_hint(scope, value) {
        Ok(output_hint) => output_hint,
        Err(error_text) => {
            throw_type_error(scope, &error_text);
            return;
        }
    };
    let image_item = match normalize_output_image(scope, value, /*detail_override*/ None) {
        Ok(image_item) => image_item,
        Err(()) => return,
    };
    if let Some(state) = scope.get_slot::<RuntimeState>()
        && !state.exit_requested
    {
        let _ = state
            .event_tx
            .blocking_send(RuntimeEvent::ContentItem(image_item));
        if let Some(text) = output_hint {
            let _ = state
                .event_tx
                .blocking_send(RuntimeEvent::ContentItem(OutputItem::InputText { text }));
        }
    }
    retval.set(v8::undefined(scope).into());
}

fn generated_image_output_hint(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<Option<String>, String> {
    let object = v8::Local::<v8::Object>::try_from(value)
        .map_err(|_| "generatedImage expects an image generation result object".to_string())?;
    let key = v8::String::new(scope, "output_hint")
        .ok_or_else(|| "failed to allocate generatedImage helper keys".to_string())?;
    let output_hint = object
        .get(scope, key.into())
        .ok_or_else(|| "failed to read generatedImage output_hint".to_string())?;
    if output_hint.is_undefined() {
        return Ok(None);
    }
    if !output_hint.is_string() {
        return Err("generatedImage output_hint must be a string when provided".to_string());
    }
    Ok(Some(output_hint.to_rust_string_lossy(scope)))
}

pub(super) fn store_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue<v8::Value>,
) {
    let key = match args.get(0).to_string(scope) {
        Some(key) => key.to_rust_string_lossy(scope),
        None => {
            throw_type_error(scope, "store key must be a string");
            return;
        }
    };
    let value = args.get(1);
    let serialized = match v8_value_to_json(scope, value) {
        Ok(Some(value)) => value,
        Ok(None) => {
            throw_type_error(
                scope,
                &format!("Unable to store {key:?}. Only plain serializable objects can be stored."),
            );
            return;
        }
        Err(error_text) => {
            throw_type_error(scope, &error_text);
            return;
        }
    };
    if let Some(state) = scope.get_slot_mut::<RuntimeState>()
        && !state.exit_requested
    {
        let serialized = Arc::new(serialized);
        state
            .stored_values
            .insert(key.clone(), Arc::clone(&serialized));
        state.stored_value_writes.insert(key, serialized);
    }
}

pub(super) fn load_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    let key = match args.get(0).to_string(scope) {
        Some(key) => key.to_rust_string_lossy(scope),
        None => {
            throw_type_error(scope, "load key must be a string");
            return;
        }
    };
    let value = scope
        .get_slot::<RuntimeState>()
        .and_then(|state| state.stored_values.get(&key))
        .cloned()
        .or_else(|| super::replay::stored_value(scope, &key));
    let Some(value) = value else {
        retval.set(v8::undefined(scope).into());
        return;
    };
    let Some(value) = json_to_v8(scope, &value) else {
        throw_type_error(scope, "failed to load stored value");
        return;
    };
    retval.set(value);
}

pub(super) fn notify_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    let value = if args.length() == 0 {
        v8::undefined(scope).into()
    } else {
        args.get(0)
    };
    let text = match serialize_output_text(scope, value) {
        Ok(text) => text,
        Err(error_text) => {
            throw_type_error(scope, &error_text);
            return;
        }
    };
    if text.trim().is_empty() {
        throw_type_error(scope, "notify expects non-empty text");
        return;
    }
    if let Some(state) = scope.get_slot::<RuntimeState>()
        && !state.exit_requested
    {
        let _ = state.event_tx.blocking_send(RuntimeEvent::Notify {
            call_id: state.tool_call_id.clone(),
            text,
        });
    }
    retval.set(v8::undefined(scope).into());
}

pub(super) fn set_timeout_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    let timeout_id = match timers::schedule_timeout(scope, args) {
        Ok(Some(timeout_id)) => timeout_id,
        Ok(None) => return,
        Err(error_text) => {
            throw_type_error(scope, &error_text);
            return;
        }
    };

    retval.set(v8::Number::new(scope, timeout_id as f64).into());
}

pub(super) fn clear_timeout_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    if let Err(error_text) = timers::clear_timeout(scope, args) {
        throw_type_error(scope, &error_text);
        return;
    }

    retval.set(v8::undefined(scope).into());
}

pub(super) fn yield_control_callback(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue<v8::Value>,
) {
    if let Some(state) = scope.get_slot::<RuntimeState>()
        && !state.exit_requested
    {
        let _ = state.event_tx.blocking_send(RuntimeEvent::YieldRequested);
    }
}

pub(super) fn exit_callback(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue<v8::Value>,
) {
    if let Some(state) = scope.get_slot_mut::<RuntimeState>() {
        state.exit_requested = true;
    }
    scope.terminate_execution();
}

pub(super) fn replace_text_error_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue<v8::Value>,
) {
    let Ok(message) = v8::Local::<v8::String>::try_from(args.get(0)) else {
        return;
    };
    let message = message.to_rust_string_lossy(scope);
    if let Some(state) = scope.get_slot_mut::<RuntimeState>()
        && !state.exit_requested
    {
        state.record_deferred_error(message);
    }
}

#[cfg(test)]
#[path = "callbacks_tests.rs"]
mod tests;
