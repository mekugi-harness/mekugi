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
    let (body, _) = custom_tool_output_body_and_success(&follow_up.single_request(), "call-1");
    let actual: Value =
        serde_json::from_str(&body).with_context(|| format!("cell output: {body}"))?;
    assert_eq!(actual, expected);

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
async fn agent_fs_respects_read_only_permissions() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[])
        .with_workspace_setup(|cwd, _| async move {
            fs::write(cwd.join("file"), "unchanged")?;
            Ok(())
        })
        .build(&server)
        .await?;
    let follow_up = mount_code_mode_turn(
        &server,
        r#"
const results = [];
const ops = [
  () => fs.writeFile("file", "lost"),
  () => fs.mkdir("new/tree", {recursive: true}),
  () => fs.rm("file", {force: true}),
];
for (const op of ops) {
  try { await op(); results.push("allowed"); }
  catch (error) { results.push(error.code); }
}
text(JSON.stringify([results, await fs.readFile("file", "utf8")]));
"#,
    )
    .await;
    test.submit_turn_with_permission_profile(
        "Check read-only access.",
        PermissionProfile::read_only(),
    )
    .await?;
    let (body, _) = custom_tool_output_body_and_success(&follow_up.single_request(), "call-1");
    let actual: (Vec<String>, String) =
        serde_json::from_str(&body).with_context(|| format!("cell output: {body}"))?;
    assert_eq!(actual.1, "unchanged");
    assert!(
        actual.0.len() == 3
            && actual
                .0
                .iter()
                .all(|code| matches!(code.as_str(), "EACCES" | "EROFS" | "EPERM")),
        "write decisions: {:?}",
        actual.0
    );
    assert_eq!(fs::read(test.cwd_path().join("file"))?, b"unchanged");
    assert!(!test.cwd_path().join("new").exists());
    Ok(())
}
