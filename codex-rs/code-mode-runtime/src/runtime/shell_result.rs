//! Keep JS strings primitive. Only a live, native backing resource can
//! identify a shell output. Equal strings, JSON copies and computed text
//! are not evidence. The separate core receipt never depends on a print.
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::ptr::NonNull;

use serde_json::Value;

use super::value::has_no_to_json;
use super::value::json_to_v8;

struct Source {
    output: v8::Weak<v8::String>,
    header: String,
    exit_code: Option<i64>,
    // For a clipped tail the log supplies the final line, not a guess.
    tail: bool,
    last_line: Option<u64>,
}

// The opaque address is an identity only. Never dereference it or root output
// bytes; a cell can discard many large results before its isolate goes away.
type Sources = HashMap<NonNull<()>, Source>;

pub(super) fn to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    mut value: Value,
    headers: &HashMap<String, String>,
) -> Option<v8::Local<'s, v8::Value>> {
    // Move the body directly into V8, without JSON-escaping and parsing it.
    let mut bodies = Vec::new();
    let mut take = |row: &mut Value, index: Option<u32>| {
        let Some(header) = row["event_call_id"].as_str().and_then(|id| headers.get(id)) else {
            return;
        };
        if let Some(Value::String(body)) = row.get_mut("output")
            && !body.is_empty()
        {
            let body = std::mem::take(body);
            bodies.push((
                index,
                header,
                row["exit_code"].as_i64(),
                row["truncated"] == true,
                row["total_lines"].as_u64(),
                body,
            ));
        }
    };
    if let Some(rows) = value.get_mut("results").and_then(Value::as_array_mut) {
        for (index, row) in rows.iter_mut().enumerate() {
            take(row, Some(index as u32));
        }
    } else {
        take(&mut value, None);
    }
    let result = json_to_v8(scope, &value)?;
    if bodies.is_empty() {
        return Some(result);
    }
    if scope.get_slot::<Sources>().is_none() {
        scope.set_slot(Sources::default());
    }
    let root = v8::Local::<v8::Object>::try_from(result).ok()?;
    let key = v8::String::new(scope, "output")?;
    for (index, header, exit_code, tail, last_line, body) in bodies {
        let row = if let Some(index) = index {
            let results = v8::String::new(scope, "results")?;
            let rows = v8::Local::<v8::Array>::try_from(root.get(scope, results.into())?).ok()?;
            v8::Local::<v8::Object>::try_from(rows.get_index(scope, index)?).ok()?
        } else {
            root
        };
        let string = if body.is_ascii() {
            v8::String::new_external_onebyte(scope, body.into_bytes().into_boxed_slice())?
        } else {
            v8::String::new_external_twobyte(scope, body.encode_utf16().collect())?
        };
        if !row.create_data_property(scope, key.into(), string.into())? {
            return None;
        }
        if let (Some(resource), _) = string.get_external_string_resource_base() {
            let source = Source {
                output: v8::Weak::new(scope, string),
                header: header.clone(),
                exit_code,
                tail,
                last_line,
            };
            scope
                .get_slot_mut::<Sources>()?
                .insert(resource.cast(), source);
        }
    }
    Some(result)
}

/// Do not call a getter before the normal JSON serialization path.
fn data_property<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'_, v8::Object>,
    key: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let name = v8::String::new(scope, key)?;
    let descriptor = object.get_own_property_descriptor(scope, name.into())?;
    let descriptor = v8::Local::<v8::Object>::try_from(descriptor).ok()?;
    let value = v8::String::new(scope, "value")?;
    if !descriptor.has_own_property(scope, value.into())? {
        return None;
    }
    descriptor.get(scope, value.into())
}

pub(super) fn render(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    lines: Option<RangeInclusive<u32>>,
) -> Option<(String, String)> {
    scope.get_slot::<Sources>()?;
    let (code, body) = if value.is_string() {
        (None, value)
    } else {
        if lines.is_some() || value.is_proxy() {
            return None;
        }
        let array = v8::Local::<v8::Array>::try_from(value).ok()?;
        if array.length() != 2 || !has_no_to_json(scope, array.into()) {
            return None;
        }
        let code = data_property(scope, array.into(), "0")?;
        if !code.is_int32() {
            return None;
        }
        (
            Some(code.integer_value(scope)?),
            data_property(scope, array.into(), "1")?,
        )
    };
    let body = v8::Local::<v8::String>::try_from(body).ok()?;
    if !body.is_external() {
        return None;
    }
    let resource = body.get_external_string_resource_base().0?;
    let source = scope.get_slot::<Sources>()?.get(&resource.cast())?;
    if source.output.is_empty() || (code.is_some() && source.exit_code != code) {
        return None;
    }
    let mut header = source.header.clone();
    let mut text = body.to_rust_string_lossy(scope);
    // An object key can turn an external string into V8's shared interned
    // representative. Equal strings can then point at that resource even
    // though they came from different commands. Never label it as evidence.
    let canonical =
        v8::String::new_from_utf8(scope, text.as_bytes(), v8::NewStringType::Internalized)?;
    if canonical.get_external_string_resource_base().0 == Some(resource) {
        return None;
    }
    if !source.tail && lines.is_none() {
        return Some((header, text));
    }
    // Only a clipped shell tail needs a full pass to recover its origin.
    let (offset, count) = if source.tail {
        let count = text.lines().count() as u64;
        let Some(offset) = source.last_line.and_then(|n| n.checked_sub(count)) else {
            return lines.is_none().then_some((header, text));
        };
        (offset, count)
    } else {
        (0, 0)
    };
    let (first, last) = if let Some(lines) = lines {
        let first = u64::from(*lines.start());
        let last = u64::from(*lines.end());
        if first == 0 || first > last {
            return None;
        }
        let mut selected = String::new();
        let mut parts = text.split_inclusive('\n').skip((first - 1) as usize);
        for _ in first..=last {
            selected.push_str(parts.next()?);
        }
        text = selected;
        (first, last)
    } else {
        (1, count)
    };
    header.push_str(&format!(" L{}", offset + first));
    if last != first {
        header.push_str(&format!("-L{}", offset + last));
    }
    Some((header, text))
}

#[cfg(test)]
#[path = "shell_result_tests.rs"]
mod tests;
