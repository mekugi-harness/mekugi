use anyhow::Result;
use codex_utils_cargo_bin::cargo_bin;
use std::process::Command;
use tempfile::TempDir;

#[test]
fn mekugi_app_server_rejects_patch_cli_invocations() -> Result<()> {
    let root = TempDir::new()?;
    let home = root.path().join("codex");
    let app_server = cargo_bin("mekugi-app-server")?;
    let patch = "*** Begin Patch\n*** Add File: unexpected.txt\n+patch\n*** End Patch\n";
    let check_rejected = |mut command: Command| -> Result<()> {
        let output = command
            .env("CODEX_HOME", &home)
            .current_dir(root.path())
            .arg(patch)
            .output()?;
        assert!(
            !output.status.success(),
            "removed patch CLI unexpectedly succeeded"
        );
        assert!(!root.path().join("unexpected.txt").exists());
        Ok(())
    };

    let mut command = Command::new(&app_server);
    command.arg("--codex-run-as-apply-patch");
    check_rejected(command)?;
    #[cfg(unix)]
    for name in ["apply_patch", "applypatch"] {
        let alias = root.path().join(name);
        std::os::unix::fs::symlink(&app_server, &alias)?;
        check_rejected(Command::new(alias))?;
    }
    Ok(())
}
