use super::open_tail;

#[test]
fn incomplete_overwrites_preserve_unknown_rows_without_duplicating_returned_context() {
    assert_eq!(open_tail("b\n", "a\nb\n"), "b\nb\n");
    let previous = "mode=off\nlegacy=true\nworkers=2\n";
    assert_eq!(
        open_tail("mode=ma", previous),
        "mode=ma\nlegacy=true\nworkers=2\n"
    );
    assert_eq!(
        open_tail("mode=ma\nworkers=2\n", previous),
        "mode=ma\nworkers=2\n"
    );
}
