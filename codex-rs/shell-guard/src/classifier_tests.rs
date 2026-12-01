use crate::classifier::{gpg, remote, sudo};
use pretty_assertions::assert_eq;

fn s(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

#[test]
fn git_remote_write_classification() {
    let cases: &[(&[&str], bool)] = &[
        (&["git", "push"], true),
        (
            &["/usr/bin/git", "-C", "/tmp", "push", "origin", "main"],
            true,
        ),
        (&["git", "status"], false),
        (&["git", "commit", "-m", "push"], false),
        (&["git", "stash", "push"], false),
        (&["git", "push", "--dry-run"], false),
        (&["git", "push", "-n"], false),
        (&["git", "push", "--dry-run", "--no-dry-run"], true),
        (&["git", "push", "-n", "--no-dry-ru"], true),
        (&["git", "push", "--help"], false),
        (&["git", "push", "-h"], false),
        (&["git", "push", "-o", "h"], true),
        (&["git", "push", "--repo", "-n"], true),
        (&["git", "send-email", "0001.patch"], true),
        (&["git", "send-email", "--dry-run", "0001.patch"], false),
        (
            &["git", "subtree", "push", "--prefix=foo", "origin", "main"],
            true,
        ),
        (&["git", "svn", "dcommit"], true),
        (&["git", "svn", "rebase"], false),
        (&["git", "p4", "submit"], true),
        (&["git", "lfs", "push", "origin", "main"], true),
        (
            &["git", "submodule", "foreach", "--recursive", "git push"],
            true,
        ),
        (&["git", "submodule", "foreach", "git status"], false),
        (&["git", "rebase", "-x", "git push", "HEAD~1"], true),
        (&["git", "bisect", "run", "git", "push"], true),
        (&["git", "custom-cmd"], true),
    ];
    for (args, expected) in cases {
        assert_eq!(remote::writes(&s(args), None), *expected, "{args:?}");
    }
}

#[test]
fn git_alias_resolution_and_depth_limit() {
    let lookup = |globals: &[String], name: &str| -> Option<String> {
        Some(
            match name {
                "p" => "push --force-with-lease",
                "st" => "status -sb",
                "shpush" => "!git commit -m ok && git push",
                "shsafe" => "!git status && echo ok",
                "loop" => "loop",
                "ctx" if globals.iter().any(|g| g == "/repo") => "push",
                "ctx" => "status",
                _ => return None,
            }
            .to_owned(),
        )
    };
    let cases: &[(&[&str], bool)] = &[
        (&["git", "p"], true),
        (&["git", "p", "--dry-run"], false),
        (&["git", "st"], false),
        (&["git", "shpush"], true),
        (&["git", "shsafe"], false),
        (&["git", "loop"], true),
        (&["git", "-C", "/repo", "ctx"], true),
        (&["git", "ctx"], false),
        (&["git", "unknown-ext"], true),
    ];
    for (args, expected) in cases {
        assert_eq!(
            remote::writes(&s(args), Some(&lookup)),
            *expected,
            "{args:?}"
        );
    }
}

#[test]
fn gh_hg_svn_jj_classification() {
    let cases: &[(&[&str], bool)] = &[
        (&["gh", "pr", "view", "123"], false),
        (&["gh", "pr", "create"], true),
        (&["gh", "repo", "clone", "a/b"], false),
        (&["gh", "label", "clone", "a/b"], true),
        (&["gh", "repo", "deploy-key", "list"], false),
        (&["gh", "repo", "deploy-key", "add", "key.pub"], true),
        (&["gh", "api", "repos/a/b"], false),
        (&["gh", "api", "-X", "POST", "repos/a/b/issues"], true),
        (&["gh", "api", "-f", "title=hi", "repos/a/b/issues"], true),
        (
            &["gh", "api", "graphql", "-f", "query={ viewer { login } }"],
            false,
        ),
        (
            &["gh", "api", "graphql", "-f", "query=mutation { close }"],
            true,
        ),
        (
            &["gh", "api", "graphql", "-F", "query=@query.graphql"],
            true,
        ),
        (&["hg", "push"], true),
        (&["hg", "pus"], true),
        (&["hg", "custom-alias"], true),
        (&["hg", "pull"], false),
        (&["hg", "status"], false),
        (&["hg", "push", "--help"], false),
        (&["svn", "commit", "-m", "x"], true),
        (&["svn", "ci"], true),
        (&["svn", "custom-cmd"], true),
        (&["svn", "status"], false),
        (&["svn", "copy", "a", "b"], false),
        (&["svn", "copy", "a", "https://example.com/svn/b"], true),
        (&["svn", "mkdir", "^/tags/v1"], true),
        (&["jj", "git", "push"], true),
        (&["jj", "git", "push", "--dry-run"], false),
        (&["jj", "git", "fetch"], false),
        (&["jj", "git", "unknown"], true),
        (&["jj", "gerrit", "upload"], true),
        (&["jj", "status"], false),
        (&["jj", "my-alias"], true),
    ];
    for (args, expected) in cases {
        assert_eq!(remote::writes(&s(args), None), *expected, "{args:?}");
    }
}

#[test]
fn sudo_policy_classification() {
    let cases: &[(&[&str], bool, Option<bool>)] = &[
        (&["id"], true, Some(true)),
        (&["-u", "root", "id"], true, None),
        (&["FOO=1", "id"], true, None),
        (&["-n", "id"], false, None),
        (&["-l"], false, None),
        (&["-k"], false, None),
        (&["-h"], false, None),
        (&["--help"], false, None),
        (&["--version"], false, None),
        (&[], false, None),
        (&["-A", "id"], true, Some(false)),
        (&["-S", "id"], true, Some(false)),
        (&["--no", "id"], false, None),
        (&["--login", "id"], true, Some(true)),
    ];
    for (args, approval, interactive) in cases {
        let owned = s(args);
        assert_eq!(sudo::command_approval(&owned), *approval, "{args:?}");
        if let Some(exp) = interactive {
            assert_eq!(sudo::interactive(&owned), *exp, "{args:?}");
        }
    }
    assert!(sudo::valid_password("secret-123"));
    assert!(!sudo::valid_password("bad\nline"));
    assert!(!sudo::valid_password("bad\rline"));
}

#[test]
fn gpg_option_table_and_argument_parsing() {
    let table = "pinentry-mode:0:2:set pinentry mode\n\
status-fd:0:1:write status to fd\n\
command-fd:0:1:read commands from fd\n\
passphrase:0:2:use passphrase\n\
armor:97:0:create ascii armored output\n\
detach-sign:98:0:make a detached signature\n\
local-user:117:2:use user id\n";
    let options = gpg::parse_option_table(table).expect("valid option table");

    let parsed = gpg::parse_arguments(
        &s(&["--status-fd=2", "-ab", "-u", "alice", "file.txt"]),
        &options,
    );
    assert!(parsed.interactive);
    assert_eq!(parsed.status_fd, Some(2));
    assert_eq!(parsed.forward, ["-ab", "-u", "alice", "file.txt"]);

    assert!(
        !gpg::parse_arguments(&s(&["--pinentry-mode", "cancel", "--sign"]), &options).interactive
    );
    assert!(!gpg::parse_arguments(&s(&["--unknown-flag", "--sign"]), &options).interactive);

    assert!(gpg::valid_passphrase("good-passphrase"));
    assert!(!gpg::valid_passphrase("bad\0nul"));
    assert!(!gpg::valid_passphrase("bad\nline"));
}
