use crate::session_runtime::OutputItem;
use std::sync::Arc;

use super::RuntimeEvent;
use super::RuntimeState;
use super::value::json_to_v8;
use super::value::normalize_output_audio;
use super::value::normalize_output_content;
use super::value::normalize_output_image;
use super::value::serialize_output_text;
use super::value::throw_type_error;
use super::value::v8_value_to_json;

fn count_helper(scope: &mut v8::PinScope<'_, '_>, name: &str) {
    if let Some(counts) = scope.get_slot_mut::<super::HelperCounts>() {
        if let Some(n) = counts.0.get_mut(name) {
            *n += 1;
        } else {
            counts.0.insert(name.to_owned(), 1);
        }
    }
}

// Captured only by the built-in scripts during installation. Their calls
// pass literals, never an argument from the user script.
pub(super) fn js_helper_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue<v8::Value>,
) {
    let name = args.get(0).to_rust_string_lossy(scope);
    count_helper(scope, &name);
}

fn tool_input(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
    tool: &codex_protocol::ToolName,
    kind: codex_code_mode_protocol::CodeModeToolKind,
) -> Result<Option<serde_json::Value>, String> {
    use codex_code_mode_protocol::JsArguments;
    use serde_json::Value;

    let shape = JsArguments::for_tool(tool, kind);
    let first = args.get(0);
    if first.is_string()
        && let JsArguments::String(key) | JsArguments::WithOptions(key) = shape
    {
        let Some(primary) = v8_value_to_json(scope, first)? else {
            return Err(format!("{tool} requires {key}"));
        };
        let mut fields = match args.length() {
            1 => serde_json::Map::new(),
            2 if matches!(shape, JsArguments::WithOptions(_)) => {
                if args.get(1).is_undefined() {
                    serde_json::Map::new()
                } else if let Some(Value::Object(fields)) = v8_value_to_json(scope, args.get(1))? {
                    fields
                } else {
                    return Err(format!("{tool} options must be an object"));
                }
            }
            _ => return Err(format!("too many arguments for {tool}")),
        };
        if fields.contains_key(key) {
            return Err(format!("{tool}: do not repeat {key} in options"));
        }
        fields.insert(key.to_owned(), primary);
        return Ok(Some(Value::Object(fields)));
    }
    // Original one-object calls keep their wire representation, including for
    // restored cells. Never dispatch a call after silently dropping options.
    if args.length() > 1 {
        return Err(format!("too many arguments for {tool}"));
    }
    let input = v8_value_to_json(scope, first)?;
    if shape == JsArguments::Empty
        && let Some(value) = &input
        && !matches!(value, Value::Object(fields) if fields.is_empty())
    {
        return Err(format!("{tool} takes no arguments"));
    }
    Ok(input)
}

pub(super) fn tool_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    let tool_index = v8::Local::<v8::Uint32>::try_from(args.data()).ok();
    let (tool_name, tool_kind, pauses_cell_deadline) = {
        let Some(state) = scope.get_slot::<RuntimeState>() else {
            throw_type_error(scope, "runtime state unavailable");
            return;
        };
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
                state.fs_pauses_cell_deadline,
            )
        }
    };

    let input = match tool_input(scope, &args, &tool_name, tool_kind) {
        Ok(input) => input,
        Err(error_text) => {
            throw_type_error(scope, &error_text);
            return;
        }
    };
    // Input serialization can call exit() from a getter or toJSON.
    if scope
        .get_slot::<RuntimeState>()
        .is_some_and(|state| state.exit_requested)
    {
        return;
    }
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
    let (prefix, counter) = if tool_name.is_default_namespace() && tool_name.name == "exec_command"
    {
        (
            codex_code_mode_protocol::CodeModeNestedToolCall::COMMAND_ID_PREFIX,
            &mut state.next_command_id,
        )
    } else {
        ("tool-", &mut state.next_tool_call_id)
    };
    let id = format!("{prefix}{counter}");
    *counter = counter.saturating_add(1);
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
    if let Some((header, text)) = super::shell_result::render(scope, value, None) {
        emit_output_item(scope, OutputItem::InputCommand { header, text });
        retval.set(v8::undefined(scope).into());
        return;
    }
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

pub(super) fn text_lines_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue<v8::Value>,
) {
    let line = |i| {
        v8::Local::<v8::Uint32>::try_from(args.get(i))
            .ok()
            .map(|n| n.value())
    };
    if let Some(first) = line(1)
        && let Some(last) =
            if args.length() == 2 || (args.length() > 2 && args.get(2).is_undefined()) {
                Some(first)
            } else {
                line(2)
            }
        && let Some((header, text)) =
            super::shell_result::render(scope, args.get(0), Some(first..=last))
    {
        emit_output_item(scope, OutputItem::InputCommand { header, text });
    } else {
        throw_type_error(
            scope,
            "text.lines(output, first, last?) needs original shell output and an available 1-based range",
        );
    }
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

const INVALID_UI: &str = "Use ui as a tagged template with plain JSON data. See text(ui.help()).";
const UI_TOO_LARGE: &str = "UI source exceeds 65536 bytes";

struct Prototypes<'s> {
    object: v8::Local<'s, v8::Value>,
    array: v8::Local<'s, v8::Value>,
}

/// Bind substitutions as independent JSON constants. Only the identifier ever
/// enters a template hole, even inside a quoted prop or a JSX text node.
fn ui_source(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Result<(String, Vec<usize>), &'static str> {
    use codex_code_mode_protocol::MAX_FIGURE_JSON_BYTES as LIMIT;

    let template = v8::Local::new(scope, args.get(0));
    if template.is_proxy() {
        return Err(INVALID_UI);
    }
    let parts = v8::Local::<v8::Array>::try_from(template).map_err(|_| INVALID_UI)?;
    if parts.length() != args.length() as u32 {
        return Err(INVALID_UI);
    }
    let prototypes = Prototypes {
        object: v8::Object::new(scope)
            .get_prototype(scope)
            .ok_or(INVALID_UI)?,
        array: v8::Array::new(scope, 0)
            .get_prototype(scope)
            .ok_or(INVALID_UI)?,
    };
    let mut source = String::new();
    let mut body = String::new();
    let mut slots = Vec::new();
    for index in 0..args.length() {
        if index > 0 {
            let name = format!("uiSlot{index}");
            source.push_str("const ");
            source.push_str(&name);
            source.push('=');
            let value = v8::Local::new(scope, args.get(index));
            write_ui_data(scope, value, &prototypes, &mut Vec::new(), &mut source)?;
            // Keep diagnostics relative to the authored template.
            source.push(';');
            slots.push(body.len());
            body.push_str(&name);
        }
        let key = v8::String::new(scope, &index.to_string()).ok_or(INVALID_UI)?;
        let value = own_data_value(scope, parts.into(), key)?;
        let part = v8::Local::<v8::String>::try_from(value).map_err(|_| INVALID_UI)?;
        if source.len() + body.len() + part.length() > LIMIT {
            return Err(UI_TOO_LARGE);
        }
        body.push_str(&part.to_rust_string_lossy(scope));
        if source.len() + body.len() > LIMIT {
            return Err(UI_TOO_LARGE);
        }
    }
    for slot in &mut slots {
        *slot += source.len();
    }
    source.push_str(&body);
    Ok((source, slots))
}

fn own_data_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: v8::Local<'s, v8::String>,
) -> Result<v8::Local<'s, v8::Value>, &'static str> {
    let descriptor = object
        .get_own_property_descriptor(scope, name.into())
        .ok_or(INVALID_UI)?;
    let descriptor = v8::Local::<v8::Object>::try_from(descriptor).map_err(|_| INVALID_UI)?;
    let data = v8::String::new(scope, "value").ok_or(INVALID_UI)?;
    if descriptor.has_own_property(scope, data.into()) != Some(true) {
        return Err(INVALID_UI);
    }
    descriptor.get(scope, data.into()).ok_or(INVALID_UI)
}

/// Read only own data descriptors. JSON.stringify sees primitives only, so
/// neither accessors nor author serialization hooks can run during extraction.
fn write_ui_data<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    prototypes: &Prototypes<'s>,
    ancestors: &mut Vec<v8::Local<'s, v8::Value>>,
    raw: &mut String,
) -> Result<(), &'static str> {
    use codex_code_mode_protocol::MAX_FIGURE_JSON_BYTES as LIMIT;
    if raw.len() >= LIMIT {
        return Err(UI_TOO_LARGE);
    }
    if ancestors.len() > codex_code_mode_protocol::figure_contract::MAX_DEPTH
        || value.is_proxy()
        || value.is_function()
    {
        return Err(INVALID_UI);
    }
    if !value.is_object() {
        if !(value.is_null()
            || value.is_boolean()
            || value.is_string()
            || (value.is_number() && value.number_value(scope).is_some_and(f64::is_finite)))
        {
            return Err(INVALID_UI);
        }
        if let Ok(string) = v8::Local::<v8::String>::try_from(value)
            && string.length() > LIMIT - raw.len()
        {
            return Err(UI_TOO_LARGE);
        }
        // Keep JSX delimiters in user data out of the declaration/markup split.
        let literal = v8::json::stringify(scope, value)
            .ok_or(INVALID_UI)?
            .to_rust_string_lossy(scope);
        if literal.contains('<') {
            raw.push_str(&literal.replace('<', "\\u003c"));
        } else {
            raw.push_str(&literal);
        }
        return Ok(());
    }
    if ancestors.iter().any(|parent| parent.strict_equals(value))
        || value.is_arguments_object()
        || value.is_module_namespace_object()
        || value.is_array_buffer_view()
        || value.is_array_buffer()
        || value.is_shared_array_buffer()
        || value.is_date()
        || value.is_map()
        || value.is_set()
        || value.is_promise()
        || value.is_native_error()
        || value.is_number_object()
        || value.is_boolean_object()
        || value.is_string_object()
        || value.is_big_int_object()
        || value.is_symbol_object()
    {
        return Err(INVALID_UI);
    }
    let object = v8::Local::<v8::Object>::try_from(value).map_err(|_| INVALID_UI)?;
    let proto = object.get_prototype(scope).ok_or(INVALID_UI)?;
    let plain = prototypes.object;
    let array = v8::Local::<v8::Array>::try_from(value).ok();
    if let Some(array) = array {
        if !proto.strict_equals(prototypes.array) {
            return Err(INVALID_UI);
        }
        if array.length() as usize > (LIMIT - raw.len()) / 2 {
            return Err(UI_TOO_LARGE);
        }
        // Do not follow a modified Array.prototype into a proxy.
        let prototype = v8::Local::<v8::Object>::try_from(proto).map_err(|_| INVALID_UI)?;
        if !prototype
            .get_prototype(scope)
            .is_some_and(|p| p.strict_equals(plain))
        {
            return Err(INVALID_UI);
        }
    } else if !proto.is_null() && !proto.strict_equals(plain) {
        return Err(INVALID_UI);
    }
    let hook = v8::String::new(scope, "toJSON").ok_or(INVALID_UI)?;
    if object.has(scope, hook.into()) != Some(false) {
        return Err(INVALID_UI);
    }
    let keys = object
        .get_own_property_names(
            scope,
            v8::GetPropertyNamesArgs {
                property_filter: v8::PropertyFilter::ALL_PROPERTIES,
                key_conversion: v8::KeyConversionMode::ConvertToString,
                ..Default::default()
            },
        )
        .ok_or(INVALID_UI)?;
    let count = array.map_or_else(|| keys.length(), |a| a.length());
    if count as usize > (LIMIT - raw.len()) / 2 || (array.is_some() && keys.length() != count + 1) {
        return Err(INVALID_UI);
    }
    ancestors.push(value);
    raw.push(if array.is_some() { '[' } else { '{' });
    for index in 0..count {
        if index != 0 {
            raw.push(',');
        }
        let key = keys.get_index(scope, index).ok_or(INVALID_UI)?;
        let name = v8::Local::<v8::String>::try_from(key).map_err(|_| INVALID_UI)?;
        if array.is_some() {
            if name.length() > 10 || name.to_rust_string_lossy(scope) != index.to_string() {
                return Err(INVALID_UI);
            }
        } else {
            write_ui_data(scope, key, prototypes, ancestors, raw)?;
            raw.push(':');
        }
        let child = own_data_value(scope, object, name)?;
        write_ui_data(scope, child, prototypes, ancestors, raw)?;
    }
    ancestors.pop();
    raw.push(if array.is_some() { ']' } else { '}' });
    Ok(())
}

pub(super) fn ui_help_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    count_helper(scope, "js.ui.help");
    let kind = if args.length() == 0 {
        None
    } else {
        Some(
            v8::Local::<v8::String>::try_from(args.get(0))
                .ok()
                .filter(|s| s.length() <= 16)
                .map(|s| s.to_rust_string_lossy(scope))
                .unwrap_or_default(),
        )
    };
    let (help, lookup_kind) = codex_code_mode_protocol::figure_help_lookup(kind.as_deref());
    let delta = match lookup_kind {
        codex_code_mode_protocol::FigureHelpKind::Index => {
            codex_code_mode_protocol::CodeModeFigureUsage {
                help_index: 1,
                ..Default::default()
            }
        }
        codex_code_mode_protocol::FigureHelpKind::ByType => {
            codex_code_mode_protocol::CodeModeFigureUsage {
                help_by_type: 1,
                ..Default::default()
            }
        }
        codex_code_mode_protocol::FigureHelpKind::Unknown => {
            codex_code_mode_protocol::CodeModeFigureUsage {
                help_unknown: 1,
                ..Default::default()
            }
        }
    };
    emit_figure_usage(scope, delta);
    if let Some(value) = v8::String::new(scope, &help) {
        retval.set(value.into());
    }
}

pub(super) fn ui_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    count_helper(scope, "js.ui");
    let mut invocations = Default::default();
    let json = match ui_source(scope, &args)
        .map_err(str::to_owned)
        .and_then(|(source, slots)| {
            codex_code_mode_protocol::compile_ui_template(&source, slots, &mut invocations)
        }) {
        Ok(json) => json,
        Err(error_text) => {
            emit_figure_usage(
                scope,
                codex_code_mode_protocol::CodeModeFigureUsage {
                    rejected: 1,
                    ..Default::default()
                },
            );
            throw_type_error(scope, &error_text);
            return;
        }
    };
    emit_figure_usage(
        scope,
        codex_code_mode_protocol::CodeModeFigureUsage {
            valid: 1,
            invocations,
            ..Default::default()
        },
    );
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

fn emit_figure_usage(
    scope: &v8::PinScope<'_, '_>,
    usage: codex_code_mode_protocol::CodeModeFigureUsage,
) {
    if let Some(state) = scope.get_slot::<RuntimeState>()
        && !state.exit_requested
    {
        let _ = state
            .event_tx
            .blocking_send(RuntimeEvent::FigureUsage(usage));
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

pub(super) struct MissingLoad(pub(super) String);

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
        // Retain only a bounded hint for this isolate, never the value.
        let key = if key.len() > 160 {
            format!("{}…", &key[..key.floor_char_boundary(160)])
        } else {
            key
        };
        scope.set_slot(MissingLoad(key));
        retval.set(v8::undefined(scope).into());
        return;
    };
    scope.remove_slot::<MissingLoad>();
    let Some(value) = json_to_v8(scope, &value) else {
        throw_type_error(scope, "failed to load stored value");
        return;
    };
    retval.set(value);
}

pub(super) fn cd_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue<v8::Value>,
) {
    count_helper(scope, "tool.cd");
    let path = args.get(0);
    if args.length() != 1 || !path.is_string() {
        throw_type_error(scope, "cd expects one directory string");
        return;
    }
    let path = path.to_rust_string_lossy(scope);
    if path.is_empty() || path.contains('\0') || path.len() > 32768 {
        throw_type_error(scope, "invalid directory");
        return;
    }
    if let Some(state) = scope.get_slot_mut::<RuntimeState>() {
        if state.requested_cwd.is_some() {
            throw_type_error(scope, "only one cd per cell");
            return;
        }
        state.requested_cwd = Some(path);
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
