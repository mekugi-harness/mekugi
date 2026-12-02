use super::gh;
use super::run_vcs;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;

const TARGET: &str = "MEKUGI_TEST_GH_TARGET";
const SOURCE: &str = "MEKUGI_TEST_GH_SOURCE";

#[test]
fn gh_shim_exec_fixture() {
    let Ok(target) = std::env::var(TARGET) else {
        return;
    };
    let args: Vec<_> = std::env::var("MEKUGI_TEST_GH_ARGS")
        .unwrap()
        .split('\n')
        .map(OsString::from)
        .collect();
    let ctx = super::ShimContext {
        socket_path: None,
        vcs_dir: None,
        sudo_dir: None,
        thread_id: String::new(),
        item_id: String::new(),
        skill_read_receipt: None,
    };
    std::process::exit(run_vcs(
        &ctx, &target, "gh", /*default_path*/ false, &args,
    ));
}

fn run_gh(target: &Path, source: &Path, args: &[&str]) -> std::process::Output {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "shim::vcs::tests::gh_shim_exec_fixture",
            "--nocapture",
        ])
        .env(TARGET, target)
        .env(SOURCE, source)
        .env("MEKUGI_TEST_GH_ARGS", args.join("\n"))
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn gh_shim_exec_uses_checked_bytes_when_source_changes() {
    let temp = tempfile::tempdir().unwrap();
    let gh = temp.path().join("gh");
    let source = temp.path().join("query file");
    fs::write(
        &gh,
        r#"#!/bin/sh
printf '%s' 'mutation { update }' > "$MEKUGI_TEST_GH_SOURCE"
printf '<%s>\n' "$@" >&2
exec /bin/cat > "$MEKUGI_TEST_GH_SOURCE-observed"
"#,
    )
    .unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();

    let document = b"# mutation\nquery { viewer { login } }\n";
    let payload = br#"{"query":"{ viewer { login } }","variables":{"text":"mutation"}}"#;
    let field_from_file = format!("query=@{}", source.display());
    let input_from_file = format!("--input={}", source.display());
    for (args, bytes, forwarded) in [
        (
            ["api", "graphql", "-F", &field_from_file],
            document.as_slice(),
            "<api>\n<graphql>\n<--field=query=@->\n",
        ),
        (
            ["api", "graphql", &input_from_file, "--silent"],
            payload.as_slice(),
            "<api>\n<graphql>\n<--input=->\n<--silent>\n",
        ),
    ] {
        fs::write(&source, bytes).unwrap();
        let output = run_gh(&gh, &source, &args);
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{stderr}");
        assert!(stderr.ends_with(forwarded), "{stderr}");
        assert_eq!(
            fs::read(temp.path().join("query file-observed")).unwrap(),
            bytes
        );
        assert_eq!(fs::read(&source).unwrap(), b"mutation { update }");
        if args[2].starts_with("--input=") {
            assert!(stderr.starts_with(&format!("<--header=Content-Length: {}>\n", bytes.len())));
        }
    }
}

#[test]
fn gh_shim_exec_guards_uncertain_file_queries() {
    let temp = tempfile::tempdir().unwrap();
    let gh = temp.path().join("gh");
    let source = temp.path().join("query");
    fs::write(&gh, "#!/bin/sh\nprintf 'unexpected execution'\n").unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
    let query = format!("query=@{}", source.display());

    let mut guarded_cases = vec![run_gh(&gh, &source, &["api", "graphql", "-F", &query])];
    fs::create_dir(&source).unwrap();
    guarded_cases.push(run_gh(&gh, &source, &["api", "graphql", "-F", &query]));
    fs::remove_dir(&source).unwrap();

    for bytes in [
        b"query { viewer { login } } mutation { update }".as_slice(),
        b"query { unbalanced".as_slice(),
        b"query { \xff }".as_slice(),
        vec![b' '; gh::MAX_QUERY_BYTES + 1].as_slice(),
    ] {
        fs::write(&source, bytes).unwrap();
        guarded_cases.push(run_gh(&gh, &source, &["api", "graphql", "-F", &query]));
    }

    for bytes in [
        br#"{"query":"mutation { update }"}"#.as_slice(),
        br#"{"query":"{ ok }","query":"mutation { update }"}"#,
        br#"{"query":"{ ok }","extensions":{}}"#,
        br#"{"query":null}"#,
    ] {
        fs::write(&source, bytes).unwrap();
        guarded_cases.push(run_gh(
            &gh,
            &source,
            &["api", "graphql", "--input", source.to_str().unwrap()],
        ));
    }

    for output in guarded_cases {
        assert_eq!(output.status.code(), Some(1));
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("remote write denied"), "{stderr}");
        assert!(!output.stdout.ends_with(b"unexpected execution"));
    }
}
