//! Run the same cell against the shipped V8 host and node:fs/promises.
//! Inspect disk separately: a matching JS return value does not prove a copy
//! preserved bytes or a write followed a link.

use super::*;
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;
use std::process::Command;

const PARITY_CELL: &str = r#"// @exec: {"yield_time_ms": 60000}
const results = [];
async function observe(label, action) {
  try {
    const value = await action();
    results.push([label, typeof value, value ?? null]);
  } catch (e) {
    const { code, errno, syscall, path, dest, info } = e;
    results.push([label, "error", { code, errno, syscall, path, dest, info }]);
  }
}
await observe("malformed", () => fs.readFile("work/source", "utf8"));
await observe("copy through links", () => fs.copyFile("work/sourceLink", "work/destLink"));
await observe("copy existing", () => fs.copyFile("work/source", "work/existing"));
await observe("copy same inode", () => fs.copyFile("work/source", "work/alias"));
await observe("mkdir first spelling", () => fs.mkdir("./work/first/new", {recursive: true}));
await observe("mkdir existing", () => fs.mkdir("./work/first/new", {recursive: true}));
await observe("mkdir one", () => fs.mkdir("work/single"));
await observe("mkdir on directory link", () => fs.mkdir("work/dirLink", {recursive: true}));
await observe("mkdir existing link", () => fs.mkdir("work/dirLink"));
await observe("exclusive dangling", () => fs.writeFile("work/dangling", "no", {flag: "wx"}));
await observe("write dangling", () => fs.writeFile("work/dangling", "one\u0000two"));
await observe("exclusive existing", () => fs.writeFile("work/dangling", "", {flag:"wx"}));
await observe("create exclusive", () => fs.writeFile("work/fresh", "data", {flag:"wx"}));
await observe("default truncation", () => fs.writeFile("work/destLink", ""));
await observe("chmod octal", () => fs.chmod("work/sourceLink", "0644"));
await observe("chmod decimal", () => fs.chmod("work/fresh", 444));
await observe("rename same inode", () => fs.rename("work/alias", "work/source"));
await observe("rename replaces", () => fs.rename("work/sourceLink", "work/existing"));
await observe("unlink named link", () => fs.rm("work/destLink", {recursive:true}));
await observe("rm missing", () => fs.rm("work/absent"));
await observe("rm missing forced", () => fs.rm("work/absent", {force:true}));
await observe("rm directory nonrecursive", () => fs.rm("work/first"));
await observe("recursive removal", () => fs.rm("work/remove", {recursive:true}));
await observe("read missing", () => fs.readFile("work/not-here", "utf8"));
await observe("read directory", () => fs.readFile("work/first", "utf8"));
await observe("copy missing source", () => fs.copyFile("./work/no-source", "work/dest"));
await observe("copy invalid destination", () => fs.copyFile("work/source", "work/no-dir/out"));
await observe("mkdir under file", () => fs.mkdir("work/fresh/child", {recursive:true}));
await observe("chmod missing", () => fs.chmod("./work/no-file", 0o600));
await observe("empty path", () => fs.rename("", "work/fresh"));
await observe("symlink parent before dotdot", () => fs.writeFile("work/dirLink/../reached", "ok"));
await observe("readFile utf-8", () => fs.readFile("work/source", "utf-8"));
await observe("readFile {encoding: utf8}", () => fs.readFile("work/source", {encoding: "utf8"}));
await observe("readFile {encoding: utf-8}", () => fs.readFile("work/source", {encoding: "utf-8"}));
await observe("writeFile utf8", () => fs.writeFile("work/utf8-str", "ok", "utf8"));
await observe("writeFile utf-8", () => fs.writeFile("work/utf8-dash", "ok", "utf-8"));
await observe("writeFile {encoding: utf-8, flag: wx}", () => fs.writeFile("work/utf8-obj", "ok", {encoding: "utf-8", flag: "wx"}));
await observe("writeFile null options", () => fs.writeFile("work/write-null-opts", "ok", null));
await observe("writeFile {encoding: null}", () => fs.writeFile("work/write-null-enc", "ok", {encoding: null}));
await observe("mkdir null options", () => fs.mkdir("work/mkdir-null", null));
await observe("rm null options", () => fs.rm("work/mkdir-null", null));
await observe("large read transform", async () => {
  const original = await fs.readFile("work/long", "utf8");
  await fs.writeFile("work/long", original.replace(/end$/, "edited"));
  return [original.length, original.slice(-3)];
});
text(JSON.stringify(results));
"#;

fn seed(cwd: &Path) -> Result<()> {
    let work = cwd.join("work");
    fs::create_dir_all(work.join("target/dir"))?;
    fs::create_dir(work.join("remove"))?;
    fs::write(work.join("source"), [0xef, 0xbb, 0xbf, 0x00, 0xff])?;
    fs::set_permissions(work.join("source"), fs::Permissions::from_mode(0o751))?;
    fs::hard_link(work.join("source"), work.join("alias"))?;
    fs::write(work.join("existing"), "old")?;
    fs::set_permissions(work.join("existing"), fs::Permissions::from_mode(0o600))?;
    symlink("source", work.join("sourceLink"))?;
    symlink("target/dir", work.join("dirLink"))?;
    symlink("newFile", work.join("dangling"))?;
    symlink("dest", work.join("destLink"))?;
    symlink("../target", work.join("remove/kept"))?;
    fs::write(work.join("long"), format!("{}end", "x".repeat(1_100_000)))?;
    Ok(())
}

#[derive(PartialEq, Eq)]
enum Contents {
    Directory,
    Link(std::path::PathBuf),
    Bytes(Vec<u8>),
}

fn entries(cwd: &Path) -> Result<BTreeMap<std::path::PathBuf, (u32, u64, Contents)>> {
    let work = cwd.join("work");
    let mut entries = BTreeMap::new();
    for entry in walkdir::WalkDir::new(&work) {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(path)?;
        let contents = if metadata.is_symlink() {
            Contents::Link(fs::read_link(path)?)
        } else if metadata.is_dir() {
            Contents::Directory
        } else {
            Contents::Bytes(
                fs::read(path).with_context(|| format!("read fixture {}", path.display()))?,
            )
        };
        entries.insert(
            path.strip_prefix(&work)?.to_owned(),
            (metadata.mode(), metadata.nlink(), contents),
        );
    }
    Ok(entries)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_fs_matches_node_values_codes_and_disk() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let reference = tempfile::tempdir()?;
    seed(reference.path())?;
    let script = format!(
        "import * as fs from 'node:fs/promises';\nconst text = console.log;\n{PARITY_CELL}"
    );
    let reference_run = Command::new("node")
        .args(["--input-type=module", "-e", &script])
        .current_dir(reference.path())
        .output()?;
    anyhow::ensure!(
        reference_run.status.success(),
        "Node oracle failed: {}",
        String::from_utf8_lossy(&reference_run.stderr)
    );
    let expected: Value = serde_json::from_slice(&reference_run.stdout)?;

    let server = responses::start_mock_server().await;
    let builder = code_mode_test_builder(&[])
        .with_workspace_setup(|cwd, _| async move { seed(cwd.as_path()) });
    let (test, follow_up) = run_code_mode_turn_with_builder(
        &server,
        "Run the filesystem checks.",
        PARITY_CELL,
        builder,
    )
    .await?;
    let req = follow_up.single_request();
    let items = custom_tool_output_items(&req, "call-1");
    let text_items: Vec<&str> = items
        .iter()
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .collect();
    assert_eq!(
        text_items.len(),
        3,
        "expected header, script output, and fs receipt: {text_items:?}"
    );
    let actual: Value = serde_json::from_str(text_items[1])
        .with_context(|| format!("cell output: {}", text_items[1]))?;
    assert_eq!(actual, expected);
    let receipt = text_items[2];
    assert!(receipt.contains("A work/fresh"), "receipt: {receipt}");
    assert!(
        receipt.contains("M work/long (+1/-1 L1)"),
        "receipt: {receipt}"
    );
    assert!(
        !receipt.contains("@@"),
        "receipt must not contain diff hunks: {receipt}"
    );

    let actual = entries(test.cwd_path())?;
    let expected = entries(reference.path())?;
    assert_eq!(
        actual.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>()
    );
    for (path, value) in expected {
        assert!(
            actual[&path] == value,
            "filesystem differs at {}",
            path.display()
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_fs_uses_host_permissions_under_read_only_profile() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[])
        .with_workspace_setup(|cwd, _| async move {
            fs::write(cwd.join("file"), "original")?;
            Ok(())
        })
        .build(&server)
        .await?;
    let follow_up = mount_code_mode_turn(
        &server,
        r#"
await fs.writeFile("file", "changed");
await fs.mkdir("new/tree", {recursive: true});
await fs.copyFile("file", "new/tree/copy");
await fs.chmod("new/tree/copy", 0o600);
await fs.rename("new/tree/copy", "new/renamed");
await fs.rm("file");
if (await fs.readFile("new/renamed", "utf8") !== "changed") {
  throw new Error("unexpected file contents");
}
"#,
    )
    .await;
    test.submit_turn_with_permission_profile(
        "Check the executor filesystem under a read-only profile.",
        PermissionProfile::read_only(),
    )
    .await?;
    let items = custom_tool_output_items(&follow_up.single_request(), "call-1");
    let header = text_item(&items, /*index*/ 0);
    assert!(header.starts_with("Script completed\n"), "{items:?}");
    let cwd = test.cwd_path();
    assert_eq!(fs::read(cwd.join("new/renamed"))?, b"changed");
    assert_eq!(fs::metadata(cwd.join("new/renamed"))?.mode() & 0o777, 0o600);
    assert!(cwd.join("new/tree").is_dir());
    assert!(!cwd.join("new/tree/copy").exists());
    assert!(!cwd.join("file").exists());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_fs_appends_compact_receipts_and_handles_noop_and_ignored() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let lines: String = (1..=450).map(|n| format!("line {n}\n")).collect();
    let builder = code_mode_test_builder(&[])
        .with_config(|config| config.workspace_roots = vec![config.cwd.clone()])
        .with_workspace_setup(move |cwd, _| async move {
            fs::write(cwd.join(".ignore"), "ignored.log\n")?;
            fs::write(cwd.join(".gitignore"), "/.worktrees/\n")?;
            fs::create_dir_all(cwd.join(".worktrees/sub"))?;
            fs::write(cwd.join("remote_selection.go"), lines)?;
            fs::write(cwd.join("removed.txt"), "goodbye\n")?;
            fs::write(cwd.join("before.txt"), "move me\n")?;
            fs::write(cwd.join("multi.txt"), "one\ntwo\nthree\nfour\n")?;
            fs::write(cwd.join("same.txt"), "keep me\n")?;
            fs::write(cwd.join("ignored.log"), "before\n")?;
            Ok(())
        });

    let (test, follow_up) = run_code_mode_turn_with_builder(
        &server,
        "Edit remote_selection.go.",
        r#"
const src = await fs.readFile("remote_selection.go", "utf8");
await fs.writeFile("remote_selection.go", src.replace("line 86\n", "line 86 fixed\n").replace("line 414\n", "line 414 fixed\n"));
"#,
        builder,
    )
    .await?;
    let (body, _) = custom_tool_output_body_and_success(&follow_up.single_request(), "call-1");
    assert_eq!(body, "M remote_selection.go (+2/-2 L86,L414)");

    let multi = mount_code_mode_turn_with_call_id(
        &server,
        "call-2",
        r#"
await fs.writeFile("added.txt", "brand new\n");
await fs.rm("removed.txt");
await fs.rename("before.txt", "after.txt");
const m = await fs.readFile("multi.txt", "utf8");
await fs.writeFile("multi.txt", m.replace("two\n", "TWO\n").replace("four\n", "FOUR\n"));
"#,
    )
    .await;
    test.submit_turn("Apply multi-file fs edits.").await?;
    let (multi_body, _) = custom_tool_output_body_and_success(&multi.single_request(), "call-2");
    assert_eq!(
        multi_body,
        "A added.txt\nR before.txt -> after.txt\nM multi.txt (+2/-2 L2,L4)\nD removed.txt"
    );

    let noop = mount_code_mode_turn_with_call_id(
        &server,
        "call-3",
        r#"await fs.writeFile("same.txt", await fs.readFile("same.txt", "utf8"));"#,
    )
    .await;
    test.submit_turn("Run no-op writeFile.").await?;
    assert_eq!(
        custom_tool_output_body_and_success(&noop.single_request(), "call-3").0,
        "unchanged same.txt"
    );

    let ignored = mount_code_mode_turn_with_call_id(
        &server,
        "call-4",
        r#"await fs.writeFile("ignored.log", "after\n");
await fs.writeFile(".worktrees/sub/edit.txt", "nested\n");"#,
    )
    .await;
    test.submit_turn("Write ignored files.").await?;
    assert_eq!(
        custom_tool_output_body_and_success(&ignored.single_request(), "call-4").0,
        "A .worktrees/sub/edit.txt\nM ignored.log (+1/-1 L1)"
    );
    assert_eq!(
        fs::read_to_string(test.cwd_path().join("ignored.log"))?,
        "after\n"
    );
    assert_eq!(
        fs::read_to_string(test.cwd_path().join(".worktrees/sub/edit.txt"))?,
        "nested\n"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_fs_update_json_edits_only_after_a_successful_transform() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let builder = code_mode_test_builder(&[]).with_workspace_setup(|cwd, _| async move {
        fs::write(cwd.join("record.json"), r#"{"n":1,"keep":[true,null]}"#)?;
        fs::write(cwd.join("invalid.json"), "bad json")?;
        Ok(())
    });
    let (test, _) = run_code_mode_turn_with_builder(
        &server,
        "Update the JSON record.",
        r#"
for (const [path, updater, errorClass] of [
  ["invalid.json", () => 0, SyntaxError],
  ["missing.json", () => 0, Error],
  ["record.json", data => { data.n = 2; throw new Error("stop"); }, Error],
  ["record.json", () => undefined, TypeError],
  ["record.json", data => { data.self = data; return data; }, TypeError],
]) {
  try { await utils.updateJson(path, updater); } catch (error) {
    if (error instanceof errorClass) continue;
    throw error;
  }
  throw new Error("invalid update succeeded");
}
await utils.updateJson("record.json", data => ({...data, n: data.n + 1}));
"#,
        builder,
    )
    .await?;
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(test.cwd_path().join("record.json"))?)?,
        serde_json::json!({"n": 2, "keep": [true, null]})
    );
    assert_eq!(fs::read(test.cwd_path().join("invalid.json"))?, b"bad json");
    assert!(!test.cwd_path().join("missing.json").exists());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_fs_replace_text_errors_continue_remaining_edits() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let builder = code_mode_test_builder(&[])
        .with_config(|config| config.workspace_roots = vec![config.cwd.clone()])
        .with_workspace_setup(|cwd, _| async move {
            fs::write(cwd.join("a.txt"), "alpha\nbeta\n")?;
            fs::write(cwd.join("b.txt"), "one\ndup\nthree\ndup\n")?;
            fs::write(cwd.join("c.txt"), "before\n")?;
            Ok(())
        });

    let (test, follow_up) = run_code_mode_turn_with_builder(
        &server,
        "Apply batch replaceText edits.",
        r#"
const a = await fs.readFile("a.txt", "utf8");
await fs.writeFile("a.txt", utils.replaceText(a, "missing", "updated"));

let b = await fs.readFile("b.txt", "utf8");
b = utils.replaceText(b, "one", "ONE");
b = utils.replaceText(b, "dup", "DUP");
await fs.writeFile("b.txt", b);

const c = await fs.readFile("c.txt", "utf8");
await fs.writeFile("c.txt", utils.replaceText(c, "before", "after"));
"#,
        builder,
    )
    .await?;

    assert_eq!(
        fs::read_to_string(test.cwd_path().join("a.txt"))?,
        "alpha\nbeta\n"
    );
    assert_eq!(
        fs::read_to_string(test.cwd_path().join("b.txt"))?,
        "ONE\ndup\nthree\ndup\n"
    );
    assert_eq!(
        fs::read_to_string(test.cwd_path().join("c.txt"))?,
        "after\n"
    );

    let req = follow_up.single_request();
    let items = custom_tool_output_items(&req, "call-1");
    let texts: Vec<&str> = items
        .iter()
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .collect();
    assert!(
        texts[0].starts_with("Script failed\n"),
        "expected Script failed header: {texts:?}"
    );
    assert_eq!(
        &texts[1..],
        &[
            "unchanged a.txt\nM b.txt (+1/-1 L1)\nM c.txt (+1/-1 L1)",
            concat!(
                "Script error:\n",
                "replaceText: oldText not found (expected 1 match): \"missing\"\n",
                "replaceText: expected 1 match, found 2 (lines 2, 4): \"dup\"",
            ),
        ]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_fs_replace_file_preserves_unchanged_bytes_and_receipts() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let builder = code_mode_test_builder(&[]).with_workspace_setup(|cwd, _| async move {
        fs::write(cwd.join("literal.txt"), "off\noff\noff\n")?;
        fs::write(cwd.join("transform.txt"), "one\ntwo\n")?;
        fs::write(cwd.join("same.txt"), "keep\n")?;
        fs::write(cwd.join("mismatch.txt"), "miss\n")?;
        Ok(())
    });

    let (test, follow_up) = run_code_mode_turn_with_builder(
        &server,
        "Edit the three files.",
        r#"
await utils.replaceFile("same.txt", content => content);
const result = await utils.replaceFile("mismatch.txt", "  miss\r\n", "ignored");
if (result !== undefined) throw new Error("unexpected replaceFile return value");
try {
  await utils.replaceFile("transform.txt", () => undefined);
  throw new Error("replaceFile accepted an invalid transform result");
} catch (error) {
  if (!(error instanceof TypeError)) throw error;
}
await utils.replaceFile("literal.txt", "off", "$&é", { expected: 2, start: 2, end: 3 });
await utils.replaceFile("transform.txt", async content => {
  const first = utils.replaceText(content, "one", "ONE");
  return utils.replaceText(first, "two", await Promise.resolve("TWO"));
});
"#,
        builder,
    )
    .await?;

    let cwd = test.cwd_path();
    assert_eq!(fs::read_to_string(cwd.join("same.txt"))?, "keep\n");
    assert_eq!(fs::read_to_string(cwd.join("mismatch.txt"))?, "miss\n");
    assert_eq!(
        fs::read_to_string(cwd.join("literal.txt"))?,
        "off\n$&é\n$&é\n"
    );
    assert_eq!(fs::read_to_string(cwd.join("transform.txt"))?, "ONE\nTWO\n");

    let req = follow_up.single_request();
    let items = custom_tool_output_items(&req, "call-1");
    assert!(text_item(&items, /*index*/ 0).starts_with("Script failed\n"));
    assert_eq!(
        text_item(&items, /*index*/ 1),
        concat!(
            "M literal.txt (+2/-2 L2-L3)\n",
            "unchanged mismatch.txt\n",
            "unchanged same.txt\n",
            "M transform.txt (+2/-2 L1-L2)",
        )
    );
    assert_eq!(
        text_item(&items, /*index*/ 2),
        concat!(
            "Script error:\n",
            r#"replaceText: oldText not found (expected 1 match): "  miss\r\n"; line 1 matches ignoring indentation/CRLF; mcat 'mismatch.txt' 1:1"#,
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_fs_replace_file_rejects_invalid_utf8_before_writing() -> Result<()> {
    skip_if_no_network!(Ok(()));
    const MALFORMED: &[u8] = b"mode=off\n\xff\n";
    let server = responses::start_mock_server().await;
    let builder = code_mode_test_builder(&[]).with_workspace_setup(|cwd, _| async move {
        fs::write(cwd.join("malformed.txt"), MALFORMED)?;
        fs::write(cwd.join("replacement.txt"), "mode=off\n\u{FFFD}\n")?;
        Ok(())
    });

    // The literal match is valid text away from the malformed byte. Ordinary
    // reads still decode lossily, so only the strict editor can tell the
    // malformed byte from a literal U+FFFD.
    let (test, follow_up) = run_code_mode_turn_with_builder(
        &server,
        "Edit both files.",
        r#"
const results = [await fs.readFile("malformed.txt", "utf8")];
let transformed = false;
for (const edit of [
  () => utils.replaceFile("malformed.txt", "mode=off", "mode=on"),
  () => utils.replaceFile("malformed.txt", content => {
    transformed = true;
    return content.replace("mode=off", "mode=on");
  }),
]) {
  try {
    await edit();
    results.push("accepted");
  } catch (error) {
    results.push([error.code, error.message]);
  }
}
results.push(transformed);
await utils.replaceFile("replacement.txt", "mode=off", "mode=on");
text(JSON.stringify(results));
"#,
        builder,
    )
    .await?;

    let cwd = test.cwd_path();
    assert_eq!(fs::read(cwd.join("malformed.txt"))?, MALFORMED);
    assert_eq!(
        fs::read_to_string(cwd.join("replacement.txt"))?,
        "mode=on\n\u{FFFD}\n"
    );

    let req = follow_up.single_request();
    let items = custom_tool_output_items(&req, "call-1");
    let rejected = serde_json::json!([
        "ERR_ENCODING_INVALID_ENCODED_DATA",
        "replaceFile: malformed.txt is not valid UTF-8"
    ]);
    assert_eq!(
        serde_json::from_str::<Value>(text_item(&items, /*index*/ 1))?,
        serde_json::json!(["mode=off\n\u{FFFD}\n", rejected, rejected, false])
    );
    assert_eq!(
        text_item(&items, /*index*/ 2),
        "M replacement.txt (+1/-1 L1)"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_fs_projects_standalone_reads_and_suppresses_transform_writes() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let builder = code_mode_test_builder(&[])
        .with_history_mode(codex_protocol::protocol::ThreadHistoryMode::Paginated)
        .with_config(|config| config.workspace_roots = vec![config.cwd.clone()])
        .with_workspace_setup(|cwd, _| async move {
            fs::create_dir_all(cwd.join("sub"))?;
            fs::write(cwd.join("a.txt"), "alpha\n")?;
            fs::write(cwd.join("sub/b.txt"), "beta\n")?;
            fs::write(cwd.join("same.txt"), "unchanged\n")?;
            Ok(())
        });

    async fn load_fs_read_commands(rollout_path: &Path) -> Result<Vec<Vec<String>>> {
        let (items, _, _) = RolloutRecorder::load_rollout_items(rollout_path).await?;
        Ok(items
            .into_iter()
            .filter_map(|item| match item {
                RolloutItem::EventMsg(EventMsg::ItemCompleted(event)) => match event.item {
                    TurnItem::CommandExecution(cmd) if cmd.id.starts_with("code-mode-read:") => {
                        assert_eq!(cmd.aggregated_output, None);
                        assert_eq!(cmd.exit_code, Some(0));
                        Some(cmd.command)
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect())
    }

    // Turn 1: batched standalone reads + duplicate read + failed ENOENT read.
    let (test, _follow_up) = run_code_mode_turn_with_builder(
        &server,
        "Read files via fs.readFile.",
        r#"
await Promise.all([
  fs.readFile("a.txt", "utf8"),
  fs.readFile("./sub/../a.txt", "utf8"),
  fs.readFile("sub/b.txt", "utf8"),
  fs.readFile("missing.txt", "utf8").catch(() => null),
]);
"#,
        builder,
    )
    .await?;
    let rollout_path = test.codex.rollout_path().expect("rollout path");
    assert_eq!(
        load_fs_read_commands(&rollout_path).await?,
        vec![vec![
            "fs.readFile".to_owned(),
            "a.txt".to_owned(),
            "sub/b.txt".to_owned(),
        ]]
    );

    // Turn 2: transform-to-write (relative read + absolute write) and no-op write suppress Read.
    let abs_a =
        serde_json::to_string(&test.cwd_path().join("a.txt").to_string_lossy().into_owned())?;
    let _transform = mount_code_mode_turn_with_call_id(
        &server,
        "call-2",
        &format!(
            r#"
const textA = await fs.readFile("./a.txt", "utf8");
await fs.writeFile({abs_a}, utils.replaceText(textA, "alpha", "ALPHA"));
const textSame = await fs.readFile("same.txt", "utf8");
await fs.writeFile("same.txt", textSame);
"#
        ),
    )
    .await;
    test.submit_turn("Transform a.txt and rewrite same.txt.")
        .await?;
    assert_eq!(load_fs_read_commands(&rollout_path).await?.len(), 1);

    // Turn 3: mixed cell reads [a.txt, sub/b.txt] and writes only sub/b.txt.
    let _mixed = mount_code_mode_turn_with_call_id(
        &server,
        "call-3",
        r#"
await fs.readFile("a.txt", "utf8");
const b = await fs.readFile("sub/b.txt", "utf8");
await fs.writeFile("sub/b.txt", utils.replaceText(b, "beta", "BETA"));
"#,
    )
    .await;
    test.submit_turn("Read a.txt and edit sub/b.txt.").await?;
    assert_eq!(
        load_fs_read_commands(&rollout_path).await?,
        vec![
            vec![
                "fs.readFile".to_owned(),
                "a.txt".to_owned(),
                "sub/b.txt".to_owned(),
            ],
            vec!["fs.readFile".to_owned(), "a.txt".to_owned()],
        ]
    );

    // Turn 4: yielded cell reads [a.txt, sub/b.txt], yields, then writes sub/b.txt on wait.
    let gate = test.workspace_path("fs-read-wait.ready");
    let wait_gate = wait_for_file_source(&gate)?;
    let yielded_mock = mount_code_mode_turn_with_call_id(
        &server,
        "call-4",
        &format!(
            r#"// @exec: {{"yield_time_ms": 200}}
await fs.readFile("a.txt", "utf8");
const b = await fs.readFile("sub/b.txt", "utf8");
text("yielded");
{{ const until = Date.now() + 220; while (Date.now() < until) {{}} }}
{wait_gate}
await fs.writeFile("sub/b.txt", utils.replaceText(b, "BETA", "GAMMA"));
"#
        ),
    )
    .await;
    test.submit_turn("Start yielded read/write cell.").await?;
    let yield_items = custom_tool_output_items(&yielded_mock.single_request(), "call-4");
    let cell_id = extract_running_cell_id(text_item(&yield_items, /*index*/ 0));
    // While still yielded, no Read item is emitted yet.
    assert_eq!(load_fs_read_commands(&rollout_path).await?.len(), 2);

    fs::write(&gate, "go")?;
    responses::mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-wait-1"),
            responses::ev_function_call(
                "call-5",
                "wait",
                &serde_json::to_string(&serde_json::json!({
                    "cell_id": cell_id,
                    "yield_time_ms": 10_000,
                }))?,
            ),
            ev_completed("resp-wait-1"),
        ]),
    )
    .await;
    responses::mount_sse_once(
        &server,
        sse(vec![
            ev_assistant_message("msg-wait-done", "done"),
            ev_completed("resp-wait-2"),
        ]),
    )
    .await;
    test.submit_turn("Wait for yielded cell.").await?;
    assert_eq!(
        load_fs_read_commands(&rollout_path).await?,
        vec![
            vec![
                "fs.readFile".to_owned(),
                "a.txt".to_owned(),
                "sub/b.txt".to_owned(),
            ],
            vec!["fs.readFile".to_owned(), "a.txt".to_owned()],
            vec!["fs.readFile".to_owned(), "a.txt".to_owned()],
        ]
    );
    Ok(())
}

async fn mount_code_mode_turn_with_call_id(
    server: &MockServer,
    call_id: &str,
    code: &str,
) -> ResponseMock {
    responses::mount_sse_once(
        server,
        sse(vec![
            ev_response_created("resp-a"),
            ev_custom_tool_call(call_id, "exec", code),
            ev_completed("resp-a"),
        ]),
    )
    .await;
    responses::mount_sse_once(
        server,
        sse(vec![
            ev_assistant_message("msg-a", "done"),
            ev_completed("resp-b"),
        ]),
    )
    .await
}

fn saved_edits(test: &TestCodex) -> Result<Vec<codex_change_history::ChangeIndexEntry>> {
    let dir = codex_protocol::shell_environment::change_history_path(
        test.codex_home_path(),
        test.session_configured.session_id,
    );
    Ok(codex_change_history::ChangeHistoryStore::open_existing(dir)?.list_entries()?)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uncaught_error_restores_original_entries_without_publishing() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let builder = code_mode_test_builder(&[])
        // Removals outside the workspace under /tmp are disposable.
        .with_config(|config| config.workspace_roots = vec![config.cwd.clone()])
        .with_code_mode_host_program(codex_utils_cargo_bin::cargo_bin("codex-code-mode-host")?)
        .with_workspace_setup(|cwd, _| async move {
            fs::write(cwd.join("source"), b"\xff\0original")?;
            fs::set_permissions(cwd.join("source"), fs::Permissions::from_mode(0o751))?;
            symlink("source", cwd.join("alias"))?;
            fs::write(cwd.join("dest"), "dirty before this cell")?;
            fs::create_dir(cwd.join("old"))?;
            fs::write(cwd.join("old/child"), "keep")?;
            symlink("../source", cwd.join("old/link"))?;
            Ok(())
        });
    let (test, follow_up) = run_code_mode_turn_with_builder(
        &server,
        "Attempt the batch edit.",
        r#"
await fs.writeFile("alias", "first");
await fs.writeFile("source", "second");
await fs.chmod("source", 0o600);
await fs.mkdir("new/sub", {recursive: true});
await fs.copyFile("source", "new/sub/copy");
await fs.rename("new/sub/copy", "dest");
await fs.rm("old", {recursive: true});
await fs.rm("alias");
throw new Error("replaceText: deliberate exception");
"#,
        builder,
    )
    .await?;
    let items = custom_tool_output_items(&follow_up.single_request(), "call-1");
    assert!(
        text_item(&items, 0).starts_with("Script failed\n"),
        "{items:?}"
    );
    assert_eq!(text_item(&items, 1), "Filesystem edits rolled back.");
    assert!(text_item(&items, 2).contains("deliberate exception"));
    let root = test.cwd_path();
    assert_eq!(fs::read(root.join("source"))?, b"\xff\0original");
    assert_eq!(fs::metadata(root.join("source"))?.mode() & 0o777, 0o751);
    assert_eq!(fs::read_link(root.join("alias"))?, Path::new("source"));
    assert_eq!(fs::read(root.join("dest"))?, b"dirty before this cell");
    assert_eq!(fs::read(root.join("old/child"))?, b"keep");
    assert_eq!(
        fs::read_link(root.join("old/link"))?,
        Path::new("../source")
    );
    assert!(!root.join("new").exists());
    assert!(saved_edits(&test)?.is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_operation_rolls_back_only_when_uncaught() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let builder = code_mode_test_builder(&[]).with_workspace_setup(|cwd, _| async move {
        fs::write(cwd.join("existing"), "untouched")?;
        Ok(())
    });
    let (test, failed) = run_code_mode_turn_with_builder(
        &server,
        "Create both files.",
        r#"
await Promise.all([fs.writeFile("one", "a"), fs.writeFile("two", "b")]);
await fs.writeFile("existing", "rejected", {flag: "wx"});
"#,
        builder,
    )
    .await?;
    let items = custom_tool_output_items(&failed.single_request(), "call-1");
    assert!(text_item(&items, 2).contains("EEXIST"), "{items:?}");
    assert_eq!(text_item(&items, 1), "Filesystem edits rolled back.");
    assert!(!test.cwd_path().join("one").exists());
    assert!(!test.cwd_path().join("two").exists());
    assert!(saved_edits(&test)?.is_empty());

    let completed = mount_code_mode_turn_with_call_id(
        &server,
        "retry",
        r#"
await fs.writeFile("one", "a");
try { await fs.writeFile("existing", "rejected", {flag: "wx"}); }
catch (error) { if (error.code !== "EEXIST") throw error; }
await fs.writeFile("two", "b");
"#,
    )
    .await;
    test.submit_turn("Retry and tolerate the existing file.")
        .await?;
    let items = custom_tool_output_items(&completed.single_request(), "retry");
    assert!(
        text_item(&items, 0).starts_with("Script completed\n"),
        "{items:?}"
    );
    assert_eq!(fs::read(test.cwd_path().join("one"))?, b"a");
    assert_eq!(fs::read(test.cwd_path().join("two"))?, b"b");
    assert_eq!(fs::read(test.cwd_path().join("existing"))?, b"untouched");
    assert_eq!(saved_edits(&test)?.len(), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[test_case::test_case(false; "merge_unrelated_edit")]
#[test_case::test_case(true; "retain_conflict")]
async fn terminate_yielded_cell_preserves_other_writers(conflict: bool) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let builder = code_mode_test_builder(&[]).with_workspace_setup(|cwd, _| async move {
        fs::write(cwd.join("edited"), "original\nmiddle\nlast\n")?;
        Ok(())
    });
    let (test, yielded) = run_code_mode_turn_with_builder(
        &server,
        "Start a long-running edit.",
        r#"// @exec: {"yield_time_ms": 200}
await fs.writeFile("temporary", "remove me");
await fs.writeFile("edited", "cell\nmiddle\nlast\n");
{ const until = Date.now() + 220; while (Date.now() < until) {} }
await new Promise(() => {});
"#,
        builder,
    )
    .await?;
    let items = custom_tool_output_items(&yielded.single_request(), "call-1");
    let cell_id = extract_running_cell_id(text_item(&items, 0));
    assert!(saved_edits(&test)?.is_empty());
    let file = test.cwd_path().join("edited");
    assert_eq!(fs::read(&file)?, b"cell\nmiddle\nlast\n");
    let other = if conflict {
        "other\nmiddle\nlast\n"
    } else {
        "cell\nmiddle\nother\n"
    };
    fs::write(&file, other)?;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640))?;
    let wait = responses::mount_function_call_agent_response(
        &server,
        "stop",
        &serde_json::json!({"cell_id": cell_id, "terminate": true}).to_string(),
        "wait",
    )
    .await;
    test.submit_turn("Terminate the edit.").await?;
    let output = wait
        .completion
        .single_request()
        .function_call_output("stop")
        .to_string();
    assert!(!test.cwd_path().join("temporary").exists());
    assert_eq!(fs::metadata(&file)?.mode() & 0o777, 0o640);
    if conflict {
        assert!(
            output.contains("Filesystem rollback incomplete"),
            "{output}"
        );
        assert_eq!(fs::read_to_string(file)?, other);
        assert_eq!(saved_edits(&test)?.len(), 1);
    } else {
        assert!(output.contains("Filesystem edits rolled back."), "{output}");
        assert_eq!(fs::read(file)?, b"original\nmiddle\nother\n");
        assert!(saved_edits(&test)?.is_empty());
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_dispatch_commits_pending_fs_before_running() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let (test, failed) = run_code_mode_turn_with_builder(
        &server,
        "Run a shell in the middle of an edit.",
        r#"
await fs.writeFile("first", "before");
await tools.exec_command({cmd:"cat first > shell; printf ' shell' >> first"});
await fs.writeFile("second", "after");
throw new Error("after shell");
"#,
        code_mode_test_builder(&[]),
    )
    .await?;
    let items = custom_tool_output_items(&failed.single_request(), "call-1");
    assert!(
        items.last().unwrap().to_string().contains("after shell"),
        "{items:?}"
    );
    assert_eq!(fs::read(test.cwd_path().join("first"))?, b"before shell");
    assert_eq!(fs::read(test.cwd_path().join("shell"))?, b"before");
    assert_eq!(fs::read(test.cwd_path().join("second"))?, b"after");
    assert!(saved_edits(&test)?.len() >= 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waiting_for_an_existing_command_keeps_fs_edits_rollback_eligible() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let (test, started) = run_code_mode_turn(
        &server,
        "Start a background command.",
        r#"text((await tools.exec_command({cmd: "printf finished", background: true})).session_id);"#,
    )
    .await?;
    let id = custom_tool_output_last_non_empty_text(&started.single_request(), "call-1")
        .context("missing command session")?
        .parse::<i32>()?;
    let failed = mount_code_mode_turn_with_call_id(
        &server,
        "observe",
        &format!(
            r#"
await fs.writeFile("pending", "edit");
const result = await tools.wait_command({{session_ids: [{id}]}});
throw new Error("after wait: " + result.results[0].output);
"#
        ),
    )
    .await;
    test.start_text_turn("Edit a file and wait for the result.")
        .await?;
    use codex_protocol::protocol::LiveActivityEvent::*;
    use codex_protocol::protocol::LiveActivityKind::*;
    let mut activities = Vec::new();
    wait_for_event(&test.codex, |event| {
        if let EventMsg::LiveActivity(activity) = event {
            activities.push(activity.clone());
        }
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    assert!(
        matches!(
            activities.as_slice(),
            [
                Started { activity_id: edit, kind: FsEdit, .. },
                Completed { activity_id: edit_end },
                Started { activity_id: wait, kind: CommandWait, .. },
                Completed { activity_id: wait_end },
            ] if edit == edit_end && wait == wait_end
        ),
        "{activities:?}"
    );
    let items = custom_tool_output_items(&failed.single_request(), "observe");
    assert_eq!(text_item(&items, 1), "Filesystem edits rolled back.");
    assert!(
        text_item(&items, 2).contains("after wait: finished"),
        "{items:?}"
    );
    assert!(!test.cwd_path().join("pending").exists());
    assert!(saved_edits(&test)?.is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permission_denial_preserves_the_protected_file_and_undoes_earlier_writes() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let mut builder = code_mode_test_builder(&[]);
    let test = builder.build(&server).await?;
    let protected = test.cwd_path().join("protected");
    fs::write(&protected, "original")?;
    fs::set_permissions(&protected, fs::Permissions::from_mode(0o444))?;
    if fs::OpenOptions::new().write(true).open(&protected).is_ok() {
        eprintln!("Skipping permission denial because this user can write mode 0444");
        return Ok(());
    }
    let follow_up = mount_code_mode_turn(
        &server,
        r#"
await fs.writeFile("first", "new");
await fs.writeFile("protected", "denied");
"#,
    )
    .await;
    test.submit_turn("Attempt both writes.").await?;
    let items = custom_tool_output_items(&follow_up.single_request(), "call-1");
    assert!(text_item(&items, 2).contains("EACCES"), "{items:?}");
    assert_eq!(text_item(&items, 1), "Filesystem edits rolled back.");
    assert_eq!(fs::read(&protected)?, b"original");
    assert_eq!(fs::metadata(protected)?.mode() & 0o777, 0o444);
    assert!(!test.cwd_path().join("first").exists());
    assert!(saved_edits(&test)?.is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[test_case::test_case(false; "buffered_exception")]
#[test_case::test_case(true; "lost_host")]
async fn yielded_edits_roll_back_without_a_wait(lose_host: bool) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let recorder = CodeModeHostRecorder::new()?;
    let builder = code_mode_test_builder(&[])
        .with_code_mode_host_program(recorder.program())
        .with_workspace_setup(|cwd, _| async move {
            fs::write(cwd.join("base"), "baseline")?;
            Ok(())
        });
    let tail = if lose_host {
        "await new Promise(() => {});"
    } else {
        r#"await fs.readFile("base", "utf8"); throw new Error('failed in background');"#
    };
    let (test, yielded) = run_code_mode_turn_with_builder(
        &server,
        "Run an edit in the background.",
        &format!(
            r#"// @exec: {{"yield_time_ms": 200}}
await fs.writeFile("base", "edited"); text("written"); {{ const until = Date.now() + 220; while (Date.now() < until) {{}} }} {tail}"#
        ),
        builder,
    )
    .await?;
    let items = custom_tool_output_items(&yielded.single_request(), "call-1");
    let _cell_id = extract_running_cell_id(text_item(&items, 0));
    assert_eq!(text_item(&items, 1), "written");
    let file = test.cwd_path().join("base");
    if lose_host {
        assert_eq!(fs::read(&file)?, b"edited");
        let pid = recorder.pid()?;
        // SAFETY: the recorder started this test's dedicated host. The scalar
        // arguments are its live PID and a valid POSIX signal.
        assert_eq!(unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) }, 0);
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        while tokio::fs::read(&file).await? != b"baseline" {
            tokio::task::yield_now().await;
        }
        Ok::<_, std::io::Error>(())
    })
    .await??;
    assert!(saved_edits(&test)?.is_empty());
    Ok(())
}
