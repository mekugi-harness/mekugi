//! Group only already-selected rows. Identity and read routes belong to the provider.
use std::borrow::Cow;
use std::collections::HashMap;

use super::SkillLine;
use super::SkillMetadataBudget;
use crate::catalog::SkillAuthority;

#[derive(Clone, Copy)]
pub(super) struct PluginRow<'a> {
    pub(super) id: &'a str,
    pub(super) heading: bool,
    pub(super) show_name: bool,
}

type GroupKey<'a> = (&'a SkillAuthority, &'a str, Option<&'a str>);

/// Stable first occurrence for groups and standalone rows; retain the original order
/// inside each group. Never merge names across authorities or remote replacements.
pub(super) fn group_rows<'a>(lines: &mut Vec<SkillLine<'a>>) {
    if !lines.iter().any(|line| line.plugin.is_some()) {
        return;
    }
    let mut groups = HashMap::<GroupKey<'a>, usize>::new();
    let mut buckets = Vec::<Vec<SkillLine<'a>>>::new();
    for mut line in lines.drain(..) {
        if let Some(plugin) = &mut line.plugin {
            let key = (
                &line.entry.authority,
                plugin.id,
                line.entry.remote_plugin_id.as_deref(),
            );
            let first = *groups.entry(key).or_insert(buckets.len());
            if let Some(bucket) = buckets.get_mut(first) {
                plugin.heading = false;
                line.description = Cow::Borrowed("");
                bucket.push(line);
                continue;
            }
        }
        buckets.push(vec![line]);
    }
    lines.extend(buckets.into_iter().flatten());
}

/// Drop decorations before the existing allocator drops even one complete route.
/// If the first skill cannot fit, no later child may inherit an unrelated heading.
pub(super) fn reserve_routes(lines: &mut [SkillLine<'_>], budget: SkillMetadataBudget) {
    if !lines.iter().any(|line| line.plugin.is_some()) {
        return;
    }
    let fits = |rows: &[SkillLine<'_>]| {
        rows.iter().fold(0usize, |cost, line| {
            cost.saturating_add(line.minimum_cost(budget))
        }) <= budget.limit()
    };
    if fits(lines) {
        return;
    }
    for plugin in lines.iter_mut().filter_map(|line| line.plugin.as_mut()) {
        plugin.show_name = false;
    }
    if fits(lines) {
        return;
    }
    for line in lines {
        if let Some(plugin) = &mut line.plugin {
            plugin.heading = false;
            line.description = Cow::Borrowed("");
        }
    }
}
