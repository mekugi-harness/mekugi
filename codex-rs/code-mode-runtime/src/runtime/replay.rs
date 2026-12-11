//! One disposable V8 module with a private overlay and an optional stored-value snapshot.

use std::collections::HashMap;
use std::future::pending;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use codex_code_mode_protocol::host::MAX_PREVIEW_FRAME_BYTES;
use serde_json::Value;
use serde_json::value::RawValue;
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tokio_util::task::AbortOnDropHandle;

use super::callbacks::load_callback;
use super::globals::helper_function;
use super::globals::run_helpers;
use super::globals::set_global;
use super::module_loader::script_origin;
use crate::v8_init::ensure_v8_initialized;

const HEAP_LIMIT: usize = 64 * 1024 * 1024;
const MAX_CALLS: usize = 256;
const DEADLINE: Duration = Duration::from_millis(500);

enum ReplayStoredValues {
    Encoded(Bytes),
    Indexed(HashMap<String, Box<RawValue>>),
}

struct Replay {
    stored_values: Option<ReplayStoredValues>,
    invoke: Box<dyn FnMut(Value) -> Option<String>>,
    // Host calls settle in a later turn, after the current microtasks drain.
    responses: Vec<(v8::Global<v8::PromiseResolver>, String)>,
    cancellation: CancellationToken,
    active_time: ActiveTime,
    calls_left: usize,
    bytes_left: usize,
    // V8 can return from a checkpoint with no termination flag even though
    // a background reaction stopped and the module still awaits a host reply.
    stopped: bool,
}

// Only time inside the evaluator spends the JS budget. The worker supervisor
// separately bounds the whole revision, including executor round trips.
struct ActiveTime(watch::Sender<Option<Instant>>);

impl ActiveTime {
    fn pause(&self, now: Instant) -> Duration {
        self.0
            .send_replace(None)
            .map_or(Duration::ZERO, |deadline| {
                deadline.saturating_duration_since(now)
            })
    }

    fn resume(&self, now: Instant, remaining: Duration) {
        self.0.send_replace(Some(now + remaining));
    }
}

/// Evaluate a completed prefix on a Tokio blocking worker in the preview host.
/// `invoke` may access only the overlay and admitted baselines. It must bound
/// its blocking time and UTF-8 JSON reply size. Returning `None` stops JS
/// without running catch/finally or further microtasks.
pub fn replay_source(
    source: &str,
    stored_values_json: Option<Bytes>,
    invoke: impl FnMut(Value) -> Option<String> + 'static,
    cancellation: CancellationToken,
) -> Result<(), String> {
    if source.len() > MAX_PREVIEW_FRAME_BYTES || cancellation.is_cancelled() {
        return Err("preview superseded or source too large".into());
    }
    ensure_v8_initialized()?;
    // As with UI isolates, a fatal V8 allocation failure is confined to the
    // dedicated helper process. Do not run preview in the ordinary cell host.
    let mut isolate = v8::Isolate::new(v8::CreateParams::default().heap_limits(0, HEAP_LIMIT));
    isolate.set_microtasks_policy(v8::MicrotasksPolicy::Explicit);
    isolate.set_host_import_module_with_phase_dynamically_callback(unavailable_import);
    isolate.set_host_initialize_import_meta_object_callback(initialize_meta);
    let interrupted = cancellation.child_token();
    let (deadline, updates) = watch::channel(Some(Instant::now() + DEADLINE));
    isolate.set_slot(Replay {
        stored_values: stored_values_json.map(ReplayStoredValues::Encoded),
        invoke: Box::new(invoke),
        responses: Vec::new(),
        cancellation: interrupted.clone(),
        active_time: ActiveTime(deadline),
        calls_left: MAX_CALLS,
        bytes_left: MAX_PREVIEW_FRAME_BYTES,
        stopped: false,
    });
    let runtime = tokio::runtime::Handle::try_current().map_err(|err| err.to_string())?;
    let watchdog = AbortOnDropHandle::new(runtime.spawn(watch_deadline(
        updates,
        interrupted.clone(),
        isolate.thread_safe_handle(),
    )));
    let result = evaluate(&mut isolate, source);
    drop(isolate); // Closes the deadline channel and releases the callback.
    runtime.block_on(watchdog).map_err(|err| err.to_string())?;
    if interrupted.is_cancelled() {
        Err("preview interrupted".into())
    } else {
        result
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn watch_deadline(
    mut updates: watch::Receiver<Option<Instant>>,
    interrupted: CancellationToken,
    handle: v8::IsolateHandle,
) {
    loop {
        let deadline = *updates.borrow_and_update();
        let timer = async {
            match deadline {
                Some(at) => tokio::time::sleep_until(at).await,
                None => pending().await,
            }
        };
        tokio::select! {
            biased;
            () = interrupted.cancelled() => break,
            changed = updates.changed() => if changed.is_err() { return; },
            () = timer => {
                // A callback may have paused the clock as the timer woke.
                if updates.borrow().is_some_and(|at| at <= Instant::now()) {
                    interrupted.cancel();
                    break;
                }
            }
        }
    }
    handle.terminate_execution();
}

fn evaluate(isolate: &mut v8::OwnedIsolate, source: &str) -> Result<(), String> {
    v8::scope!(let scope, isolate);
    let template = v8::ObjectTemplate::new(scope);
    // In particular, tool preloads may have supplied names we cannot know
    // here. A missing read, membership check or inventory must not select a
    // branch based on their absence. Existing intrinsics resolve normally.
    template.set_named_property_handler(
        v8::NamedPropertyHandlerConfiguration::new()
            .flags(v8::PropertyHandlerFlags::NON_MASKING)
            .getter(missing_global::<v8::Value>)
            .query(missing_global::<v8::Integer>)
            .enumerator(global_inventory),
    );
    let context = v8::Context::new(
        scope,
        v8::ContextOptions {
            global_template: Some(template),
            ..Default::default()
        },
    );
    let scope = &mut v8::ContextScope::new(scope, context);
    let global = context.global(scope);
    if scope
        .get_slot::<Replay>()
        .is_some_and(|state| state.stored_values.is_some())
    {
        let load = helper_function(scope, "load", load_callback)?;
        set_global(scope, global, "load", load.into())?;
    }
    let fs = v8::Function::new(scope, fs_callback).ok_or("failed to bind preview fs")?;
    let key = v8::String::new(scope, "fs").ok_or("failed to allocate preview fs")?;
    if global.set(scope, key.into(), fs.into()) != Some(true) {
        return Err("failed to install preview fs".into());
    }
    run_helpers(scope, include_str!("fs.js"), "preview fs")?;
    run_helpers(scope, include_str!("settled.js"), "promise helpers")?;
    let hooks = install_prefix_hooks(scope)?;

    // Never return an invented value or a catchable error for unavailable
    // inputs. Binary backing stores are outside V8's managed heap budget.
    for name in [
        "console",
        "Date",
        "Temporal",
        "Intl",
        "WeakRef",
        "FinalizationRegistry",
        "ShadowRealm",
        "WebAssembly",
        "Atomics",
        "SharedArrayBuffer",
        "ArrayBuffer",
        "DataView",
        "Int8Array",
        "Uint8Array",
        "Uint8ClampedArray",
        "Int16Array",
        "Uint16Array",
        "Int32Array",
        "Uint32Array",
        "Float16Array",
        "Float32Array",
        "Float64Array",
        "BigInt64Array",
        "BigUint64Array",
    ] {
        let key = v8::String::new(scope, name).ok_or("failed to allocate preview property")?;
        if global.delete(scope, key.into()) != Some(true) {
            return Err(format!("failed to restrict {name}"));
        }
    }
    let math = v8::String::new(scope, "Math").ok_or("failed to allocate Math key")?;
    let math = global
        .get(scope, math.into())
        .and_then(|v| v.to_object(scope))
        .ok_or("missing Math object")?;
    block_property(scope, math, "random")?;
    scope.set_slot(hooks);

    let tc = std::pin::pin!(v8::TryCatch::new(scope));
    let mut tc = tc.init();
    tc.set_verbose(false);
    tc.set_capture_message(false);
    let source = v8::String::new(&tc, source).ok_or("failed to allocate preview source")?;
    let origin = script_origin(&mut tc, "exec_main.mjs")?;
    let mut source = v8::script_compiler::Source::new(source, Some(&origin));
    let module =
        v8::script_compiler::compile_module(&tc, &mut source).ok_or("incomplete preview source")?;
    if module.get_module_requests().length() != 0 {
        return Ok(());
    }
    module
        .instantiate_module(&tc, |_, _, _, _| None)
        .ok_or("invalid preview module")?;
    let Some(evaluation) = module.evaluate(&tc) else {
        return Ok(());
    };
    let evaluation =
        v8::Local::<v8::Promise>::try_from(evaluation).map_err(|_| "invalid module evaluation")?;
    while tc.get_slot::<Replay>().is_some_and(|state| !state.stopped)
        && !tc.is_execution_terminating()
    {
        tc.perform_microtask_checkpoint();
        // Stock cells stop pumping host replies when their module settles,
        // even if an unawaited fs promise has a continuation attached.
        if evaluation.state() != v8::PromiseState::Pending {
            break;
        }
        let Some(state) = tc.get_slot_mut::<Replay>() else {
            break;
        };
        // Concurrent host responses have no known settlement order. The
        // operations reached so far are visible, but do not guess the winner.
        if state.stopped || state.cancellation.is_cancelled() || state.responses.len() != 1 {
            break;
        }
        let Some((resolver, response)) = state.responses.pop() else {
            break;
        };
        let scope: &mut v8::PinScope = &mut tc;
        v8::scope!(let scope, scope);
        let resolver = v8::Local::new(scope, resolver);
        let response = v8::String::new(scope, &response)
            .and_then(|json| v8::json::parse(scope, json))
            .ok_or("failed to decode preview response")?;
        if resolver.resolve(scope, response).is_none() {
            break;
        }
    }
    Ok(())
}

pub(super) fn stored_value(scope: &mut v8::PinScope<'_, '_>, key: &str) -> Option<Arc<Value>> {
    // Decode only the requested value, at the same depth as store() without
    // counting the transport wrapper or materializing unrelated entries.
    let decode_entry = |entries: &HashMap<String, Box<RawValue>>| {
        entries
            .get(key)
            .map(|value| serde_json::from_str(value.get()))
            .transpose()
    };
    let stored_values = scope.get_slot_mut::<Replay>()?.stored_values.as_mut()?;
    let value = match stored_values {
        ReplayStoredValues::Indexed(entries) => decode_entry(entries),
        ReplayStoredValues::Encoded(bytes) => {
            let Ok(entries) = serde_json::from_slice(bytes) else {
                stop(scope);
                return None;
            };
            let value = decode_entry(&entries);
            *stored_values = ReplayStoredValues::Indexed(entries);
            value
        }
    };
    match value {
        Ok(value) => value,
        Err(_) => {
            stop(scope);
            None
        }
    }
}

fn missing_global<T>(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::Local<v8::Name>,
    _: v8::PropertyCallbackArguments,
    _: v8::ReturnValue<T>,
) -> v8::Intercepted {
    // Context creation and trusted bootstrap install globals before Hooks.
    if scope.get_slot::<Hooks>().is_some() {
        stop(scope);
    }
    v8::Intercepted::kNo
}

fn global_inventory(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Array>,
) {
    retval.set(v8::Array::new(scope, 0));
    if scope.get_slot::<Hooks>().is_some() {
        stop(scope);
    }
}

fn block_property(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
) -> Result<(), String> {
    let key = v8::String::new(scope, name).ok_or("failed to allocate preview property")?;
    let attributes = object
        .get_property_attributes(scope, key.into())
        .ok_or("preview property missing")?;
    if object.set_accessor_with_configuration(
        scope,
        key.into(),
        v8::AccessorConfiguration::new(unavailable_property).property_attribute(attributes),
    ) == Some(true)
    {
        Ok(())
    } else {
        Err(format!("failed to restrict {name}"))
    }
}

fn unavailable_property(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::Local<v8::Name>,
    _: v8::PropertyCallbackArguments,
    _: v8::ReturnValue<v8::Value>,
) {
    stop(scope);
}

fn unavailable_call(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    _: v8::ReturnValue<v8::Value>,
) {
    stop(scope);
}

fn unavailable_import<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _: v8::Local<'s, v8::Data>,
    _: v8::Local<'s, v8::Value>,
    _: v8::Local<'s, v8::String>,
    _: v8::ModuleImportPhase,
    _: v8::Local<'s, v8::FixedArray>,
) -> Option<v8::Local<'s, v8::Promise>> {
    // V8's import ABI requires a promise unless an exception is *already*
    // pending. TerminateExecution schedules an interrupt. Never settle this
    // promise or enter JS again once the callback returns.
    let pending = v8::PromiseResolver::new(scope)?.get_promise(scope);
    stop(scope);
    Some(pending)
}

fn stop(scope: &mut v8::PinScope<'_, '_>) {
    if let Some(state) = scope.get_slot_mut::<Replay>() {
        state.stopped = true;
    }
    scope.terminate_execution();
}

struct Hooks(v8::Global<v8::Object>);

fn install_prefix_hooks(scope: &mut v8::PinScope<'_, '_>) -> Result<Hooks, String> {
    // The provisional writer uses the stock validation and a separate private
    // callback. Argument evaluation can perform ordinary writes before it.
    // replaceFile reads through a second, ordinary callback because a partial
    // read stops the replay.
    let source = concat!(
        "((stop, partial, read, isProxy) => {const overlay = {fs: partial}; {const globalThis = overlay;",
        include_str!("fs.js"),
        "}\nconst fsInternal = {recordUnchanged: undefined, readStrictUtf8: (() => {const globalThis = {fs: read}; return ",
        include_str!("fs.js"),
        "})().readStrictUtf8};\nconst createReplaceFile = ",
        include_str!("utils.js"),
        "\n",
        include_str!("replay_hooks.js"),
        "\nreturn replayHooks(stop, overlay, isProxy, createReplaceFile(overlay.fs.writeFile)); })"
    );
    let source = v8::String::new(scope, source).ok_or("failed to allocate prefix hooks")?;
    let factory = v8::Script::compile(scope, source, None)
        .and_then(|script| script.run(scope))
        .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        .ok_or("failed to compile prefix hooks")?;
    let stop = v8::Function::new(scope, unavailable_call).ok_or("failed to create prefix stop")?;
    let partial = v8::Boolean::new(scope, true);
    let partial = v8::Function::builder(fs_callback)
        .data(partial.into())
        .build(scope)
        .ok_or("failed to bind provisional writer")?;
    let read = v8::Function::new(scope, fs_callback).ok_or("failed to bind replay reader")?;
    let receiver = v8::undefined(scope).into();
    let is_proxy = v8::Function::new(scope, is_proxy).ok_or("failed to bind proxy check")?;
    let hooks = factory
        .call(
            scope,
            receiver,
            &[stop.into(), partial.into(), read.into(), is_proxy.into()],
        )
        .and_then(|value| value.to_object(scope))
        .ok_or("failed to initialize prefix hooks")?;
    Ok(Hooks(v8::Global::new(scope, hooks)))
}

fn is_proxy(
    _: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    retval.set_bool(args.get(0).is_proxy());
}

extern "C" fn initialize_meta(
    context: v8::Local<v8::Context>,
    _: v8::Local<v8::Module>,
    meta: v8::Local<v8::Object>,
) {
    // SAFETY: V8 passes the active context of this module evaluation.
    v8::callback_scope!(unsafe scope, context);
    let Some(hooks) = scope.get_slot::<Hooks>() else {
        return stop(scope);
    };
    let hooks = v8::Local::new(scope, &hooks.0);
    for name in ["stop", "write", "replaceFile", "member", "call"] {
        let Some(key) = v8::String::new(scope, name) else {
            return stop(scope);
        };
        let Some(hook) = hooks.get(scope, key.into()) else {
            return stop(scope);
        };
        if meta.create_data_property(scope, key.into(), hook) != Some(true) {
            return stop(scope);
        }
    }
    if meta.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
        stop(scope);
    }
}

fn fs_callback(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) {
    let Some(state) = scope.get_slot::<Replay>() else {
        return stop(scope);
    };
    if state.stopped || state.cancellation.is_cancelled() || state.calls_left == 0 {
        return stop(scope);
    }
    let budget = state.bytes_left;
    let Some((mut request, remaining)) = read_request(scope, args.get(0), budget) else {
        return stop(scope);
    };
    if args.data().is_true() {
        request["partial"] = true.into();
    }
    let Some(state) = scope.get_slot_mut::<Replay>() else {
        return stop(scope);
    };
    state.bytes_left = remaining;
    state.calls_left -= 1;
    let left = state.active_time.pause(Instant::now());
    if left.is_zero() || state.cancellation.is_cancelled() {
        state.cancellation.cancel();
        return stop(scope);
    }
    let response = (state.invoke)(request);
    state.active_time.resume(Instant::now(), left);
    let Some(response) = response else {
        return stop(scope);
    };
    if state.cancellation.is_cancelled() || response.len() > state.bytes_left {
        return stop(scope);
    }
    state.bytes_left -= response.len();
    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        return stop(scope);
    };
    let promise = resolver.get_promise(scope);
    let resolver = v8::Global::new(scope, resolver);
    let Some(state) = scope.get_slot_mut::<Replay>() else {
        return stop(scope);
    };
    state.responses.push((resolver, response));
    retval.set(promise.into());
}

// fs.js creates a private null-prototype record with own data properties.
// Copy its primitive fields directly. Stringifying first can flatten or
// escape a huge JS rope before we have a chance to reject its length.
fn read_request(
    scope: &mut v8::PinScope<'_, '_>,
    arg: v8::Local<v8::Value>,
    mut budget: usize,
) -> Option<(Value, usize)> {
    let object = v8::Local::<v8::Object>::try_from(arg).ok()?;
    let keys = object.get_own_property_names(scope, Default::default())?;
    let mut fields = serde_json::Map::new();
    for index in 0..keys.length() {
        let key = v8::Local::<v8::String>::try_from(keys.get_index(scope, index)?).ok()?;
        budget = budget.checked_sub(key.utf8_length(scope))?;
        let field = object.get(scope, key.into())?;
        let field = if let Ok(string) = v8::Local::<v8::String>::try_from(field) {
            if string.length() > budget {
                return None;
            }
            budget = budget.checked_sub(string.utf8_length(scope))?;
            Value::String(string.to_rust_string_lossy(scope))
        } else if field.is_boolean() {
            Value::Bool(field.boolean_value(scope))
        } else {
            Value::from(v8::Local::<v8::Uint32>::try_from(field).ok()?.value())
        };
        fields.insert(key.to_rust_string_lossy(scope), field);
    }
    Some((Value::Object(fields), budget))
}

#[cfg(test)]
#[path = "replay_tests.rs"]
mod tests;
