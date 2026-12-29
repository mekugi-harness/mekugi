use super::*;
use pretty_assertions::assert_eq;

#[test]
fn managed_changes_keep_full_state_and_require_a_visible_base() {
    let initial = format!("\n{}old\n", "unchanged\n".repeat(200));
    let current = initial.replace("old", "new");
    let section = managed_skills_section(Some(initial.clone()), None);
    let (before, _) = section.render_diff(PreviousWorldStateSection::Absent);
    let next = managed_skills_section(Some(current.clone()), before.as_ref());
    let (snapshot, update) =
        next.render_diff(PreviousWorldStateSection::Known(before.as_ref().unwrap()));
    let snapshot = snapshot.unwrap();
    assert_eq!(snapshot["body"], current);
    let text = update.unwrap().body().clone().into_text().unwrap();
    assert!(text.contains("-old\n+new"));
    assert!(text.len() < current.len() / 4);
    let again = managed_skills_section(Some(current.clone()), Some(&snapshot));
    let base = format!("{SKILLS_INSTRUCTIONS_OPEN_TAG}{initial}{SKILLS_INSTRUCTIONS_CLOSE_TAG}");
    assert!(again.matches_retained_fragment("developer", &base));
    assert!(!again.matches_retained_fragment("user", &base));
    assert_eq!(
        again
            .render_diff(PreviousWorldStateSection::Known(&snapshot))
            .1,
        None
    );
    for missing in [
        PreviousWorldStateSection::Absent,
        PreviousWorldStateSection::Unknown,
    ] {
        assert_eq!(
            again.render_diff(missing).1.unwrap().body(),
            &input_text(current.clone())
        );
    }
    let removed = managed_skills_section(None, Some(&snapshot));
    assert_eq!(
        removed
            .render_diff(PreviousWorldStateSection::Known(&snapshot))
            .1
            .unwrap()
            .body(),
        &input_text(NO_HOST_SKILLS_BODY.to_string())
    );
}
