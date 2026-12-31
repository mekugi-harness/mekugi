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
    root: PathBuf,
    lines: BTreeMap<PathBuf, RuleLines>,
    matchers: BTreeMap<PathBuf, Matchers>,
    frozen: bool,
}

impl EvidenceExclusions {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            lines: BTreeMap::new(),
            matchers: BTreeMap::new(),
            frozen: false,
        }
    }

    pub fn from_rules(root: PathBuf, lines: BTreeMap<PathBuf, RuleLines>) -> io::Result<Self> {
        let matchers = lines
            .iter()
            .map(|(directory, rules)| Ok((directory.clone(), compile(directory, rules)?)))
            .collect::<io::Result<_>>()?;
        Ok(Self {
            root,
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
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return Ok(false);
        };
        let mut parent = self.root.clone();
        for component in relative {
            let rules = self.children(&parent, &readable, |_| true)?;
            parent.push(component);
            if rules.ignored(&parent, parent != path || is_dir) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The walk has admitted this directory and loaded its ancestors.
    /// Only its immediate children need testing against these rules.
    pub(crate) fn children(
        &mut self,
        directory: &Path,
        readable: &impl Fn(&Path) -> bool,
        may_exist: impl Fn(&str) -> bool,
    ) -> io::Result<ChildRules<'_>> {
        if !self.frozen {
            self.load(directory, readable, may_exist)?;
        }
        let active = directory
            .ancestors()
            .filter_map(|dir| self.matchers.get(dir))
            .collect();
        Ok(ChildRules(active))
    }

    fn load(
        &mut self,
        parent: &Path,
        readable: &impl Fn(&Path) -> bool,
        may_exist: impl Fn(&str) -> bool,
    ) -> io::Result<()> {
        let mut lines: RuleLines = Default::default();
        for (name, slot) in [".ignore", ".gitignore"].into_iter().zip(&mut lines) {
            let rule_path = parent.join(name);
            if !readable(&rule_path) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "cannot verify workspace ignore rules",
                ));
            }
            if !may_exist(name) {
                continue;
            }
            let rule_path = match std::fs::symlink_metadata(&rule_path) {
                Ok(meta) if meta.is_file() => rule_path,
                Ok(meta) if meta.is_symlink() => {
                    let target = std::fs::canonicalize(rule_path)?;
                    if !target.starts_with(&self.root) || !readable(&target) {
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
        if lines.iter().any(|class| !class.is_empty()) {
            self.matchers
                .insert(parent.to_owned(), compile(parent, &lines)?);
            self.lines.insert(parent.to_owned(), lines);
        }
        Ok(())
    }
}

pub(crate) struct ChildRules<'a>(Vec<&'a Matchers>);

impl ChildRules<'_> {
    pub(crate) fn ignored(&self, path: &Path, is_dir: bool) -> bool {
        // .ignore precedes .gitignore; nearest directory wins within a class.
        (0..2).find_map(|class| {
            self.0.iter().find_map(|rules| {
                let matched = rules[class].matched(path, is_dir);
                (!matched.is_none()).then(|| matched.is_ignore())
            })
        }) == Some(true)
    }
}

fn compile(directory: &Path, lines: &RuleLines) -> io::Result<Matchers> {
    let mut matchers = [Gitignore::empty(), Gitignore::empty()];
    for (rules, matcher) in lines.iter().zip(&mut matchers) {
        if rules.is_empty() {
            continue;
        }
        let mut builder = GitignoreBuilder::new(directory);
        for line in rules {
            builder.add_line(None, line).map_err(io::Error::other)?;
        }
        *matcher = builder.build().map_err(io::Error::other)?;
    }
    Ok(matchers)
}
