use std::collections::HashMap;

use pretty_assertions::assert_eq;
use serde_json::json;

use super::render;
use super::to_v8;
use crate::runtime::value::serialize_output_text;
use crate::runtime::value::v8_value_to_json;
use crate::v8_init::ensure_v8_initialized;

#[test]
fn native_strings_keep_identity_not_content_or_array_shape() {
    ensure_v8_initialized().expect("initialize V8");
    let isolate = &mut v8::Isolate::new(v8::CreateParams::default());
    v8::scope!(let scope, isolate);
    let context = v8::Context::new(scope, Default::default());
    let scope = &mut v8::ContextScope::new(scope, context);
    let value = json!({"results":[
        {"event_call_id":"a", "exit_code":1, "output":"same"},
        {"event_call_id":"b", "exit_code":1, "output":"same"},
        {"event_call_id":"c", "exit_code":0, "output":"印\n🍊\n"},
        {"event_call_id":"d", "result_blocked":true},
    ]});
    let headers = HashMap::from([
        ("a".into(), "[r1] exit 1".into()),
        ("b".into(), "[r2] exit 1".into()),
        ("c".into(), "[r3] exit 0".into()),
    ]);
    let result = to_v8(scope, value.clone(), &headers).unwrap();
    assert_eq!(v8_value_to_json(scope, result), Ok(Some(value)));
    let name = v8::String::new(scope, "r").unwrap();
    context.global(scope).set(scope, name.into(), result);
    for (source, expected) in [
        ("const [a,b,c] = r.results; b.output", "[r2] exit 1\nsame"),
        ("'same'", "same"),
        ("[1,a.output]", "[r1] exit 1\nsame"),
        ("[0,c.output]", "[r3] exit 0\n印\n🍊\n"),
        ("[0,a.output]", r#"[0,"same"]"#),
        ("[1,'same']", r#"[1,"same"]"#),
        ("a.output.slice(1)", "ame"),
        ("JSON.parse(JSON.stringify(b)).output", "same"),
        ("typeof c.output", "string"),
        ("a.output === b.output", "true"),
        ("JSON.stringify(a.output)", r#""same""#),
        (
            "const p = [1,b.output]; p.toJSON = () => 'chosen'; p",
            r#""chosen""#,
        ),
        (
            "let n = 0; const q = [1]; Object.defineProperty(q,1,{get(){++n;return b.output}}); q",
            r#"[1,"same"]"#,
        ),
        ("n", "1"),
        (
            "const f = new Proxy([1,a.output], {get(t,k){if(k==='1')++n;return t[k]}}); f",
            r#"[1,"same"]"#,
        ),
        ("n", "2"),
        ("a.output = 'changed'; [1,a.output]", r#"[1,"changed"]"#),
    ] {
        let source = v8::String::new(scope, source).unwrap();
        let value = v8::Script::compile(scope, source, None)
            .unwrap()
            .run(scope)
            .unwrap();
        let printed = render(scope, value, None)
            .map(|(header, text)| format!("{header}\n{text}"))
            .unwrap_or_else(|| serialize_output_text(scope, value).unwrap());
        assert_eq!(printed, expected);
    }
}

#[test]
fn discarded_shell_string_is_collectible_within_a_cell() {
    ensure_v8_initialized().expect("initialize V8");
    let isolate = &mut v8::Isolate::new(v8::CreateParams::default());
    v8::scope!(let scope, isolate);
    let context = v8::Context::new(scope, Default::default());
    let scope = &mut v8::ContextScope::new(scope, context);
    let weak = {
        v8::scope!(let scope, scope);
        let row = json!({"event_call_id":"a", "output":"x".repeat(1 << 20)});
        let headers = HashMap::from([("a".into(), "[r1]".into())]);
        let value = to_v8(scope, row, &headers).unwrap();
        let obj = v8::Local::<v8::Object>::try_from(value).unwrap();
        let key = v8::String::new(scope, "output").unwrap();
        let body = obj.get(scope, key.into()).unwrap();
        v8::Weak::new(scope, body)
    };
    scope.low_memory_notification();
    assert!(weak.is_empty());
}

#[test]
fn property_key_interning_cannot_steal_another_run() {
    ensure_v8_initialized().expect("initialize V8");
    let isolate = &mut v8::Isolate::new(v8::CreateParams::default());
    v8::scope!(let scope, isolate);
    let context = v8::Context::new(scope, Default::default());
    let scope = &mut v8::ContextScope::new(scope, context);
    let text = "unique/key/印/0123456789";
    let value = json!({"results":[
        {"event_call_id":"a", "output":text},
        {"event_call_id":"b", "output":text},
    ]});
    let headers = HashMap::from([("a".into(), "[r1]".into()), ("b".into(), "[r2]".into())]);
    let result = to_v8(scope, value, &headers).unwrap();
    let name = v8::String::new(scope, "r").unwrap();
    context.global(scope).set(scope, name.into(), result);
    // No literal for this dynamically interned property key in the program.
    let source = v8::String::new(
        scope,
        r#"
        const [a,b] = r.results;
        const k = x => Object.keys({[x]:true})[0];
        k(a.output);
        k(b.output);
        [b.output, k(b.output), k([...a.output].join(''))]
    "#,
    )
    .unwrap();
    let out = v8::Script::compile(scope, source, None)
        .unwrap()
        .run(scope)
        .unwrap();
    let array = v8::Local::<v8::Array>::try_from(out).unwrap();
    for index in 0..3 {
        let value = array.get_index(scope, index).unwrap();
        let rendered = render(scope, value, None);
        if index == 0 {
            assert!(
                rendered.is_none() || rendered.as_ref().unwrap().0 == "[r2]",
                "{rendered:?}"
            );
        } else {
            assert_eq!(rendered, None);
        }
    }
}
