//! Git shell evidence admission uses only ignore files in the admitted workspace.
//! Retained rules let a Git comparison distinguish a newly visible path from
//! a created file without reading excluded contents at either endpoint.
use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use ignore::gitignore::Gitignore;
use ignore::gitignore::GitignoreBuilder;

type RuleLines = [Vec<String>; 2];
type Matchers = [Gitignore; 2];

pub struct EvidenceExclusions {
    roots: Vec<PathBuf>,
    lines: BTreeMap<PathBuf, RuleLines>,
    matchers: BTreeMap<PathBuf, Matchers>,
    frozen: bool,
}

impl EvidenceExclusions {
    pub fn new(roots: Vec<PathBuf>) -> Self {
        Self {
            roots,
            lines: BTreeMap::new(),
            matchers: BTreeMap::new(),
            frozen: false,
        }
    }

    pub fn from_rules(
        roots: Vec<PathBuf>,
        lines: BTreeMap<PathBuf, RuleLines>,
    ) -> io::Result<Self> {
        let matchers = lines
            .iter()
            .map(|(directory, rules)| Ok((directory.clone(), compile(directory, rules)?)))
            .collect::<io::Result<_>>()?;
        Ok(Self {
            roots,
            lines,
            matchers,
            frozen: true,
        })
    }

    pub fn rules(&self) -> &BTreeMap<PathBuf, RuleLines> {
        &self.lines
    }

    pub fn ignored(&mut self, path: &Path, is_dir: bool) -> io::Result<bool> {
        self.ignored_with(path, is_dir, |_| true)
    }

    pub fn ignored_with(
        &mut self,
        path: &Path,
        is_dir: bool,
        readable: impl Fn(&Path) -> bool,
    ) -> io::Result<bool> {
        let Some(root) = self
            .roots
            .iter()
            .filter(|root| path.starts_with(root))
            .min_by_key(|root| root.components().count())
        else {
            return Ok(false);
        };
        let mut parent = root.clone();
        let mut ancestors = Vec::new();
        for component in path.strip_prefix(root).map_err(io::Error::other)?.iter() {
            if !self.frozen && !self.matchers.contains_key(&parent) {
                let mut lines: RuleLines = Default::default();
                for (name, slot) in [".ignore", ".gitignore"].into_iter().zip(&mut lines) {
                    let rule_path = parent.join(name);
                    if !readable(&rule_path) {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "cannot verify workspace ignore rules",
                        ));
                    }
                    let rule_path = match std::fs::symlink_metadata(&rule_path) {
                        Ok(meta) if meta.is_file() => rule_path,
                        Ok(meta) if meta.is_symlink() => {
                            let target = std::fs::canonicalize(rule_path)?;
                            if !target.starts_with(root) || !readable(&target) {
                                return Err(io::Error::new(
                                    io::ErrorKind::PermissionDenied,
                                    "workspace ignore rules resolve outside readable workspace",
                                ));
                            }
                            if !std::fs::metadata(&target)?.is_file() {
                                return Err(io::Error::other("ignore rules are not a file"));
                            }
                            target
                        }
                        Ok(meta) if meta.is_dir() => continue,
                        Ok(_) => return Err(io::Error::other("ignore rules are not a file")),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                        Err(e) => return Err(e),
                    };
                    let source = std::fs::read_to_string(rule_path)?;
                    slot.extend(source.lines().map(str::to_owned));
                }
                self.matchers
                    .insert(parent.clone(), compile(&parent, &lines)?);
                if lines.iter().any(|class| !class.is_empty()) {
                    self.lines.insert(parent.clone(), lines);
                }
            }
            ancestors.push(parent.clone());
            parent.push(component);
            let directory = parent != path || is_dir;
            let decision = (0..2).find_map(|class| {
                ancestors
                    .iter()
                    .rev()
                    .filter_map(|dir| self.matchers.get(dir))
                    .find_map(|rules| {
                        let matched = rules[class].matched(&parent, directory);
                        (!matched.is_none()).then(|| matched.is_ignore())
                    })
            });
            if decision == Some(true) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn compile(directory: &Path, lines: &RuleLines) -> io::Result<Matchers> {
    let mut matchers = [Gitignore::empty(), Gitignore::empty()];
    for (rules, matcher) in lines.iter().zip(&mut matchers) {
        let mut builder = GitignoreBuilder::new(directory);
        for line in rules {
            builder.add_line(None, line).map_err(io::Error::other)?;
        }
        *matcher = builder.build().map_err(io::Error::other)?;
    }
    Ok(matchers)
}
