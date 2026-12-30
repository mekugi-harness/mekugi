use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use codex_exec_server::LOCAL_ENVIRONMENT_ID;
use codex_extension_api::ExtensionData;
use codex_protocol::protocol::TurnEnvironmentSelection;
use codex_utils_absolute_path::AbsolutePathBuf;
use skills_mgr::Error;
use skills_mgr::SkillsManager;
use tokio::sync::OnceCell;

type TrustAuthorityFuture = Pin<Box<dyn Future<Output = ManagedSkillsAuthority> + Send>>;

/// Read-only authority for managed `skills-mgr` discovery at a local directory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagedSkillsAuthority {
    /// Destination is explicitly trusted: evaluate process-free and command predicates.
    Trusted,
    /// Destination is not trusted, but the session already uses managed discovery:
    /// allow process-free inventory without executing external commands.
    InventoryOnly,
    /// Neither startup nor destination is trusted: keep stock discovery and deny commands.
    Disabled,
}

/// Evaluates read-only local project trust for managed `skills-mgr` discovery across `cd(path)`.
#[derive(Clone)]
pub struct ManagedSkillsTrust {
    evaluator: Arc<dyn Fn(AbsolutePathBuf) -> TrustAuthorityFuture + Send + Sync>,
}

impl ManagedSkillsTrust {
    pub fn new(
        evaluator: impl Fn(AbsolutePathBuf) -> TrustAuthorityFuture + Send + Sync + 'static,
    ) -> Self {
        Self {
            evaluator: Arc::new(evaluator),
        }
    }

    pub async fn authority(&self, cwd: AbsolutePathBuf) -> ManagedSkillsAuthority {
        (self.evaluator)(cwd).await
    }
}

pub(crate) struct ManagedHostCatalog;

// Listing evaluates process-free predicates at the destination, but an
// external command there has no inherited execution grant.
struct InventoryOnly;

impl skills_mgr::QueryAuthority for InventoryOnly {
    fn check_read(&self, _path: &Path) -> std::io::Result<()> {
        Ok(())
    }

    fn execute(
        &self,
        _cwd: &Path,
        _executable: &Path,
        _args: &[String],
        _capture: bool,
    ) -> std::io::Result<(i32, Vec<u8>)> {
        // skills-mgr treats 1 as false; higher statuses abort the entire catalog.
        Ok((1, Vec::new()))
    }
}

const BASE_SKILL_GUIDANCE: &str = "\
Skill descriptions in the available catalog own applicability. Use enabled
skills for the operations their descriptions match or the user invokes them
for. Instructions remain usable without any skills. Explicit reviews retain
their requested operation and scope. The skill inventory lists each skill's
references, so a reference whose name matches the current operation needs no
routing from the skill body: read it in the same shell call as the body. Follow
selected methods. If a required tool/method is unavailable, stop only dependent
work; reuse substitution or install approval, or ask. Missing automatic skills
alone do not block routine work.";

/// The optional local inventory shared by accepted sources and host catalog rendering.
pub struct ManagedSkills {
    project: AbsolutePathBuf,
    trust: Option<Arc<ManagedSkillsTrust>>,
    authority: OnceCell<ManagedSkillsAuthority>,
    reader: OnceCell<Result<(Arc<SkillsManager>, bool), String>>,
    catalog: OnceCell<Result<String, String>>,
}

impl ManagedSkills {
    /// Adapt Codex-owned base instructions to the host catalog selected for this step.
    pub fn apply_base_guidance(step: &ExtensionData, instructions: &mut String) {
        const HEADING: &str = "\n# Using skills\n\n";
        if step.get::<ManagedHostCatalog>().is_none() {
            return;
        }
        if let Some(start) = instructions.find(HEADING) {
            let start = start + HEADING.len();
            let body = &instructions[start..];
            let end = body.find("\n# ").unwrap_or(body.len());
            let body_len = body[..end].trim_end().len();
            instructions.replace_range(start..start + body_len, BASE_SKILL_GUIDANCE);
        }
    }

    pub fn for_turn(
        turn: &ExtensionData,
        environment: &TurnEnvironmentSelection,
    ) -> Option<Arc<Self>> {
        if environment.environment_id != LOCAL_ENVIRONMENT_ID {
            return None;
        }
        #[allow(deprecated)]
        let project = environment.cwd.to_abs_path().ok()?;
        if let Some(current) = turn.get::<Self>()
            && current.project == project
        {
            return Some(current);
        }
        let skills = Arc::new(Self {
            project,
            trust: turn.get::<ManagedSkillsTrust>(),
            authority: OnceCell::new(),
            reader: OnceCell::new(),
            catalog: OnceCell::new(),
        });
        turn.insert_arc(Arc::clone(&skills));
        Some(skills)
    }

    #[tracing::instrument(skip_all)]
    async fn authority(&self) -> ManagedSkillsAuthority {
        *self
            .authority
            .get_or_init(|| async {
                match &self.trust {
                    Some(trust) => trust.authority(self.project.clone()).await,
                    None => ManagedSkillsAuthority::Disabled,
                }
            })
            .await
    }

    #[tracing::instrument(skip_all)]
    async fn reader(&self) -> Result<&(Arc<SkillsManager>, bool), String> {
        let authority = self.authority().await;
        self.reader
            .get_or_init(|| async move {
                let project = self.project.to_path_buf();
                let inventory_only = authority != ManagedSkillsAuthority::Trusted;
                tokio::task::spawn_blocking(move || {
                    let manager = SkillsManager::for_project(project)?.with_strict_discovery();
                    let manager = if inventory_only {
                        manager.with_authority(Arc::new(InventoryOnly))
                    } else {
                        manager
                    };
                    let enabled = manager.is_enabled()?;
                    Ok((Arc::new(manager), enabled))
                })
                .await
                .map_err(|error| format!("skills-mgr is_enabled: {error}"))?
                .map_err(|error: Error| format!("skills-mgr is_enabled: {error}"))
            })
            .await
            .as_ref()
            .map_err(Clone::clone)
    }

    pub async fn is_enabled(&self) -> Result<bool, String> {
        Ok(self.reader().await?.1)
    }

    async fn lookup(&self, target: &str) -> Result<skills_mgr::Result<Vec<u8>>, String> {
        let manager = Arc::clone(&self.reader().await?.0);
        let target = target.to_owned();
        tokio::task::spawn_blocking(move || manager.get(&target))
            .await
            .map_err(|error| format!("skills-mgr get: {error}"))
    }

    pub async fn get(&self, target: &str) -> Result<Option<Vec<u8>>, String> {
        match self.lookup(target).await? {
            Ok(bytes) => Ok(Some(bytes)),
            Err(Error::NotFound(_)) => Ok(None),
            Err(error) => Err(format!("skills-mgr get: {error}")),
        }
    }

    /// A typed native selection may name an unmanaged or explicitly disabled
    /// skill. An unreadable manager candidate is not evidence of either.
    pub async fn resolves_selection(&self, name: &str) -> Result<bool, String> {
        if !self.is_enabled().await? {
            return Ok(false);
        }
        match self.lookup(name).await? {
            Ok(_) => Ok(true),
            Err(Error::NotFound(_) | Error::NotEnabled(_)) => Ok(false),
            Err(error) => Err(format!("skills-mgr get: {error}")),
        }
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn catalog(&self, allow_inventory_only: bool) -> Result<Option<&str>, String> {
        let authority = self.authority().await;
        if authority == ManagedSkillsAuthority::Disabled && !allow_inventory_only {
            return Ok(None);
        }
        let (manager, enabled) = self.reader().await?;
        if !enabled {
            return Ok(None);
        }
        self.catalog
            .get_or_init(|| async {
                let manager = Arc::clone(manager);
                tokio::task::spawn_blocking(move || {
                    let xml = manager.list_xml(&[])?;
                    Ok::<_, Error>(format!(
                        "\n## Host skills (replaces any previous host catalog)\n{xml}Use `skills-mgr get NAME` to read a skill, or `skills-mgr get NAME/FILE` for a reference. Expand grouped reference paths first. Append `start:end` for an inclusive, 1-based line range.\nUse `skills-mgr run NAME/SCRIPT [args...]` to run a skill script.\n"
                    ))
                })
                    .await
                    .map_err(|error| format!("skills-mgr list: {error}"))?
                    .map_err(|error| format!("skills-mgr list: {error}"))
            })
            .await
            .as_ref()
            .map(|catalog| Some(catalog.as_str()))
            .map_err(Clone::clone)
    }
}
