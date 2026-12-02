use super::in_list;
use crate::classifier::wrapper::DYNAMIC;
use apollo_parser::Parser;
use apollo_parser::cst::Definition;
use std::ops::RangeInclusive;

const LOCAL: &str = "alias auth browse completion config help search status version";
const READS: &str = "\
    check checkout checks clone co diff download field-list get item-list list logs ls search \
    set-default status trusted-root verify verify-asset view watch";
const API_VALUES: &str = "\
    -X --method -f --raw-field -F --field --input -H --header -q --jq -t --template -p --preview \
    --hostname --cache";
const API_SWITCHES: &str = "\
    -i --include --slurp --paginate --silent --verbose --allow-escape-sequences -h --help";
const LISTEN_VALUES: &str =
    "--resource --event --subscription --count --timeout -q --jq -t --template";
const PORTS_VALUES: &str = "-c --codespace -R --repo --repo-owner -q --jq --json -t --template";
const COMMAND_VALUES: &str = "-R --repo -q --jq -t --template --json --hostname";

pub(crate) const MAX_QUERY_BYTES: usize = 64 * 1024;

pub(crate) enum Action<'a> {
    Read,
    File(FileQuery<'a>),
    Guarded,
}

pub(crate) struct FileQuery<'a> {
    pub path: &'a str,
    pub option: RangeInclusive<usize>,
    pub kind: FileKind,
}

#[derive(Clone, Copy)]
pub(crate) enum FileKind {
    Field,
    Input,
}

impl FileKind {
    pub(crate) fn is_read_only(self, bytes: &[u8]) -> bool {
        match self {
            Self::Field => std::str::from_utf8(bytes).is_ok_and(is_query),
            // Reject duplicate query keys and unmodeled envelope fields, such as extensions.
            Self::Input => {
                serde_json::from_slice::<Input>(bytes).is_ok_and(|input| is_query(&input.query))
            }
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    query: String,
    #[serde(rename = "operationName")]
    _operation_name: Option<String>,
    #[serde(rename = "variables")]
    _variables: Option<serde_json::Map<String, serde_json::Value>>,
}

struct Flag<'a> {
    name: &'a str,
    value: Option<&'a str>,
    option: RangeInclusive<usize>,
}

pub(crate) fn classify(args: &[String]) -> Action<'_> {
    classify_known(args).unwrap_or(Action::Guarded)
}

fn classify_known(args: &[String]) -> Option<Action<'_>> {
    let mut words = Vec::new();
    let mut flags = Vec::new();
    let mut options = true;
    let mut entries = args.iter().enumerate();
    while let Some((index, arg)) = entries.next() {
        if options && arg == "--" {
            options = false;
        } else if options && arg.starts_with('-') && arg != "-" {
            let (name, attached) = if arg.starts_with("--") {
                arg.split_once('=')
                    .map_or((arg.as_str(), None), |(key, value)| (key, Some(value)))
            } else if arg.is_char_boundary(2) && arg.len() > 2 {
                let (key, rest) = arg.split_at(2);
                if takes_value(key) {
                    (key, Some(rest.strip_prefix('=').unwrap_or(rest)))
                } else if let Some(value) = rest.strip_prefix('=') {
                    (key, Some(value))
                } else {
                    // A short-option cluster is not a single flag.
                    (arg.as_str(), None)
                }
            } else {
                (arg.as_str(), None)
            };
            let (end, value) = match (attached, takes_value(name)) {
                (None, true) => {
                    let (i, next) = entries.next()?;
                    (i, Some(next.as_str()))
                }
                _ => (index, attached),
            };
            flags.push(Flag {
                name,
                value,
                option: index..=end,
            });
        } else {
            words.push(arg.as_str());
        }
    }

    // Check actual flags, not values or operands after '--'. The last help flag wins.
    let help = flags
        .iter()
        .rfind(|flag| matches!(flag.name, "-h" | "--help"))
        .is_some_and(|flag| {
            matches!(
                flag.value,
                None | Some("true" | "1" | "t" | "T" | "TRUE" | "True")
            )
        });
    if help
        && flags.iter().all(|flag| {
            takes_value(flag.name) || in_list(API_SWITCHES, flag.name) || flag.name == "--follow"
        })
    {
        return Some(Action::Read);
    }

    Some(match words.as_slice() {
        [] if args.is_empty() || matches!(args[0].as_str(), "--version") => Action::Read,
        ["api", endpoint] => api(endpoint, &flags).unwrap_or(Action::Guarded),
        ["api", ..] | [] => Action::Guarded,
        [top, ..] if in_list(LOCAL, top) => Action::Read,
        // The listener can establish an expiring subscription, but does not
        // modify the watched resource. The subscription subcommands stay guarded.
        ["event", "listen"] => read_if(known_flags(&flags, LISTEN_VALUES, "--follow -h --help")),
        ["codespace", "ports"] => read_if(known_flags(&flags, PORTS_VALUES, "-h --help")),
        ["extension" | "extensions" | "ext", verb, ..] => {
            read_if(matches!(*verb, "list" | "ls" | "search" | "browse"))
        }
        [top, second, rest @ ..] => {
            let verb = if matches!(
                *second,
                "deploy-key" | "autolink" | "gitignore" | "license" | "ports"
            ) {
                rest.first().copied().unwrap_or(second)
            } else {
                second
            };
            read_if(if verb == "clone" {
                matches!(*top, "repo" | "gist")
            } else {
                in_list(READS, verb)
            })
        }
        _ => Action::Guarded,
    })
}

fn read_if(read: bool) -> Action<'static> {
    if read { Action::Read } else { Action::Guarded }
}

fn takes_value(name: &str) -> bool {
    [COMMAND_VALUES, API_VALUES, LISTEN_VALUES, PORTS_VALUES]
        .iter()
        .any(|opts| in_list(opts, name))
}

fn known_flags(flags: &[Flag<'_>], values: &str, switches: &str) -> bool {
    flags
        .iter()
        .all(|flag| in_list(values, flag.name) || in_list(switches, flag.name))
}

fn api<'a>(endpoint: &str, flags: &[Flag<'a>]) -> Option<Action<'a>> {
    // Unlike the exact "graphql" selector, "/graphql" is routed as a REST path.
    if endpoint.is_empty()
        || endpoint == "/graphql"
        || endpoint.contains(DYNAMIC)
        || !known_flags(flags, API_VALUES, API_SWITCHES)
    {
        return None;
    }

    let method = flags
        .iter()
        .rfind(|flag| matches!(flag.name, "-X" | "--method"))
        .and_then(|flag| flag.value);
    let fields = flags.iter().filter(|flag| {
        matches!(
            flag.name,
            "-f" | "--raw-field" | "-F" | "--field" | "--input"
        )
    });
    if endpoint != "graphql" {
        return Some(read_if(match method {
            Some(method) => {
                method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD")
            }
            None => fields.count() == 0,
        }));
    }
    if method.is_some_and(|method| {
        !method.eq_ignore_ascii_case("GET") && !method.eq_ignore_ascii_case("POST")
    }) {
        return None;
    }

    let mut query = None;
    let mut fields = fields.peekable();
    if fields.peek().is_some_and(|flag| flag.name == "--input") {
        let flag = fields.next()?;
        // --input puts any additional fields in the URL, outside the checked JSON envelope.
        if fields.next().is_some() {
            return None;
        }
        return file_query(flag, FileKind::Input, flag.value?);
    }

    for flag in fields {
        if flag.name == "--input" {
            return None;
        }
        let field = flag.value?;
        let (key, value) = field.split_once('=')?;
        let typed = matches!(flag.name, "-F" | "--field");
        let root = key.split(['[', ']']).next()?;
        if root.is_empty()
            || !root
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return None;
        }
        if root != "query" {
            if field.contains(DYNAMIC) || (typed && value.starts_with('@')) {
                return None;
            }
            continue;
        }
        if key != root || query.is_some() {
            return None;
        }
        query = if typed && let Some(path) = value.strip_prefix('@') {
            file_query(flag, FileKind::Field, path)
        } else {
            // A typed inline document may be interpolated again by gh.
            ((!typed || !has_placeholders(value)) && is_query(value)).then_some(Action::Read)
        };
        if query.is_none() {
            return None;
        }
    }
    query
}

fn has_placeholders(value: &str) -> bool {
    ["{owner}", "{repo}", "{branch}"]
        .into_iter()
        .any(|name| value.contains(name))
        || [":owner", ":repo", ":branch"].into_iter().any(|name| {
            value.match_indices(name).any(|(start, name)| {
                value
                    .as_bytes()
                    .get(start + name.len())
                    .is_none_or(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_')
            })
        })
}

fn file_query<'a>(flag: &Flag<'a>, kind: FileKind, path: &'a str) -> Option<Action<'a>> {
    (!path.is_empty() && path != "-" && !path.contains(DYNAMIC)).then(|| {
        Action::File(FileQuery {
            path,
            option: flag.option.clone(),
            kind,
        })
    })
}

fn is_query(document: &str) -> bool {
    if document.len() > MAX_QUERY_BYTES || document.contains(DYNAMIC) {
        return false;
    }
    let tree = Parser::new(document).parse();
    if tree.errors().next().is_some() {
        return false;
    }
    let mut query = false;
    for definition in tree.document().definitions() {
        match definition {
            Definition::OperationDefinition(operation)
                if operation
                    .operation_type()
                    .is_none_or(|kind| kind.query_token().is_some()) =>
            {
                query = true;
            }
            Definition::FragmentDefinition(_) => {}
            _ => return false,
        }
    }
    query
}
