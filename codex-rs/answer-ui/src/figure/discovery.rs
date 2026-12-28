use super::family;
const INDEX: &str = r#"mekugi-ui fence body:
const rows=[{job:"Build",pct:30},{job:"Test",pct:5}];
const [min,setMin]=useState(10);
const slow=rows.filter(r=>r.pct>=min);
<Slider label="Threshold" min={0} max={50} step={5} unit="%" value={min} onChange={setMin}/>
<Text>{slow.length} at or above threshold</Text>
<BarChart data={slow} x="job" y="pct" unit="%"/>
<Table data={slow} columns={["job","pct"]}/>
In exec: ui`const rows=${data}; <Table data={rows}/>`
When to use: 3+ option comparisons, interactive filters/calculators, diff/code reviews, or checklists; keep short replies in Markdown.
64 KiB, 256 nodes/rows. Local scalar state. Arithmetic, comparisons, ternary, non-nested filter/map.
Layout: Stack Row Grid(columns) Card Divider Details(label)
Content: Heading Text Markdown Math(tex,display) Code(path?,lines?) Badge Diff(before,after|changeId) Image(src,alt) Link(label,url) Sources(items) Checklist(items) Metric(label,value,unit)
Controls: label, value, onChange on Slider, Select/Tabs(options), Toggle, Input. Button onClick: setter or open_change/open_file/reference/draft_prompt/submit_choice
Examples: text(ui.help("Timeline")); topics: PullRequest Diagram Timeline Cards Steps Status Metrics Ratings BarChart LineChart Table shared"#;
const UNKNOWN: &str = "Unknown UI topic. Use text(ui.help()).";

pub(super) fn page(kind: &str) -> Option<&'static str> {
    let kind = crate::ui::family(kind).unwrap_or(kind);
    match kind {
        "trend" => Some(
            r#"LineChart: ordered series
One value per label. Up to 8 series and 64 labels. For records use data, x and y as on BarChart.
<LineChart title="Latency" unit="ms" labels={["Mon","Tue"]}><Series name="p95" values={[9,7]}/></LineChart>"#,
        ),
        "shared" => Some(
            r#"Use a title on grouped visualizations. Add a note and sources to cite data. Each source has label and an absolute HTTPS url.
Bind arrays directly with items instead of repeating Step, Check, Metric, Rating or Bar. In exec interpolate JSON into a const.
<Steps title="Verification" sources={[{label:"CI",url:"https://example.org/ci"}]}><Step title="Review" text="Read the failed job log."/></Steps>"#,
        ),
        _ => family(kind)?
            .pages
            .iter()
            .find(|(name, _)| *name == kind)
            .map(|(_, page)| *page),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FigureHelpKind {
    Index,
    ByType,
    Unknown,
}

pub fn figure_help_lookup(kind: Option<&str>) -> (String, FigureHelpKind) {
    if let Some(kind) = kind {
        return match page(kind) {
            Some(help) => (help.to_owned(), FigureHelpKind::ByType),
            None => (UNKNOWN.to_owned(), FigureHelpKind::Unknown),
        };
    }
    (INDEX.to_owned(), FigureHelpKind::Index)
}

pub fn figure_help(kind: Option<&str>) -> String {
    figure_help_lookup(kind).0
}
#[cfg(test)]
#[path = "discovery_tests.rs"]
mod tests;
