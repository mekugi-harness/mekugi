use crate::protocol::{
    ARG1_GPG_COMMAND, ARG1_SHELL, ARG1_SKILL_READ, ARG1_SUDO_COMMAND, ARG1_VCS_COMMAND,
    ARG1_VCS_COMMAND_DEFAULT,
};
use crate::rewriter::{
    RewriteConfig, command_word_nodes, parse_bash, rewrite_script, rewrite_script_tree,
    static_word_value,
};
use pretty_assertions::assert_eq;
use std::path::Path;

fn cfg(force_rewrite_bare: bool) -> RewriteConfig<'static> {
    RewriteConfig {
        helper_exe: Path::new("/opt/mekugi-app-server"),
        socket_path: Some(Path::new("/tmp/codex-sg/s.sock")),
        skill_read_receipt: None,
        vcs_dir: Some(Path::new("/tmp/arg0/vcs-guard")),
        sudo_dir: Some(Path::new("/tmp/arg0/sudo-guard")),
        thread_id: "thr_1",
        item_id: "call_1",
        force_rewrite_bare,
    }
}

#[test]
fn leaves_bare_commands_untouched_for_path_shims() {
    let config = cfg(false);
    for cmd in [
        "git push origin main",
        "sudo id",
        "gpg --detach-sign a.txt",
        "timeout 10 git push",
        "echo /usr/bin/git push",
        "command -v /usr/bin/git",
    ] {
        assert_eq!(rewrite_script(cmd, &config), cmd);
    }
}

#[test]
fn skill_reads_are_instrumented_without_enabling_approval_shims() {
    let config = RewriteConfig {
        socket_path: None,
        skill_read_receipt: Some(Path::new("/tmp/skill-receipt")),
        ..cfg(false)
    };
    let rewritten = rewrite_script(
        "cat AGENTS.md; ./skills-mgr get one; command -p skills-mgr get two/ref; pwd",
        &config,
    );
    assert_eq!(rewritten.matches(ARG1_SKILL_READ).count(), 2);
    assert!(rewritten.contains("--skill-read-receipt '/tmp/skill-receipt'"));
    assert!(!rewritten.contains("--socket"));
    for command in [
        "exec -a alternate skills-mgr --version",
        "exec -l skills-mgr get one",
        "exec -la alternate skills-mgr get one",
        "exec -aalternate skills-mgr get one",
        "env --argv0=alternate skills-mgr get one",
    ] {
        assert!(rewrite_script(command, &config).contains(ARG1_SKILL_READ));
    }
    for command in [
        "skills-mgr get one",
        "skills-mgr run one/script",
        "mrun --head -- skills-mgr get one",
        "printf '%s' 'skills-mgr get one'",
        "/usr/bin/git fetch",
    ] {
        let tree = parse_bash(command).expect("parse Bash command");
        assert_eq!(rewrite_script_tree(command, &tree, &config), command);
    }
    for command in [
        "exec -c skills-mgr get one",
        "PATH=/opt/bin exec -cl skills-mgr get one",
        "exec -ca alternate skills-mgr get one",
    ] {
        assert_eq!(rewrite_script(command, &config), command);
    }
}

#[test]
fn rewrites_explicit_paths_and_path_bypass_wrappers() {
    let config = cfg(false);
    for script in [
        "sh",
        "sh task.sh -c ignored",
        "bash --rcfile config script.sh",
    ] {
        assert_eq!(rewrite_script(script, &config), script);
    }
    type Case<'a> = (&'a str, &'a [&'a str], Option<&'a str>, Option<&'a str>);
    let cases: &[Case<'_>] = &[
        (
            "/usr/bin/git push origin main",
            &[ARG1_VCS_COMMAND],
            None,
            Some("-- /usr/bin/git push origin main"),
        ),
        (
            "/usr/bin/sudo -u root id",
            &[ARG1_SUDO_COMMAND, "--sudo-dir"],
            None,
            Some("-- /usr/bin/sudo -u root id"),
        ),
        (
            "/usr/local/bin/gpg2 --sign",
            &[ARG1_GPG_COMMAND],
            None,
            Some("-- /usr/local/bin/gpg2 --sign"),
        ),
        (
            "env -i git push",
            &[ARG1_VCS_COMMAND],
            Some("env -i '/opt/mekugi-app-server'"),
            Some("-- git push"),
        ),
        (
            "command -p git push",
            &[ARG1_VCS_COMMAND_DEFAULT],
            None,
            Some("-- git push"),
        ),
        (
            "timeout 10 /usr/bin/git push",
            &[],
            Some("timeout 10 '/opt/mekugi-app-server'"),
            None,
        ),
        (
            "\"$tools/git\" push",
            &[ARG1_VCS_COMMAND],
            None,
            Some("-- \"$tools/git\" push"),
        ),
        (
            "PATH=/usr/bin git push",
            &[],
            Some("PATH=/usr/bin '/opt/mekugi-app-server'"),
            None,
        ),
        ("PATH=/usr/bin; git push", &[ARG1_VCS_COMMAND], None, None),
        (
            "sh -c '/usr/bin/git push'",
            &[ARG1_SHELL],
            None,
            Some("-- sh -c '/usr/bin/git push'"),
        ),
        (
            "false && /usr/bin/git push",
            &[],
            Some("false && '/opt/mekugi-app-server'"),
            None,
        ),
        ("/usr/bin/g\\it push", &[ARG1_VCS_COMMAND], None, None),
    ];
    for (script, needles, prefix, suffix) in cases {
        let got = rewrite_script(script, &config);
        for n in *needles {
            assert!(got.contains(n), "script={script} got={got}");
        }
        if let Some(p) = prefix {
            assert!(got.starts_with(p), "script={script} got={got}");
        }
        if let Some(s) = suffix {
            assert!(got.ends_with(s), "script={script} got={got}");
        }
    }
}

#[test]
fn force_rewrite_bare_rewrites_bare_commands_for_cleared_env_shells() {
    let rewritten = rewrite_script("git push && sudo id", &cfg(true));
    assert!(
        rewritten.contains(ARG1_VCS_COMMAND) && rewritten.contains(ARG1_SUDO_COMMAND),
        "got: {rewritten}"
    );
}

#[test]
fn parse_bash_and_rewrite_script_tree_are_reusable() {
    let config = cfg(false);
    let script = "FOO=1 /usr/bin/git 'push' \"origin\" main";
    let tree = parse_bash(script).expect("valid bash script");
    assert_eq!(
        rewrite_script_tree(script, &tree, &config),
        rewrite_script(script, &config)
    );

    let command = tree.root_node().named_child(0).expect("top-level command");
    let words: Vec<Option<String>> = command_word_nodes(command)
        .into_iter()
        .map(|node| static_word_value(node, script))
        .collect();
    assert_eq!(
        words,
        ["/usr/bin/git", "push", "origin", "main"].map(|s| Some(s.to_owned()))
    );
}

#[test]
fn leaves_quoted_heredoc_bodies_unchanged_across_operators_and_delimiters() {
    let config = cfg(false);
    for script in [
        "cat <<'EOF' > /tmp/remote.sh &&\n#!/bin/sh\nsh -c 'echo hi'\n/usr/bin/git status\nEOF\necho ok",
        "cat <<'EOF' > /tmp/remote.sh ||\nsh -c 'echo hi'\nEOF\necho ok",
        "cat <<'EOF' |\nsh -c 'echo hi'\nEOF\ngrep hi",
        "cat <<'EOF' |&\nsh -c 'echo hi'\nEOF\ngrep hi",
        "cat <<'EOF'; echo ok\nsh -c 'echo hi'\nEOF",
        "cat <<-'EOF' > /tmp/remote.sh &&\n\t#!/bin/sh\n\tsh -c 'echo hi'\n\tEOF\necho ok",
        "cat <<\"EOF\" > /tmp/remote.sh &&\nsh -c 'echo hi'\nEOF\necho ok",
        "cat <<\\EOF > /tmp/remote.sh &&\nsh -c 'echo hi'\nEOF\necho ok",
        "cat <<E'O'F > /tmp/remote.sh &&\nsh -c 'echo hi'\nEOF\necho ok",
        "cat <<$'EOF' > /tmp/remote.sh &&\nsh -c 'echo hi'\nEOF\necho ok",
        "{ cat <<'A'; cat <<'B'; } &&\nsh -c 'echo a'\nA\n/usr/bin/git status\nB\necho ok",
        "{ cat <<UNQ; cat <<'QUOTED'; } &&\nplain text\nUNQ\nsh -c 'echo hi'\nQUOTED\necho ok",
        "out=\"$(cat <<'EOF' &&\nsh -c 'echo hi'\nEOF\necho ok)\"",
    ] {
        assert_eq!(rewrite_script(script, &config), script, "script: {script}");
        let tree = parse_bash(script).expect("parse script");
        assert_eq!(
            rewrite_script_tree(script, &tree, &config),
            script,
            "script: {script}"
        );
    }

    let forced_script =
        "cat <<'EOF' > /tmp/remote.sh &&\ngit push origin main\nsudo id\nEOF\ngit status";
    let rewritten = rewrite_script(forced_script, &cfg(true));
    assert!(
        rewritten
            .starts_with("cat <<'EOF' > /tmp/remote.sh &&\ngit push origin main\nsudo id\nEOF\n")
    );
    assert!(rewritten.ends_with("-- git status"), "got: {rewritten}");
}

#[test]
fn quoted_heredoc_does_not_mutate_path_or_block_surrounding_rewrites() {
    let config = cfg(false);
    let path_in_heredoc = "cat <<'EOF' > /tmp/remote.sh &&\nPATH=/usr/bin\nexport PATH=/bin\nunset PATH\nEOF\ngit push origin main";
    assert_eq!(rewrite_script(path_in_heredoc, &config), path_in_heredoc);

    for (prefix, suffix, needle, end) in [
        (
            "cat <<'EOF' > /tmp/remote.sh &&\n#!/bin/sh\necho \"don't break\nsh -c 'echo hi'\nEOF\n",
            "/usr/bin/git status",
            ARG1_VCS_COMMAND,
            "-- /usr/bin/git status",
        ),
        (
            "cat <<'EOF' \\\n  > /tmp/remote.sh &&\nsh -c 'echo hi'\nEOF\n",
            "/usr/bin/git status",
            ARG1_VCS_COMMAND,
            "-- /usr/bin/git status",
        ),
    ] {
        let got = rewrite_script(&format!("{prefix}{suffix}"), &config);
        assert!(
            got.starts_with(prefix) && got.contains(needle) && got.ends_with(end),
            "got: {got}"
        );
    }

    for same_line in [
        "cat <<'EOF' && /usr/bin/git status\nsh -c 'echo hi'\nEOF",
        "3<<'EOF' /usr/bin/git status\nsh -c 'echo hi'\nEOF",
    ] {
        let got = rewrite_script(same_line, &config);
        assert!(
            got.contains(ARG1_VCS_COMMAND)
                && got.ends_with("-- /usr/bin/git status\nsh -c 'echo hi'\nEOF"),
            "got: {got}"
        );
    }

    for non_heredoc in [
        "# cat <<'EOF' &&\nsh -c 'echo real'",
        "echo \"cat <<'EOF' &&\"\nsh -c 'echo real'",
        "echo '<<EOF'\nsh -c 'echo real'",
        "cat <<< 'EOF' &&\nsh -c 'echo real'",
        "x=$((1 << 2))\nsh -c 'echo real'",
    ] {
        let got = rewrite_script(non_heredoc, &config);
        assert!(
            got.contains(ARG1_SHELL) && got.ends_with("-- sh -c 'echo real'"),
            "got: {got}"
        );
    }

    assert!(
        rewrite_script("cat <<EOF\n$(/usr/bin/git status)\nEOF", &config)
            .contains(ARG1_VCS_COMMAND)
    );
}

#[test]
fn prevents_heredoc_bypass_and_continuation_argument_rewrites() {
    let config = cfg(false);

    for unchanged in [
        "printf '%s\\n' <<\\\n'EOF' /usr/bin/git\ncontent\nEOF",
        "printf '%s\\n' \"${value:-{text}\"\ncat <<'EOF' &&\nsh -c 'echo hi'\nEOF\necho ok",
        "printf '%s\\n' \"${a:-${b:-text}}\"\ncat <<'EOF' &&\nsh -c 'echo hi'\nEOF\necho ok",
        "a[1<<2]=x\ncat <<'EOF' &&\nsh -c 'echo hi'\nEOF\necho ok",
        "(( result = $(cat <<'EOF' > /tmp/remote.sh &&\nsh -c 'echo hi'\nEOF\necho 1) ))",
        "cat <<EOF\n$(cat <<'INNER' > /tmp/remote.sh &&\nsh -c 'echo hi'\nINNER\necho ok)\nEOF",
        "out=$(cat <<'EOF'; case x in a) echo ok;; esac\nsh -c 'echo hi'\nEOF\n)",
        "cat <<'EOF' > \"$(printf '%s-%s.sh' case in)\" &&\nsh -c 'echo hi'\nEOF\necho ok",
        "cat <<'END'MARKER &&\nEND\nsh -c 'echo hello'\nENDMARKER\necho ok",
    ] {
        assert_eq!(
            rewrite_script(unchanged, &config),
            unchanged,
            "unchanged: {unchanged}"
        );
    }

    for rewritten_end in [
        "((1 << \"2\"))\n/usr/bin/git push",
        "echo ${foo:-<<'END'}\n/usr/bin/git push",
        "cat <<UNQ\n<<'END'\nUNQ\n/usr/bin/git push",
        "cat <<$'\\x45OF'\nhello\nEOF\n/usr/bin/git push",
        "cat <<$'\\105OF'\nhello\nEOF\n/usr/bin/git push",
        "cat <<$'\\u0045OF'\nhello\nEOF\n/usr/bin/git push",
    ] {
        let got = rewrite_script(rewritten_end, &config);
        assert!(
            got.contains(ARG1_VCS_COMMAND) && got.ends_with("-- /usr/bin/git push"),
            "got: {got}"
        );
    }

    for must_contain in [
        "cat <<'OUTER' $(cat <<INNER\n$(/usr/bin/git push)\nINNER\n)\nOUTER",
        "cat <<'OUTER' <(\n/usr/bin/git push\n)\nOUTER",
    ] {
        assert!(
            rewrite_script(must_contain, &config).contains(ARG1_VCS_COMMAND),
            "case: {must_contain}"
        );
    }

    for prefix in [
        "cat <<$'EOF\\c\u{0800}' &&\nsh -c 'echo hi'\nEOF\n",
        "cat <<EOF\nhello\nEOF\ncat <<'Q' &&\nsh -c 'echo hi'\nQ\n",
        "cat <<'SCRIPT' && # note \\\nsh -c 'echo hello'\nSCRIPT\n",
        "cat <<'SCRIPT' && echo \\\\\nsh -c 'echo hello'\nSCRIPT\n",
        "cat <<E'O'F<(tag) &&\nEOF\nsh -c 'printf done'\nEOF<(tag)\n",
        "cat <<EOF>/dev/null && cat <<'Q' > script.sh\nhello\nEOF\nvalue=$(sh -c 'printf sample')\nQ\n",
        "cat <<EOF${tag:-a;b}'Z' &&\nsh -c 'printf done'\nEOF${tag:-a;b}Z\n",
        "cat <<EOF`a;b`'Z' &&\nsh -c 'printf done'\nEOF`a;b`Z\n",
        "cat <<EOF${tag:-$(printf })}'Z' &&\n/bin/sh -c 'printf hello'\nEOF${tag:-$(printf })}Z\n",
        "cat <<\"${v:-it's}\" &&\nsh -c 'echo hi'\n${v:-it's}\n",
        "cat <<\"$(case x in x) printf %s '${';; esac)\" &&\nsh -c 'echo hi'\n$(case x in x) printf %s '${';; esac)\n",
    ] {
        let got = rewrite_script(&format!("{prefix}/usr/bin/git push"), &config);
        assert!(
            got.starts_with(prefix) && got.ends_with("-- /usr/bin/git push"),
            "got: {got}"
        );
    }
}

#[cfg(unix)]
#[test]
fn generated_script_from_quoted_heredoc_executes_without_generating_host_helper() {
    use std::fs;
    use std::process::Command;

    let dir = tempfile::tempdir().expect("tempdir");
    let remote_script = dir.path().join("remote-validate.sh");
    let host_only_helper = Path::new("/nonexistent-generating-host/bin/mekugi-app-server");
    let config = RewriteConfig {
        helper_exe: host_only_helper,
        socket_path: Some(Path::new("/nonexistent-generating-host/s.sock")),
        skill_read_receipt: None,
        vcs_dir: Some(Path::new("/nonexistent-generating-host/vcs-guard")),
        sudo_dir: Some(Path::new("/nonexistent-generating-host/sudo-guard")),
        thread_id: "thr_gen",
        item_id: "call_gen",
        force_rewrite_bare: false,
    };

    let expected_body = "#!/bin/sh\nset -eu\nsh -c 'printf \"%s\\n\" \"remote-ok\"'\n";
    let generator_script = format!(
        "cat <<'EOF' > '{}' &&\n{expected_body}EOF\nchmod +x '{}'",
        remote_script.display(),
        remote_script.display()
    );

    let rewritten = rewrite_script(&generator_script, &config);
    assert_eq!(rewritten, generator_script);
    assert!(!rewritten.contains("/nonexistent-generating-host/"));

    assert!(
        Command::new("/bin/sh")
            .arg("-c")
            .arg(&rewritten)
            .status()
            .expect("gen")
            .success()
    );
    assert_eq!(
        fs::read_to_string(&remote_script).expect("read"),
        expected_body
    );
    assert!(!host_only_helper.exists());
    let exec_output = Command::new("/bin/sh")
        .arg(&remote_script)
        .output()
        .expect("exec");
    assert!(exec_output.status.success());
    assert_eq!(String::from_utf8_lossy(&exec_output.stdout), "remote-ok\n");
}

#[cfg(test)]
mod bug_properties {
    use super::*;

    struct SplitMix64(u64);
    impl SplitMix64 {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        fn usize(&mut self, max: usize) -> usize {
            (self.next_u64() as usize) % max
        }
    }

    /// Property test for 7872c4aeaf: quoted heredoc bodies ('EOF', "EOF", \EOF) containing
    /// arbitrary shell metacharacters, git/sudo tokens, and quotes must be preserved verbatim
    /// during command rewriting.
    #[test]
    fn prop_quoted_heredoc_bodies_preserved_verbatim() {
        let mut rng = SplitMix64(0x7872_c4ae_af00_0001);
        let delimiters = ["'EOF'", "\"EOF\"", "\\EOF", "'END_MARKER'", "\"BODY_1\""];
        let body_fragments = [
            "git push origin main --force",
            "sudo rm -rf /tmp/fake",
            "gpg --detach-sign foo.txt",
            "echo \"$HOME\" 'single' $(uname)",
            "line with \\ backslash and ; pipe | && ||",
            "plain text line 123",
        ];

        for case in 0..256 {
            let delim = delimiters[rng.usize(delimiters.len())];
            let raw_delim = delim.trim_matches(|c| c == '\'' || c == '"' || c == '\\');
            let line_count = rng.usize(5) + 1;
            let mut body = String::new();
            for _ in 0..line_count {
                body.push_str(body_fragments[rng.usize(body_fragments.len())]);
                body.push('\n');
            }
            let script = format!("cat <<{delim}\n{body}{raw_delim}\n");
            let force = rng.usize(2) == 0;
            let rewritten = rewrite_script(&script, &cfg(force));
            assert!(
                rewritten.contains(&body),
                "case {case} (delim={delim}, force={force}): quoted heredoc body was mutated!\nbody={body:?}\nrewritten={rewritten:?}"
            );
        }
    }
}

#[test]
fn rewrites_env_bundled_short_flags_unsetting_path_or_taking_operands() {
    let config = cfg(false);
    for script in [
        "env -vu PATH git push",
        "env -vuPATH git push",
        "env -vC /tmp /usr/bin/git push",
        "env -va custom /usr/bin/git push",
    ] {
        let rewritten = rewrite_script(script, &config);
        assert!(
            rewritten.contains("--codex-shell-guard-vcs"),
            "expected bundled env flags to be rewritten for `{script}`, got: {rewritten}"
        );
    }
}

#[test]
fn witness_bare_skill_exec_clears_env_suppresses_sibling_skill_read_path() {
    let config = RewriteConfig {
        helper_exe: Path::new("/tmp/codex"),
        socket_path: None,
        vcs_dir: None,
        sudo_dir: None,
        skill_read_receipt: Some(Path::new("/tmp/skill-receipts/receipt.json")),
        thread_id: "thread-1",
        item_id: "item-1",
        force_rewrite_bare: false,
    };
    let script = "if false; then exec -c skills-mgr get one; fi; skills-mgr get two";
    let rewritten = rewrite_script(script, &config);
    // Empirical witness for formal invariant 03 (sat):
    // bare_skill_exec_clears_env is OR-ed across the entire AST, suppressing with_skill_read_path.
    assert_eq!(rewritten, script);
}
