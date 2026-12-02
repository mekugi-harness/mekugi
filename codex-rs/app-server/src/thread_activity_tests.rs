use super::*;
use codex_app_server_protocol::command_display;
use pretty_assertions::assert_eq;

#[test]
fn command_labels_keep_classification_and_read_count_only() {
    for (script, label) in [
        ("cat private.txt", "Reading 1 file"),
        ("cat first.txt second.txt", "Reading 2 files"),
        ("cat *.txt", "Reading files"),
        ("rg private-pattern first.txt", "Searching patterns"),
        ("make private-target", "Running a command"),
    ] {
        let argv = ["bash", "-lc", script].map(str::to_owned);
        let display = command_display(&argv, None, None, "").expect("command display");
        assert_eq!(command_action(Some(&display)), label);
    }
}

#[test]
fn recipient_labels_keep_leaf_names_but_not_thread_ids() {
    let names = [
        "/root/reviewer/parser",
        "/root/tests",
        "01a236f0-0000-7000-8000-000000000000",
    ];
    assert_eq!(
        with_recipients(
            "Waiting for",
            "Waiting for agents",
            names.into_iter().filter_map(recipient_name)
        ),
        "Waiting for parser, tests",
    );
}
