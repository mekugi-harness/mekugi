use std::fs;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::execute;

fn s(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_string()).collect()
}

#[test]
fn single_file_and_ranges() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("sample.txt");
    fs::write(&file, "one\r\ntwo\rthree\nfour").unwrap();
    let path = file.to_string_lossy().into_owned();

    let out = execute(&s(&[&path]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stderr, "");
    assert_eq!(out.stdout, "one\r\ntwo\rthree\nfour");

    let out = execute(&s(&[&path, "2:3"]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "two\rthree\n");

    let out = execute(&s(&[&path, "2-4", "--number"]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "     2\ttwo\n     3\tthree\n     4\tfour\n");

    // 0:N normalizes start to 1.
    let out = execute(&s(&[&path, "0:2"]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "one\r\ntwo\r");
}

#[test]
fn head_and_tail_line_options() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("lines.txt");
    fs::write(&file, "a\nb\nc\nd\ne\n").unwrap();
    let path = file.to_string_lossy().into_owned();

    let out = execute(&s(&["-n", "2", &path]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "a\nb\n");

    let out = execute(&s(&["-n", "2", "--tail", &path]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "d\ne\n");

    let out = execute(&s(&["--tail", &path]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "a\nb\nc\nd\ne\n");

    // Repeated idempotent flags and last -n wins
    let out = execute(&s(&[
        "-n", "5", "-n", "02", "--tail", "--tail", "--number", "--number", &path,
    ]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "     4\td\n     5\te\n");

    // -n and --tail work across multiple paths
    let file2 = dir.path().join("lines2.txt");
    fs::write(&file2, "x\ny\nz\n").unwrap();
    let path2 = file2.to_string_lossy().into_owned();
    let out = execute(&s(&["-n", "1", "--tail", &path, &path2]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(
        out.stdout,
        format!("--- 1 \"{path}\" 5:5 ---\ne\n\n--- 2 \"{path2}\" 3:3 ---\nz\n")
    );
}

#[test]
fn bundle_spans_follow_the_displayed_source_rows() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("lines").display().to_string();
    fs::write(&path, "a\nb\nc\nd\ne\nf").unwrap();
    let empty = dir.path().join("empty").display().to_string();
    fs::write(&empty, "").unwrap();

    let out = execute(&s(&["-n", "2", &path, "2:5", "4:6"]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(
        out.stdout,
        format!("--- 1 \"{path}\" 2:3 ---\nb\nc\n\n--- 2 \"{path}\" 4:5 ---\nd\ne\n")
    );

    let out = execute(&s(&[
        "--number", "--tail", "-n", "2", &path, "2:5", &empty, &path, "3:20", "4:4",
    ]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stderr, "");
    assert_eq!(
        out.stdout,
        format!(
            "2 path=\"{empty}\" shown=none omitted=none status=complete\n\
             \n--- 1 \"{path}\" 4:5 ---\n     4\td\n     5\te\n\
             \n--- 3 \"{path}\" 5:6 ---\n     5\te\n     6\tf\n\
             \n--- 4 \"{path}\" 4:4 ---\n     4\td\n"
        )
    );
}

#[test]
fn strict_range_validation_and_disambiguation() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, "one\ntwo\n").unwrap();
    let path = file.to_string_lossy().into_owned();

    // Bare line numbers (when not an existing file), A:+C, A,B, reversed, and zero-end ranges are rejected
    for bad_range in ["2", "10:+5", "1,3", "5:2", "0:0"] {
        let out = execute(&s(&[&path, bad_range]));
        assert_eq!(out.exit_code, 1, "expected failure for {bad_range}");
        assert!(
            out.stderr.contains("invalid line range"),
            "unexpected stderr for {bad_range}: {:?}",
            out.stderr
        );
    }

    // Leading zeros in ranges are accepted
    let out = execute(&s(&[&path, "01:02"]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "one\ntwo\n");

    // Existing numeric filenames are read rather than rejected as malformed ranges
    let numeric_file = dir.path().join("123");
    fs::write(&numeric_file, "numeric\n").unwrap();
    let out = execute(&s(&[&numeric_file.to_string_lossy()]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "numeric\n");

    // -n rejects ranges
    let out = execute(&s(&["-n", "1-5", &path]));
    assert_eq!(out.exit_code, 1);
    assert!(out.stderr.contains("-n takes a row count, not a range"));

    // Range-like first operand requires ./
    let out = execute(&s(&["1:5"]));
    assert_eq!(out.exit_code, 1);
    assert!(out.stderr.contains("requires ./ prefix"));

    // Inline PATH:ROW and PATH:START:END ranges work when literal file does not exist
    let inline_row = format!("{path}:2");
    let out = execute(&s(&[&inline_row]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "two\n");

    let inline_range = format!("{path}:1:2");
    let out = execute(&s(&[&inline_range]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "one\ntwo\n");

    let literal_colon = dir.path().join("file:2");
    fs::write(&literal_colon, "literal\n").unwrap();
    let out = execute(&s(&[&literal_colon.to_string_lossy()]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "literal\n");

    let out = execute(&s(&["-r", &path, "--extra=yes", "1:2"]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "one\ntwo\n");
    assert_eq!(out.stderr, "");

    let out = execute(&s(&["--", "--max-tokens=0"]));
    assert_eq!(out.exit_code, 1);
    assert!(out.stderr.contains("ENOENT"));
}

#[test]
fn utf8_eof_and_generated_advisory() {
    let dir = TempDir::new().unwrap();
    let bad = dir.path().join("bad.bin");
    fs::write(&bad, [0xff, 0xfe, b'\n']).unwrap();
    let out = execute(&s(&[&bad.to_string_lossy()]));
    assert_eq!(out.exit_code, 1);
    assert!(out.stderr.contains("not UTF-8"));

    let generated = dir.path().join("gen.go");
    fs::write(
        &generated,
        "// Code generated by protoc; DO NOT EDIT.\npackage gen\n",
    )
    .unwrap();
    // Plain single-file mcat preserves exact bytes without injecting advisory stderr.
    let out = execute(&s(&[&generated.to_string_lossy()]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(
        out.stdout,
        "// Code generated by protoc; DO NOT EDIT.\npackage gen\n"
    );
    assert_eq!(out.stderr, "");

    // Ranged read on a generated file still surfaces the advisory on stderr.
    let out = execute(&s(&[&generated.to_string_lossy(), "1:2"]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(
        out.stdout,
        "// Code generated by protoc; DO NOT EDIT.\npackage gen\n"
    );
    assert!(
        out.stderr
            .contains("Generated file: edit the source and regenerate.")
    );

    let out = execute(&s(&[&generated.to_string_lossy(), "10:12"]));
    assert_eq!(out.exit_code, 1);
    assert!(out.stderr.contains("rows 10:12 past EOF (2 rows)"));
}

#[test]
fn bundle_reports_each_failed_scan_once_and_each_bad_range_in_order() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("ok");
    fs::write(&file, "same\nsame\n").unwrap();
    let path = file.to_string_lossy();
    let missing = dir.path().join("missing").display().to_string();
    let other = dir.path().join("other").display().to_string();

    let out = execute(&s(&[
        &path, "1:1", &missing, "1:2", &path, "3:4", &other, &missing, "2:3", &path, "5:6", "2:2",
    ]));
    assert_eq!(out.exit_code, 1);
    assert_eq!(
        out.stderr,
        format!(
            "mcat: \"{missing}\": ENOENT: no such file or directory\n\
             mcat: \"{path}\": rows 3:4 past EOF (2 rows)\n\
             mcat: \"{other}\": ENOENT: no such file or directory\n\
             mcat: \"{path}\": rows 5:6 past EOF (2 rows)\n"
        )
    );
    assert_eq!(
        out.stdout,
        format!(
            "2 path=\"{missing}\" shown=none omitted=none status=failed\n\
             3 path=\"{path}\" shown=none omitted=none status=failed\n\
             4 path=\"{other}\" shown=none omitted=none status=failed\n\
             5 path=\"{missing}\" shown=none omitted=none status=failed\n\
             6 path=\"{path}\" shown=none omitted=none status=failed\n\
             \n--- 1 \"{path}\" 1:1 ---\nsame\n\
             \n--- 7 \"{path}\" 2:2 ---\nsame\n"
        )
    );

    let retry = execute(&s(&[&missing, "1:2", "2:3"]));
    assert_eq!(retry.exit_code, 1);
    assert_eq!(
        retry.stderr,
        format!("mcat: \"{missing}\": ENOENT: no such file or directory\n")
    );
}

#[test]
fn bundle_keeps_generated_advice_after_shared_read_errors() {
    let dir = TempDir::new().unwrap();
    let directory = dir.path().to_string_lossy();
    let bad = dir.path().join("bad").display().to_string();
    fs::write(&bad, [b'a', b'\n', 0xff]).unwrap();
    let plain = dir.path().join("plain").display().to_string();
    fs::write(&plain, "ordinary\n").unwrap();
    let first = dir.path().join("z.go").display().to_string();
    let second = dir.path().join("a.go").display().to_string();
    for path in [&first, &second] {
        fs::write(
            path,
            "// Code generated by protoc; DO NOT EDIT.\npackage gen\n",
        )
        .unwrap();
    }
    let out = execute(&s(&[
        &first, "1:1", &directory, "1:1", "2:2", &bad, "1:1", "2:2", &plain, &second, &first, "2:2",
    ]));
    assert_eq!(out.exit_code, 1);
    assert_eq!(
        out.stderr,
        format!(
            "mcat: \"{directory}\": not a regular file\n\
             mcat: \"{bad}\": not UTF-8\n\
             mcat: \"{first}\", \"{second}\": Generated file: edit the source and regenerate.\n"
        )
    );
    assert_eq!(out.stdout.matches("status=failed").count(), 4);
    assert!(
        out.stdout
            .contains(&format!("--- 6 \"{plain}\" 1:1 ---\nordinary\n"))
    );
}

#[test]
fn bundle_framing_partial_failure_and_complete_large_file() {
    let dir = TempDir::new().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    let missing = dir.path().join("missing.txt");
    fs::write(&a, "a1\na2\na3\n").unwrap();
    fs::write(&b, "b1\nb2\n").unwrap();

    let a_str = a.to_string_lossy().into_owned();
    let b_str = b.to_string_lossy().into_owned();
    let missing_str = missing.to_string_lossy().into_owned();

    // Multi-range same file + another file
    let out = execute(&s(&[&a_str, "1:1", "3:3", &b_str]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stderr, "");
    assert_eq!(
        out.stdout,
        format!(
            "--- 1 \"{a_str}\" 1:1 ---\na1\n\n--- 2 \"{a_str}\" 3:3 ---\na3\n\n--- 3 \"{b_str}\" 1:2 ---\nb1\nb2\n"
        )
    );

    // Partial failure preserves valid reads
    let out = execute(&s(&[&a_str, &missing_str]));
    assert_eq!(out.exit_code, 1);
    assert!(out.stdout.contains(&format!(
        "2 path=\"{missing_str}\" shown=none omitted=none status=failed"
    )));
    assert!(
        out.stdout
            .contains(&format!("--- 1 \"{a_str}\" 1:3 ---\na1\na2\na3\n"))
    );
    assert!(out.stderr.contains("ENOENT"));

    // Large file prints completely without truncation
    let large = dir.path().join("large.txt");
    let expected: String = (1..=3000)
        .map(|i| format!("line-{i:04} {}\n", "x".repeat(40)))
        .collect();
    fs::write(&large, &expected).unwrap();
    let out = execute(&s(&[&large.to_string_lossy()]));
    assert_eq!(out.exit_code, 0);
    assert!(out.stderr.contains("3000 lines; use mfinspect"));
    assert_eq!(out.stdout.len(), expected.len());
    assert_eq!(out.stdout, expected);
}

#[test]
fn large_unranged_advisory_respects_threshold_and_ranges() {
    let dir = TempDir::new().unwrap();
    let short = dir.path().join("short.rs");
    let short_body: String = (1..=299).map(|i| format!("let x{i} = {i};\n")).collect();
    fs::write(&short, &short_body).unwrap();
    let out = execute(&s(&[&short.to_string_lossy()]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stderr, "");

    let long = dir.path().join("long.rs");
    let long_body: String = (1..=300).map(|i| format!("let x{i} = {i};\n")).collect();
    fs::write(&long, &long_body).unwrap();
    let long_str = long.to_string_lossy().to_string();

    let out = execute(&s(&[&long_str]));
    assert_eq!(out.exit_code, 0);
    assert!(out.stderr.contains("300 lines; use mfinspect"));

    let out = execute(&s(&["--number", &long_str]));
    assert_eq!(out.exit_code, 0);
    assert!(out.stderr.contains("300 lines; use mfinspect"));

    let out = execute(&s(&[&long_str, "1:50"]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stderr, "");

    let out = execute(&s(&["-n", "50", &long_str]));
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stderr, "");
}
