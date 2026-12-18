//! Native task-file identity and closed schema. Resolving the declaration does
//! not open or parse any files. All consumers decode the same typed object.
use serde::Deserialize;
use serde::Deserializer;
use serde::de::MapAccess;
use serde::de::Visitor;
use serde::de::value::MapAccessDeserializer;
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::marker::PhantomData;
use std::path::Path;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct TaskLedger {
    directory: PathBuf,
    stem: String,
}

impl TaskLedger {
    pub fn resolve(
        environment: Option<&HashMap<String, String>>,
        cwd: &Path,
        session_id: &str,
    ) -> Option<Self> {
        let state = if let Some(environment) = environment {
            environment
                .get("XDG_STATE_HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    environment
                        .get("HOME")
                        .filter(|value| !value.is_empty())
                        .map(|home| Path::new(home).join(".local/state"))
                })
        } else {
            std::env::var_os("XDG_STATE_HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .or_else(|| std::env::home_dir().map(|home| home.join(".local/state")))
        }?;
        let directory = std::path::absolute(cwd.join(state).join("agent-work")).ok()?;
        directory.to_str()?;
        Some(Self {
            directory,
            stem: format!("codex-{session_id}"),
        })
    }

    pub fn base_path(&self) -> PathBuf {
        self.directory.join(format!("{}.json", self.stem))
    }

    /// Does this verified host endpoint belong to the declared session?
    pub fn owns_path(&self, path: &Path) -> bool {
        let Some(parent) = path.parent().filter(|_| self.number(path).is_some()) else {
            return false;
        };
        parent == self.directory
            || fs::canonicalize(&self.directory)
                .ok()
                .zip(fs::canonicalize(parent).ok())
                .is_some_and(|(declared, observed)| declared == observed)
    }

    fn number<'a>(&self, path: &'a Path) -> Option<&'a str> {
        let rest = path
            .file_name()?
            .to_str()?
            .strip_prefix(&self.stem)?
            .strip_suffix(".json")?;
        if rest.is_empty() {
            return Some(rest);
        }
        let number = rest.strip_prefix('-')?;
        (!number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit())).then_some(number)
    }

    /// Called only at voluntary Main completion, after the model was given
    /// this session's declaration. Invalid task data takes precedence over
    /// outstanding work, but I/O problems are errors, not model continuations.
    pub fn stop_reason(&self) -> io::Result<Option<String>> {
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        let mut paths = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if let Some(number) = self.number(&path) {
                let digits = number.trim_start_matches('0');
                paths.push((digits.len(), number.to_owned(), path));
            }
        }
        paths.sort_unstable_by(|a, b| {
            (a.0, a.1.trim_start_matches('0'), &a.1).cmp(&(b.0, b.1.trim_start_matches('0'), &b.1))
        });
        let mut pending = None;
        for (_, _, path) in paths {
            let bytes = match fs::symlink_metadata(&path).and_then(|meta| {
                if !meta.is_file() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "expected a regular task file",
                    ));
                }
                fs::read(&path)
            }) {
                Ok(bytes) => bytes,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => {
                    return Err(io::Error::new(
                        err.kind(),
                        format!("Cannot read {}: {err}", path.display()),
                    ));
                }
            };
            let task = match parse(&bytes) {
                Ok(task) => task,
                Err(err) => {
                    return Ok(Some(format!(
                        "Fix task file {} before stopping: {err}",
                        path.display()
                    )));
                }
            };
            if pending.is_none()
                && task.status.unfinished()
                && let Some(line) = task.lines.iter().find(|line| line.status.unfinished())
            {
                pending = Some(format!(
                    "Task file {}: continue unfinished work starting at line {}. If blocked or asked to stop, record why and mark the task blocked.",
                    path.display(),
                    line.id
                ));
            }
        }
        Ok(pending)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pending,
    Active,
    Blocked,
    Done,
}

impl Status {
    pub fn unfinished(self) -> bool {
        matches!(self, Self::Pending | Self::Active)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub title: String,
    pub cwd: PathBuf,
    pub status: Status,
    pub note: String,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub resume: Vec<String>,
    #[serde(deserialize_with = "deserialize_lines")]
    pub lines: Vec<Line>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    pub id: String,
    pub outcome: String,
    pub source: String,
    pub status: Status,
    #[serde(default, deserialize_with = "deserialize_evidence")]
    pub evidence: Option<String>,
}

// Serde normally also decodes a struct from a tuple. Enforce a JSON object
// without building an intermediate Value or duplicating field validation.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a task ledger JSON object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }
        de.deserialize_map(ObjectVisitor(PhantomData))
    }
}

fn deserialize_lines<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<Line>, D::Error> {
    Vec::<Object<Line>>::deserialize(de).map(|lines| lines.into_iter().map(|line| line.0).collect())
}

fn deserialize_evidence<'de, D: Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    String::deserialize(de).map(Some)
}

pub fn parse(bytes: &[u8]) -> Result<Task, String> {
    let Object(task) =
        serde_json::from_slice::<Object<Task>>(bytes).map_err(|err| err.to_string())?;
    if !task.cwd.is_absolute() {
        return Err("cwd must be an absolute path".into());
    }
    let mut active = false;
    for (index, line) in task.lines.iter().enumerate() {
        if line.id.trim().is_empty()
            || line.outcome.trim().is_empty()
            || line.source.trim().is_empty()
        {
            return Err(format!(
                "Line {} requires id, outcome and source",
                index + 1
            ));
        }
        if !line.status.unfinished()
            && line
                .evidence
                .as_deref()
                .is_none_or(|text| text.trim().is_empty())
        {
            return Err(format!("Line {} requires evidence", line.id));
        }
        if line.status == Status::Active && std::mem::replace(&mut active, true) {
            return Err("At most one line may be active".into());
        }
        if task.status == Status::Done && line.status.unfinished() {
            return Err(format!(
                "Task marked done but line {} is unfinished",
                line.id
            ));
        }
    }
    Ok(task)
}

#[cfg(test)]
#[path = "task_ledger_tests.rs"]
mod tests;
