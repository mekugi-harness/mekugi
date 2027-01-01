use super::family;
const INDEX: &str = r#"mekugi-ui fence body:
const rows=[{job:"Build",pct:30},{job:"Test",pct:5}];
const [min,setMin]=useState(10);
const slow=rows.filter(r=>r.pct>=min);
<Slider label="Threshold" min={0} max={50} step={5} unit="%" value={min} onChange={setMin}/>
<Text>{slow.length} at or above threshold</Text>
<BarChart data={slow} x="job" y="pct" unit="%"/>
<Table data={slow} columns={["job","pct"]}/>
In exec: ui`const rows=${data}; <Table data={rows}/>` emits a view; returns undefined. [figure: ui] means shown: no repeat fence.
Diagram for workflows, Steps for instructions. Short replies: Markdown.
64 KiB, 256 nodes/rows. Local scalar state. Arithmetic, comparisons, ternary (values or JSX children), non-nested filter/map.
Layout: Stack Row Grid(columns) Card Divider Details(label)
Content: Heading Text Markdown Math(tex,display) Code(path?,lines?) Badge Diff(before,after|changeId) Image(src,alt) Link(label,url) Sources(items) Checklist(items) Metric(label,value,unit)
Controls: Slider Toggle Input Select/Tabs(options: scalars or {value,label}) Button(onClick)
Visuals: Diagram(Node,Edge) Steps/Status/Metrics/Cards/Timeline(items) LineChart(labels,Series)
Examples: text(ui.help("Controls")); topics: Controls PullRequest Diagram Timeline Cards Steps Status Metrics Ratings BarChart LineChart Table shared"#;
const UNKNOWN: &str = "Unknown UI topic. Use text(ui.help()).";

pub(super) fn page(kind: &str) -> Option<&'static str> {
    let kind = crate::ui::family(kind).unwrap_or(kind);
    match kind {
        "Controls" | "Tabs" | "Select" | "Slider" | "Toggle" | "Input" | "Button" => Some(
            r#"Select/Tabs: initial state matches a value. Button: one setter or open_file(path,line?), open_change(id), reference(text), draft_prompt(text), submit_choice(id?,value).
const [v,view]=useState("a"), [n,set]=useState(0), [q,type]=useState(""), [on,toggle]=useState(true), [k,pick]=useState(1);
<Stack>
<Tabs label="View" options={[{value:"a",label:"Edit"},{value:"b",label:"Preview"}]} value={v} onChange={view}/>
{v==="a"?<Input value={q} onChange={type}/>:<Text>{q}</Text>}
<Select options={[1,2]} value={k} onChange={pick}/>
<Toggle value={on} onChange={toggle}/>
<Slider min={0} max={10} step={1} value={n} onChange={set}/>
<Button onClick={()=>set(0)}>Reset slider</Button>
<Button onClick={()=>open_file("log.txt")}>Open log</Button>
</Stack>"#,
        ),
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
