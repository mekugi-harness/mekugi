use super::SourcePlanner;

#[test]
fn replays_successive_frontiers_in_their_enclosing_branch() {
    let mut planner = SourcePlanner::default();
    let mut source = String::from("if (enabled) { await fs.writeFile(path, 'title=' + 'ne");
    for (suffix, visible) in [("", "ne"), ("w", "new"), (" title", "new title")] {
        source.push_str(suffix);
        let program = planner.plan(&source).unwrap();
        assert!(program.starts_with(&format!(
            "if (enabled) {{ await import.meta.write(fs)(path, 'title=' + '{visible}')"
        )));
        assert!(program.ends_with("import.meta.stop();}"));
    }
    source.push_str("'); }\nawait later.");
    let program = planner.plan(&source).unwrap();
    assert!(
        program.starts_with("if (enabled) { await fs.writeFile(path, 'title=' + 'new title'); }")
    );
    assert!(!program.contains("import.meta.write"));
}

#[test]
fn template_text_is_not_javascript_punctuation() {
    let program = SourcePlanner::default()
        .plan("await fs.writeFile(p, `const x = ${label};\n if (x) { //")
        .unwrap();
    assert_eq!(
        program,
        "await import.meta.write(fs)(p, `const x = ${label};\n if (x) { //`)"
    );
}

#[test]
fn unfinished_operands_do_not_dispatch_the_enclosing_operation() {
    let completed = "await fs.writeFile('first', 'ok'); ";
    for tail in [
        "await fs.rm('src-o",
        "await fs.chmod(path, '07",
        "await fs.writeFile('par",
        "await fs.writeFile(path, 'ok', { flag: 'w",
        "await fs.writeFile(path, 'prefix' +",
        "await utils.replaceFile('par",
        "await utils.replaceFile(path, 'old",
        "await utils.replaceFile(path, 'old', 'new', { start: '1",
        "await fs.writeFile(path, 'n\\u0",
    ] {
        let program = SourcePlanner::default()
            .plan(&format!("{completed}{tail}"))
            .unwrap();
        assert!(
            program.starts_with(completed.trim_end()),
            "{tail}: {program}"
        );
        assert!(
            !program.contains("import.meta.write") && !program.contains("import.meta.replaceFile"),
            "{tail}: {program}"
        );
    }
    let opaque = SourcePlanner::default()
        .plan("await fs.writeFile(path, helper('n')")
        .unwrap();
    assert!(opaque.starts_with("await import.meta.write(fs)(path, helper('n')"));
}

#[test]
fn parsed_arguments_keep_reached_expressions_but_never_call_an_unfinished_callee() {
    let program = SourcePlanner::default()
        .plan("while (ready) { outer(await fs.rm('done'), unavailable.")
        .unwrap();
    assert!(
        program.starts_with(
            "while (ready) { outer(await fs.rm('done'), unavailable[import.meta.stop()]"
        )
    );
    assert!(program.ends_with("import.meta.stop())\n;import.meta.stop();}"));
}

#[test]
fn authored_metadata_cannot_observe_private_hooks() {
    let program = SourcePlanner::default()
        .plan("before(); if (import /*x*/ . meta.write) later();")
        .unwrap();
    assert_eq!(program, "before(); if (import.meta.stop().write) later();");
}

#[test]
fn truncating_a_binding_must_not_expose_a_global_to_earlier_code() {
    let program = SourcePlanner::default()
        .plan("fs.rm('wrong'); const fs = /*")
        .unwrap();
    assert_eq!(program, "fs.rm('wrong'); const fs =import.meta.stop()");
}

#[test]
fn an_unfinished_return_must_not_resume_the_hoisted_callers_continuation() {
    let program = SourcePlanner::default()
        .plan("f(); fs.rm('wrong'); function f(){ return")
        .unwrap();
    assert!(program.contains("function f(){ return import.meta.stop()"));
}

#[test]
fn provisional_method_calls_use_the_same_guard_regardless_of_member_name() {
    for key in ["replace", "slice", "authored"] {
        let source = format!("await fs.writeFile(p, old.{key}(/x/, 'n");
        let program = SourcePlanner::default().plan(&source).unwrap();
        assert_eq!(
            program,
            format!("await import.meta.write(fs)(p, import.meta.member(old,\"{key}\")(/x/, 'n'))"),
        );
    }
    for callee in ["String", "authored", "getFunction()"] {
        let source = format!("await fs.writeFile(p, {callee}('n");
        let program = SourcePlanner::default().plan(&source).unwrap();
        assert_eq!(
            program,
            format!("await import.meta.write(fs)(p, import.meta.call({callee})('n'))")
        );
    }
    let nested = "await fs.writeFile(p, `title=${helper('n";
    let program = SourcePlanner::default().plan(nested).unwrap();
    assert_eq!(
        program,
        "await import.meta.write(fs)(p, `title=${import.meta.call(helper)('n')}`)"
    );
    let source = "await fs.writeFile(p, old[key](needle, 'n";
    assert_eq!(
        SourcePlanner::default().plan(source).unwrap(),
        "await import.meta.write(fs)(p, import.meta.member(old,(key))(needle, 'n'))"
    );
}
