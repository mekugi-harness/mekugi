use super::apply;
use pretty_assertions::assert_eq;

#[test]
fn numbered_hunks_are_exact_and_relative_to_the_failed_revision() {
    let source = "same\nsame\nnext\n  if \"\u{60}\" in code:\n";
    let diff = "*** Begin Patch\n@@ 2\n-same\n+fixed\n+extra\n@@ 4\n-  if \"\u{60}\" in code:\n+  if chr(96) in code:\n*** End Patch\n";
    assert_eq!(
        apply(source, diff).unwrap(),
        "same\nfixed\nextra\nnext\n  if chr(96) in code:\n"
    );
}

#[test]
fn unique_context_preserves_whitespace_and_line_endings() {
    assert_eq!(
        apply("first\r\nbad\nlast\r\n", "@@\n first\n-bad\n+ok\n last").unwrap(),
        "first\r\nok\nlast\r\n"
    );
    for eol in ["\n", "\r\n"] {
        for end in ["", eol] {
            let source = ["same", "  anchor ", "", "same", "tail"].join(eol) + end;
            let diff = "@@\r\n   anchor \r\n \r\n-same\r\n+\t\\new  \r\n tail\r\n";
            assert_eq!(
                apply(&source, diff).unwrap(),
                ["same", "  anchor ", "", "\t\\new  ", "tail"].join(eol) + end
            );
        }
    }
}

#[test]
fn allows_deletion_and_numbered_insertion_at_the_boundaries() {
    assert_eq!(
        apply("one\ntwo", "@@ 1\n+start\n@@\n-one\n@@ 3\n+end").unwrap(),
        "start\ntwo\nend"
    );
    assert_eq!(apply("a\nb\nc\n", "@@\n b\n+x").unwrap(), "a\nb\nx\nc\n");
}

#[test]
fn a_long_repeated_prefix_still_has_one_exact_match() {
    let blanks = "\n".repeat(200_000);
    let source = format!("{blanks}const n = ;");
    let patch = format!("@@\n{}-const n = ;\n+const n = 1;", " \n".repeat(100_000));
    assert_eq!(
        apply(&source, &patch).unwrap(),
        format!("{blanks}const n = 1;")
    );
}

#[test]
fn rejects_non_edits_file_selection_ambiguous_and_invalid_coordinates() {
    let source = "a\na\na\nb\n";
    for diff in [
        "",
        "not a patch",
        "@@ 1",
        "@@\n a",
        "@@ 1\n-a\n+a",
        "@@\n+x",
        "@@\n-a\n-a\n+x",
        "@@\n-missing\n+x",
        "@@\n-\n+not a blank line",
        "@@ 4\n-a\n+x",
        "@@ 1\n a\n b\n+x",
        "@@ 2\n- a\n+x",
        "@@ 0\n+x",
        "@@ 6\n+x",
        "@@ -1\n-a\n+x",
        "@@ 1 @@\n-a\n+x",
        "@@ 18446744073709551615\n+x",
        "@@ 2\n-a\n-a\n+x\n@@ 3\n-a\n+y",
        "@@ 4\n-b\n+x\n@@ 1\n-a\n+y",
        "@@ 4\n-b\n+x\n@@ 5\n-missing\n+y",
        "@@ 2\n-a\n+x\n*** End Patch",
        "*** Begin Patch\n@@ 1\n-a\n+x",
        "*** Begin Patch\n*** Update File: x\n@@\n-b\n+x\n*** End Patch",
        "--- a/file\n+++ b/file\n@@ 4\n-b\n+x",
        "@@ 4\n-b\n+++ b/new",
        "@@ 1\n-a\n+x\n*** Add File: other\n+abc",
        "@@ 1\n-a\n-a\n-a\n-b",
    ] {
        assert!(apply(source, diff).is_err(), "{diff:?}");
    }
}
