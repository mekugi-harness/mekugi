use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::ActiveTime;
use super::DEADLINE;

fn run_replay(
    source: &str,
    invoke: impl FnMut(Value) -> Option<String> + Send + 'static,
    token: CancellationToken,
) -> Result<(), String> {
    let source = source.to_owned();
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async move {
            tokio::task::spawn_blocking(move || super::replay_source(&source, None, invoke, token))
                .await
                .unwrap()
        })
}

fn replay(source: &str) -> Vec<Value> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&calls);
    run_replay(
        source,
        move |op| {
            let reply = match op["path"].as_str() {
                _ if op.get("partial") == Some(&Value::Bool(true)) => None,
                Some("unknown") => None,
                Some("record.json") => {
                    Some(json!({"value": "{\"n\":1,\"keep\":true}"}).to_string())
                }
                Some("baseline") => Some(r#"{"value":"mode=off\nworkers=2\n"}"#.to_owned()),
                _ => Some("{}".to_owned()),
            };
            recorded.lock().unwrap().push(op);
            reply
        },
        CancellationToken::new(),
    )
    .unwrap();
    Arc::into_inner(calls).unwrap().into_inner().unwrap()
}

#[test]
fn ordinary_module_reaches_sequential_writes_with_native_string_semantics() {
    let calls = replay(
        r#"
        const old = await fs.readFile("baseline", "utf8");
        const save = fs.writeFile;
        if (old.includes("off")) await save("out", old.replace(/mode=.+/, "mode=manual"));
        await fs.chmod("out", "0644");
    "#,
    );
    assert_eq!(
        calls,
        vec![
            json!({"op":"readFile","path":"baseline"}),
            json!({"op":"writeFile","path":"out","flag":"w","data":"mode=manual\nworkers=2\n"}),
            json!({"op":"chmod","path":"out","mode":420}),
        ]
    );
}

#[test]
fn update_json_replays_only_complete_calls_through_the_overlay() {
    let calls = replay(
        r#"
        await utils.updateJson("record.json", state => ({ ...state, n: state.n + 1 }));
        import.meta.member(utils, "updateJson")("unreached", JSON.parse);
        "#,
    );
    assert_eq!(
        calls,
        vec![
            json!({"op":"readFile","path":"record.json"}),
            json!({"op":"writeFile","path":"record.json","flag":"w","data":"{\n  \"n\": 2,\n  \"keep\": true\n}\n"}),
        ]
    );
}

#[test]
fn unavailable_dependencies_do_not_enter_catch_finally_or_queued_reactions() {
    for blocked in [
        "tools.exec_command({})",
        "load('x')",
        "typeof tools",
        "import('x')",
        "fs.rm('unknown')",
        "Math.random()",
        "Date.now()",
        "new Uint8Array(2)",
        "fetch('x')",
        "typeof preloadSpecificName",
        "'preloadSpecificName' in globalThis",
        "Object.keys(globalThis)",
        "import.meta.stop()",
    ] {
        let source = format!(
            r#"
            await fs.rm("first");
            Promise.resolve().then(() => fs.rm("later"));
            try {{ {blocked}; }} catch {{ fs.rm("caught"); }} finally {{ fs.rm("finally"); }}
            fs.rm("after");
        "#
        );
        let calls = replay(&source);
        let paths: Vec<_> = calls
            .iter()
            .map(|op| op["path"].as_str().unwrap())
            .collect();
        let expected = if blocked.contains("unknown") {
            vec!["first", "unknown"]
        } else {
            vec!["first"]
        };
        assert_eq!(paths, expected, "{blocked}");
    }
}

#[test]
fn stopping_a_microtask_never_delivers_an_earlier_pending_host_response() {
    // A malformed JSON reply detects delivery even if the pending JS reaction
    // never runs. V8 can clear its termination flag at the checkpoint.
    let source = r#"
        const waiting = fs.readFile('baseline', 'utf8');
        Promise.resolve().then(() => import.meta.stop());
        await waiting;
        fs.rm('resumed');
    "#;
    run_replay(
        source,
        |_| Some("malformed".to_owned()),
        CancellationToken::new(),
    )
    .unwrap();
}

#[test]
fn growing_data_calls_genuine_builtins_but_never_enters_opaque_functions() {
    for (data, expected) in [
        (
            "import.meta.member(old,'replace')(/mode=.+/,'mode=ma')",
            "mode=ma\nworkers=2\n",
        ),
        ("import.meta.call(String)('part')", "part"),
        (
            "import.meta.member(String,'raw')({raw:['<','>']},'ne')",
            "<ne>",
        ),
        ("import.meta.member('123','slice')(0, '2')", "12"),
        ("'title=' + 'ne'", "title=ne"),
    ] {
        let calls = replay(&format!(
            r#"
            const old = await fs.readFile('baseline', 'utf8');
            import.meta.write(fs)('out', {data});
        "#
        ));
        assert_eq!(calls.last().unwrap()["data"], expected, "{data}");
        assert_eq!(calls.last().unwrap()["partial"], true);
    }
    for code in [
        "const f = s => s.length < 5 ? 'short' : 'long'; return import.meta.call(f)('ne');",
        "return import.meta.call((s => s).bind(null))('ne');",
        "return import.meta.call(new Proxy(s => s, {}))('ne');",
        "String.prototype.replace = s => 'fake'; return import.meta.member('off','replace')(/off/,'ne');",
        "RegExp.prototype[Symbol.replace] = s => 'fake'; return import.meta.member('off','replace')(/off/,'ne');",
        "RegExp.prototype.exec = () => null; return import.meta.member('off','replace')(/off/,'ne');",
        "RegExp.prototype.exec = s => fs.rm('opaque'); return String(import.meta.member(/off/,'test')('ne'));",
    ] {
        assert!(
            replay(&format!(
                "import.meta.write(fs)('out', (() => {{{code}}})());"
            ))
            .is_empty(),
            "{code}"
        );
    }
}

#[test]
fn unawaited_host_continuations_do_not_outlive_the_module() {
    let calls = replay(
        r#"
        fs.readFile("baseline","utf8").then(() => fs.rm("too-late"));
        await Promise.resolve();
        fs.rm("reached");
    "#,
    );
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1]["path"], "reached");
    let calls = replay(r#"fs.readFile("baseline","utf8").then(() => fs.rm("too-late"));"#);
    assert_eq!(calls, vec![json!({"op": "readFile", "path": "baseline"})]);
}

#[test]
fn callback_work_is_bounded_and_quota_stop_cannot_select_a_fallback() {
    let calls = replay(
        r#"
        await fs.mkdir("reached");
        try {
            await fs.writeFile("large", "x".repeat(9 * 1024 * 1024));
        } finally { await fs.rm("fallback"); }
    "#,
    );
    assert_eq!(
        calls,
        vec![json!({"op":"mkdir","path":"reached","recursive":false})]
    );
}

#[test]
fn a_partial_write_marks_only_its_own_dispatch_and_ends_the_replay() {
    let calls = replay(
        r#"
        import.meta.write(fs)("out", (fs.rm("evaluated"), "part")); fs.rm("after");
    "#,
    );
    assert_eq!(
        calls,
        vec![
            json!({"op":"rm","path":"evaluated","force":false,"recursive":false}),
            json!({"op":"writeFile","path":"out","flag":"w","data":"part","partial":true}),
        ]
    );
    for setup in [
        "const fs = {writeFile() { globalThis.fs.rm('wrong') }};",
        "Object.defineProperty(fs,'writeFile',{get() { fs.rm('wrong'); }});",
    ] {
        assert!(
            replay(&format!(
                "{setup} import.meta.write(fs)(fs.rm('evaluated'), 'part')"
            ))
            .is_empty()
        );
    }
    for args in ["'out', 42", "'bad\\0path', 'draft'", "'out', 'draft'"] {
        let calls = replay(&format!(
            "try {{ await import.meta.write(fs)({args}); }} catch {{ fs.rm('caught'); }} finally {{ fs.rm('finally'); }}"
        ));
        assert!(
            calls.iter().all(|op| op["partial"] == true),
            "{args}: {calls:?}"
        );
        assert_eq!(calls.len(), usize::from(args == "'out', 'draft'"));
    }
}

#[test]
fn slow_baseline_does_not_exhaust_the_javascript_budget() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&calls);
    run_replay(
        "const old = await fs.readFile('in', 'utf8'); await fs.writeFile('out', old + '!');",
        move |op| {
            let result = if op["op"] == "readFile" {
                // A normal executor round trip can outlast a whole JS budget.
                std::thread::sleep(DEADLINE + Duration::from_millis(50));
                r#"{"value":"slow"}"#
            } else {
                "{}"
            };
            recorded.lock().unwrap().push(op);
            Some(result.to_owned())
        },
        CancellationToken::new(),
    )
    .unwrap();
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1]["data"], "slow!");
}

#[test]
fn active_time_is_cumulative_across_executor_waits() {
    let mut now = Instant::now();
    let quantum = Duration::from_millis(100);
    let (deadline, updates) = watch::channel(Some(now + quantum * 3));
    let clock = ActiveTime(deadline);
    for left in [quantum * 2, quantum] {
        now += quantum;
        assert_eq!(clock.pause(now), left);
        now += Duration::from_secs(3);
        assert_eq!(*updates.borrow(), None);
        clock.resume(now, left);
        assert_eq!(*updates.borrow(), Some(now + left));
    }
    assert_eq!(clock.pause(now + quantum), Duration::ZERO);
}

#[test]
fn replay_disposes_globals_and_stops_running_js_on_deadline_or_cancellation() {
    replay("globalThis.previousReplay = true;");
    assert!(replay("if (globalThis.previousReplay) fs.rm('leaked');").is_empty());
    assert!(
        run_replay(
            "await fs.mkdir('started'); while(true) {}",
            |_| Some("{}".to_owned()),
            CancellationToken::new()
        )
        .is_err()
    );
    let token = CancellationToken::new();
    let cancel = token.clone();
    assert!(
        run_replay(
            "fs.rm('started'); while(true) {}",
            move |_| {
                cancel.cancel();
                Some("{}".to_owned())
            },
            token
        )
        .is_err()
    );
    assert_eq!(replay("fs.mkdir('next')").len(), 1);
}

#[test]
fn replace_text_runs_in_replay_and_streams_partial_writes_safely() {
    let calls = replay(
        r#"
        const old = await fs.readFile("baseline", "utf8");
        await fs.writeFile("out", utils.replaceText(old, "mode=off", "mode=manual"));
    "#,
    );
    assert_eq!(
        calls,
        vec![
            json!({"op":"readFile","path":"baseline"}),
            json!({"op":"writeFile","path":"out","flag":"w","data":"mode=manual\nworkers=2\n"}),
        ]
    );

    // Partial write with growing newText streams through import.meta.member(utils, "replaceText").
    let partial = replay(
        r#"
        const old = await fs.readFile("baseline", "utf8");
        await import.meta.write(fs)("out", import.meta.member(utils, "replaceText")(old, "mode=off", "mode=ma"));
    "#,
    );
    assert_eq!(
        partial,
        vec![
            json!({"op":"readFile","path":"baseline"}),
            json!({"op":"writeFile","path":"out","flag":"w","data":"mode=ma\nworkers=2\n","partial":true}),
        ]
    );

    // Incomplete or invalid replaceText arguments during provisional replay stop cleanly without writing.
    for bad in [
        r#"await import.meta.write(fs)("out", import.meta.member(utils, "replaceText")(old, "mode=o"));"#,
        r#"await import.meta.write(fs)("out", import.meta.member(utils, "replaceText")(old, "", "x"));"#,
        r#"await import.meta.write(fs)("out", import.meta.member(utils, "replaceText")(old, "mode=off", "x", { all: true }));"#,
        r#"await import.meta.write(fs)("out", import.meta.member(utils, "replaceText")(old, "mode=off", "x", { start: 2, end: 1 }));"#,
        r#"await import.meta.write(fs)("out", import.meta.member(utils, "replaceText")(old, "mode=off", "x", { start: 99 }));"#,
    ] {
        let calls = replay(&format!(
            r#"
            const old = await fs.readFile("baseline", "utf8");
            try {{ {bad} }} catch {{ fs.rm("caught"); }} finally {{ fs.rm("finally"); }}
            fs.rm("after");
        "#
        ));
        assert_eq!(
            calls,
            vec![json!({"op":"readFile","path":"baseline"})],
            "{bad}"
        );
    }

    // Clamped end past EOF streams provisional writes like a normal in-range edit.
    let clamped = replay(
        r#"
        const old = await fs.readFile("baseline", "utf8");
        await import.meta.write(fs)("out", import.meta.member(utils, "replaceText")(old, "mode=off", "mode=ma", { end: 99 }));
    "#,
    );
    assert_eq!(
        clamped,
        vec![
            json!({"op":"readFile","path":"baseline"}),
            json!({"op":"writeFile","path":"out","flag":"w","data":"mode=ma\nworkers=2\n","partial":true}),
        ]
    );

    // Completed non-matching replaceText returns content unchanged without throwing so later edits still replay.
    let continued = replay(
        r#"
        let text = await fs.readFile("baseline", "utf8");
        text = utils.replaceText(text, "missing", "x");
        text = utils.replaceText(text, "=", ":");
        text = utils.replaceText(text, "=", ":", { start: 2, end: 2 });
        await import.meta.write(fs)("out", import.meta.member(utils, "replaceText")(text, "mode=off", "mode=ma"));
    "#,
    );
    assert_eq!(
        continued,
        vec![
            json!({"op":"readFile","path":"baseline"}),
            json!({"op":"writeFile","path":"out","flag":"w","data":"mode=ma\nworkers:2\n","partial":true}),
        ]
    );
}

#[test]
fn replace_file_replays_completed_edits_and_skips_unchanged_writes() {
    let calls = replay(
        r#"
        await utils.replaceFile("baseline", s => s);
        await utils.replaceFile("baseline", "mode=off", "mode=manual", { start: 1, end: 1 });
        await utils.replaceFile("baseline", async s => utils.replaceText(s, "workers=2", "workers=3"));
        "#,
    );
    assert_eq!(
        calls,
        vec![
            json!({"op":"readFile","path":"baseline","strictUtf8":true}),
            json!({"op":"readFile","path":"baseline","strictUtf8":true}),
            json!({"op":"writeFile","path":"baseline","flag":"w","data":"mode=manual\nworkers=2\n"}),
            json!({"op":"readFile","path":"baseline","strictUtf8":true}),
            json!({"op":"writeFile","path":"baseline","flag":"w","data":"mode=off\nworkers=3\n"}),
        ]
    );
}

#[test]
fn replace_file_provisional_writes_stop_at_the_overlay() {
    for call in [
        r#"import.meta.replaceFile(utils,false)("baseline", "mode=off", "mode=ma")"#,
        r#"import.meta.replaceFile(utils,true)("baseline", s => import.meta.member(utils,"replaceText")(s,"mode=off","mode=ma"))"#,
    ] {
        let calls = replay(&format!(
            r#"try {{ await {call}; }} catch {{ fs.rm("caught"); }}
                finally {{ fs.rm("finally"); }} fs.rm("after");"#
        ));
        assert_eq!(
            calls,
            vec![
                json!({"op":"readFile","path":"baseline","strictUtf8":true}),
                json!({"op":"writeFile","path":"baseline","flag":"w","data":"mode=ma\nworkers=2\n","partial":true}),
            ]
        );
    }

    // Unfinished literal arguments cannot run callbacks or call a shadowed helper.
    for source in [
        r#"await import.meta.replaceFile(utils,false)("baseline", () => fs.rm("wrong"), "mode=ma");"#,
        r#"utils.replaceFile = () => fs.rm("wrong"); await import.meta.replaceFile(utils,false)("baseline", "mode=off", "mode=ma");"#,
    ] {
        assert!(replay(source).is_empty(), "{source}");
    }
}

#[test]
fn replay_accepts_utf8_encoding_and_null_options() {
    let calls = replay(
        r#"
        const old = await fs.readFile("baseline", { encoding: "utf-8" });
        await fs.writeFile("out", old, "utf-8");
        await fs.writeFile("out-null", "x", null);
        await fs.mkdir("dir-null", null);
    "#,
    );
    assert_eq!(
        calls,
        vec![
            json!({"op":"readFile","path":"baseline"}),
            json!({"op":"writeFile","path":"out","flag":"w","data":"mode=off\nworkers=2\n"}),
            json!({"op":"writeFile","path":"out-null","flag":"w","data":"x"}),
            json!({"op":"mkdir","path":"dir-null","recursive":false}),
        ]
    );
}
