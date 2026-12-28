//! Per-command skill-use reporting for local agent shells.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use codex_skills_extension::SkillsThreadState;

pub(crate) struct SkillReadReceipt {
    file: tempfile::NamedTempFile,
    #[expect(dead_code, reason = "kept alive to preserve temp dir until drop")]
    dir: tempfile::TempDir,
    skills: Arc<SkillsThreadState>,
}

impl SkillReadReceipt {
    pub(crate) fn prepare(
        session_tmp: &Path,
        skills: Arc<SkillsThreadState>,
        #[cfg_attr(not(unix), expect(unused_variables))] helper: &Path,
    ) -> std::io::Result<Self> {
        let dir = tempfile::tempdir_in(session_tmp.canonicalize()?)?;
        let file = tempfile::NamedTempFile::new_in(dir.path())?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(helper, dir.path().join("skills-mgr"))?;
        Ok(Self { file, dir, skills })
    }

    pub(crate) fn path(&self) -> &Path {
        self.file.path()
    }

    pub(crate) fn record(&self) {
        let mut bytes = Vec::new();
        if self
            .file
            .as_file()
            .take(64 * 1024)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return;
        }
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
            let Some(line) = line.strip_suffix(b"\n") else {
                break;
            };
            if let Ok(name) = std::str::from_utf8(line)
                && !name.is_empty()
                && name.len() <= 256
                && !name.starts_with('-')
                && !name.contains(|ch: char| ch.is_control() || ch == '/')
            {
                self.skills.record_skill_use(name);
            }
        }
    }
}
