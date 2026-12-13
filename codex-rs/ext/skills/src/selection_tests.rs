use super::*;
use crate::catalog::SkillResourceId;
use crate::catalog::SkillSourceKind;
use pretty_assertions::assert_eq;

#[test]
fn explicit_installations_displace_only_the_same_named_default() {
    let entry = |root: &str| {
        SkillCatalogEntry::new(
            SkillPackageId(format!("skill://{root}/deploy")),
            SkillAuthority::new(SkillSourceKind::Executor, root),
            "deploy",
            "Deployment",
            SkillResourceId::new(format!("skill://{root}/deploy/SKILL.md")),
        )
    };
    let catalog = SkillCatalog {
        entries: vec![entry("first"), entry("second")],
        ..SkillCatalog::default()
    };
    let select = |mentions: &[&str]| {
        let inputs = mentions
            .iter()
            .map(|text| UserInput::Text {
                text: (*text).to_string(),
                text_elements: Vec::new(),
            })
            .collect::<Vec<_>>();
        collect_explicit_skill_mentions(&inputs, &catalog)
            .into_iter()
            .map(|(_, source)| source.package.0)
            .collect::<Vec<_>>()
    };
    let first = "[$deploy](skill://first/deploy/SKILL.md)";
    let second = "[$deploy](skill://second/deploy/SKILL.md)";
    for mentions in [["$deploy", second], [second, "$deploy"]] {
        assert_eq!(select(&mentions), ["skill://second/deploy"]);
    }
    assert_eq!(select(&["$deploy"]), ["skill://first/deploy"]);
    assert_eq!(
        select(&[first, second, first]),
        ["skill://first/deploy", "skill://second/deploy"]
    );
}
