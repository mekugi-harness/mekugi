use super::StreamingCompiler;
use super::compile_ui;
use super::recover_ui;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;

fn view(source: &str) -> Value {
    let output = compile_ui(source).expect("valid UI");
    assert!(!output.contains(['\n', '\r', '\u{60}']));
    serde_json::from_str(&output).expect("frozen UI")
}

#[test]
fn compiles_local_data_and_handlers_without_executable_code() {
    let source = r#"
        const [count, setCount] = useState(-1)
        const items = [{n: 10}, {n: 20}]
        const scores = items.map((item) => ({score: item.n * 2}))
        <>
          <Text>{count < 0 ? 'None' : scores[count].score}</Text>
          <Button onClick={() => setCount(count + 1)}>Next</Button>
        </>
    "#;
    assert_eq!(
        view(source),
        json!({
            "type":"ui", "version":1, "title":"", "state":{"count":-1},
            "bindings":[
                ["items",[{"n":10},{"n":20}]],
                ["scores",{"op":"map","args":[{"ref":"items"},"item",{
                    "score":{"op":"*","args":[{"op":"get","args":[{"ref":"item"},"n"]},2]}
                }]}]
            ],
            "nodes":[
                {"kind":"Text","props":{},"children":[{"kind":"Value","props":{
                    "value":{"op":"?:","args":[
                        {"op":"<","args":[{"ref":"count"},0]},"None",
                        {"op":"get","args":[{"op":"get","args":[{"ref":"scores"},{"ref":"count"}]},"score"]}
                    ]}
                }}]},
                {"kind":"Button","props":{
                    "onClick":"count","next":{"op":"+","args":[{"ref":"count"},1]}
                },"children":[{"kind":"Value","props":{"value":"Next"}}]}
            ]
        })
    );
}

#[test]
fn preserves_markdown_and_binds_code_mode_data_to_native_charts() {
    let frozen = view(
        r#"
        const uiSlot1=[{label:"A",value:2}];
        const costs=uiSlot1;
        <Stack>
            <Markdown>{"Use \u0060code\u0060\nline 2"}</Markdown>
            <BarChart title="Cost" items={costs}/>
        </Stack>
    "#,
    );
    let children = &frozen["nodes"][0]["children"];
    assert_eq!(
        children[0]["children"][0]["props"]["value"],
        "Use \u{60}code\u{60}\nline 2"
    );
    assert_eq!(
        children[1]["props"],
        json!({"type":"bar","title":"Cost","version":1,"items":[{"label":"A","value":2,"interpretation":"neutral"}]})
    );
}

#[test]
fn interpolated_data_does_not_end_the_declarations() {
    let source = r#"const msg="a; <Text>not markup</Text>"; /* <X/> */ <Text>{msg}</Text>"#;
    assert_eq!(
        view(source)["bindings"],
        json!([["msg", "a; <Text>not markup</Text>"]])
    );
}

#[test]
fn accepts_static_card_rasters_as_images() {
    let src = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
    assert_eq!(
        view(&format!("<Image src='{src}' alt='Red pixel'/>"))["nodes"][0],
        json!({"kind":"Image","props":{"src":src,"alt":"Red pixel"}})
    );
}

#[test]
fn rejects_unsupported_code_and_capabilities() {
    for body in [
        "let n = 1; <Text>{n}</Text>",
        "const a=b; const b=2; <Text>{a}</Text>",
        "const [a,,s]=useState(1); <Text>{a}</Text>",
        "const [a,s]=useState([]); <Text>{a}</Text>",
        "const a=1; const a=2; <Text>{a}</Text>",
        "const x=eval('hi'); <Text>{x}</Text>",
        "<Text>{fetch('https://example.test')}</Text>",
        "<Text>{document.body}</Text>",
        "<Text>{({}).constructor}</Text>",
        "<Text>{({})['__proto__']}</Text>",
        "<Text>{[1].map(x=>[x].filter(y=>y))}</Text>",
        "<Text>{[1].map(async x=>x)}</Text>",
        "<Text>{[1].reduce(x=>x)}</Text>",
        "<Text>{[1,,2]}</Text>",
        "<Text>{1e9999}</Text>",
        "<Table data={[{ref:'hidden'}]}/>",
        "<Text>{{'op':'get',args:[]}}</Text>",
        "<Text>{1 == 1}</Text>",
        "<Text>{() => 1}</Text>",
        "<Text>{1}</Badge>",
        "<Text>Hello</Text> fetch(1)",
        "<div>HTML</div>",
        "<script>alert(1)</script>",
        "<Stack {...props}/>",
        "<Text onClick='exec'>Go</Text>",
        "<Image src='https://example.test/x' alt='remote'/>",
        "<Image src='data:image/svg+xml;base64,AAAA' alt='svg'/>",
        "<Button onClick={()=>tools.run(1)}>Run</Button>",
        "<Input value='x' onChange='x'/>",
    ] {
        assert!(compile_ui(body).is_err(), "unexpectedly admitted {body}");
    }
}

#[test]
fn controls_cannot_change_an_unrelated_state_or_submit_code() {
    let declarations = "const [a,setA]=useState(true); const [b,setB]=useState(false);";
    let valid = format!("{declarations} <Toggle label='Visible' value={{a}} onChange={{setA}}/>");
    assert_eq!(
        view(&valid)["nodes"][0]["props"],
        json!({
            "label":"Visible","value":{"ref":"a"},"onChange":"a"
        })
    );
    for body in [
        "<Toggle value={a} onChange={setB}/>",
        "<Stack>{[true].map(a=><Toggle value={a} onChange={setA}/>)}</Stack>",
        "<Stack>{[true].map(setA=><Button onClick={()=>setA(true)}>Go</Button>)}</Stack>",
        "<Toggle value={a} onChange={setA} onChange={setB}/>",
        "<Toggle value={a} onChange={setA(true)}/>",
        "<Text>{setA}</Text>",
        "<Button onClick={()=>setA(false,true)}>Go</Button>",
        "<Button onClick={()=>setA([])}>Go</Button>",
        "<Button onClick={async ()=>setA(true)}>Go</Button>",
        "<Button onClick={()=>{setA(true)}}>Go</Button>",
        "<Button onClick={()=>setA(true)} next='x'>Go</Button>",
    ] {
        assert!(
            compile_ui(&format!("{declarations} {body}")).is_err(),
            "{body}"
        );
    }
}

#[test]
fn chained_passes_compile_to_independent_bounded_bindings() {
    let frozen = view(
        r#"
        const rows=[{name:"Build",before:10,after:13}];
        const [threshold,setThreshold]=useState(10);
        const filtered=rows.map(r=>({name:r.name,pct:(r.after-r.before)/r.before*100})).filter(r=>r.pct>=threshold);
        <Slider label="Minimum % change" min={0} max={50} step={5} value={threshold} onChange={setThreshold}/>
        <Table data={filtered}/>
    "#,
    );
    let bindings = &frozen["bindings"];
    assert_eq!(bindings[1][1]["op"], "map");
    assert_eq!(bindings[2][1]["op"], "filter");
    assert_eq!(bindings[2][1]["args"][0]["ref"], bindings[1][0]);
}

#[test]
fn controls_require_a_renderable_initial_value() {
    let compile = |control: &str| {
        compile_ui(&format!(
            "const limit=50; const [n,setN]=useState(60); <Text>Count</Text><{control} value={{n}} onChange={{setN}}/>"
        ))
    };
    for invalid in [
        "Slider max={50}",
        "Slider max={limit}",
        "Slider min={61}",
        "Slider min={60} max={60}",
        "Slider step={0}",
        "Slider min='abc'",
        "Select options={[10,20]}",
        "Tabs options={[60,{}]}",
        "Input",
        "Toggle",
    ] {
        assert!(compile(invalid).is_err(), "{invalid}");
    }
    for valid in [
        "Slider",
        "Slider max={60}",
        "Slider min='60'",
        "Tabs options={[60.0,70]}",
    ] {
        assert!(compile(valid).is_ok(), "{valid}");
    }
}

#[test]
fn controls_name_the_bad_prop_and_the_line_in_the_authored_view() {
    let compile = |control: &str| {
        compile_ui(&format!(
            "const [v,set]=useState(2);\n<Stack>\n  <{control} value={{v}} onChange={{set}}/>\n</Stack>"
        ))
        .unwrap_err()
    };
    for (control, problem) in [
        ("Tabs options={[{label:'One'}]}", "Tabs.options[0]"),
        ("Select options={[{value:2,label:''}]}", "Select.options[0]"),
        ("Tabs options={[]}", "Tabs.options"),
        ("Tabs options={[{value:'2',label:'Two'}]}", "Tabs.value"),
        ("Select options={[2,{}]}", "Select.options[1]"),
        ("Slider max={1}", "Slider.value"),
        ("Slider step={0}", "Slider.step"),
        ("Slider min='abc'", "Slider.min"),
        ("Slider min={1} max={1}", "Slider.max"),
        ("Input", "Input.value"),
        ("Toggle", "Toggle.value"),
    ] {
        let error = compile(control);
        assert!(
            error.contains(problem) && error.contains("line 3"),
            "{error}"
        );
    }
    let nested = compile_ui(
        "<Stack>\n  {true ? <Text>Yes</Text> : (\n    <Button onClick={{type:'exec'}}>No</Button>\n  )}\n</Stack>",
    )
    .unwrap_err();
    assert!(
        nested.contains("Button.onClick") && nested.contains("line 3"),
        "{nested}"
    );
}

#[test]
fn conditional_panels_admit_both_arms_but_never_an_incomplete_expression() {
    let prefix = "const [v,set]=useState(1);\n<Stack><Text>First</Text>";
    let body = r#"{v===1 ? (
      <Stack>
        <Tabs options={[{value:1,label:'Day'},{value:2,label:'Week'}]} value={v} onChange={set}/>
        <Metrics><Metric label="Days" value={v}/></Metrics>
        <Button label="Open" onClick={{type:'open_file',path:'rain.csv'}}/>
      </Stack>
    ) : v===2 ? <Heading>Weekly</Heading> : null}"#;
    let source = format!("{prefix}{body}</Stack>");
    let frozen = view(&source);
    let choice = &frozen["nodes"][0]["children"][1];
    assert_eq!(choice["kind"], "If");
    assert_eq!(
        choice["props"]["test"],
        json!({"op":"===","args":[{"ref":"v"},1]})
    );
    let first = &choice["children"][0]["children"];
    assert_eq!(first[0]["props"]["options"], json!([1, 2]));
    assert_eq!(first[0]["props"]["labels"], json!(["Day", "Week"]));
    assert_eq!(first[1]["kind"], "Display");
    assert_eq!(
        first[2]["props"]["action"],
        json!({"kind":"open_file","args":["rain.csv"]})
    );
    let otherwise = &choice["children"][1];
    assert_eq!(otherwise["kind"], "If");
    assert_eq!(otherwise["children"].as_array().unwrap().len(), 1);
    let (before, offset) = recover_ui(&source[..source.find("Weekly").unwrap()]).unwrap();
    assert_eq!(offset, prefix.len());
    assert_eq!(before, compile_ui(&format!("{prefix}</Stack>")).unwrap());
    for bad in [
        "<script/>",
        "<Slider value={v} onChange={wrong}/>",
        "<Text>{unknown}</Text>",
        "<Text><Slider value={v} onChange={set}/></Text>",
        "<Button onClick={{type:'open_file',path:[]}}>Open</Button>",
        "<Button onClick={{type:'open_file',path:'a',exec:'b'}}>Open</Button>",
    ] {
        let src = format!("{prefix}{{true ? <Text>Shown</Text> : {bad}}}</Stack>");
        assert!(compile_ui(&src).is_err(), "{src}");
    }
    assert!(compile_ui("<Cards>{true ? <Card title='A'/> : <Text>Bad</Text>}</Cards>").is_err());
    assert!(compile_ui("<Text>{true ? <Stack/> : null}</Text>").is_err());
    let deep = format!(
        "<Stack>{{{}null}}</Stack>",
        "true ? <Divider/> : ".repeat(32)
    );
    assert!(compile_ui(&deep).is_err());
}

#[test]
fn conditional_rows_stream_embedded_prose_and_preserve_js_comparisons() {
    let source = r#"<Cards>{[1,2].map(n=>n<2 ? (
      <Card title="Today's result">
        <Text>It's ready. https://example.org/</Text>
        {n < 2 && <Badge>{n > 0 ? "yes" : "no"}</Badge>}
      </Card>
    ) : null)}</Cards>"#;
    let frozen = view(source);
    let branch = &frozen["nodes"][0]["children"][0]["children"][0];
    assert_eq!(
        branch["props"]["test"],
        json!({"op":"<","args":[{"ref":"#row"},2]})
    );
    let card = &branch["children"][0]["children"];
    assert_eq!(
        card[0]["children"][0]["props"]["value"],
        "It's ready. https://example.org/"
    );
    assert_eq!(card[1]["kind"], "If");
    let mut stream = StreamingCompiler::default();
    for ch in source.chars() {
        stream.push(&ch.to_string());
    }
    assert_eq!(stream.finish(), compile_ui(source));
}

#[test]
fn bounds_the_input_output_components_and_expression_work() {
    let rows = |n| format!("<Table data={{[{}]}}/>", "{x:1},".repeat(n));
    assert!(compile_ui(&rows(256)).is_ok());
    assert!(compile_ui(&rows(257)).is_err());
    assert!(compile_ui(&"<Divider/>".repeat(256)).is_ok());
    assert!(compile_ui(&"<Divider/>".repeat(257)).is_err());
    let stack = |n| format!("{}<Divider/>{}", "<Stack>".repeat(n), "</Stack>".repeat(n));
    assert!(compile_ui(&stack(15)).is_ok());
    assert!(compile_ui(&stack(17)).is_err());
    let nested = |n| format!("<Text>{{{}true}}</Text>", "!".repeat(n));
    assert!(compile_ui(&nested(15)).is_ok());
    assert!(compile_ui(&nested(16)).is_err());
    let work = |n| format!("<Text>{{[1].map(x=>[{}])}}</Text>", "x,".repeat(n));
    assert!(compile_ui(&work(32)).is_ok());
    assert!(compile_ui(&work(64)).is_err());
    let padded = format!("{}<Text>Hello</Text>", " ".repeat(65_536));
    assert!(compile_ui(&padded).is_err());
    let expanded = format!("<Code>{}</Code>", "\u{60}".repeat(12_000));
    assert!(compile_ui(&expanded).is_err());
}

fn update(stream: &mut StreamingCompiler, delta: &str) -> Value {
    let (_, json) = stream.push(delta).expect("changed draft");
    assert!(!json.contains(['\n', '\r', '\u{60}']));
    serde_json::from_str(json).expect("frozen draft")
}

#[test]
fn partial_text_pending_components_and_numbers_inside_implicit_closers() {
    let mut stream = StreamingCompiler::default();
    assert_eq!(stream.push("<Sta"), None);
    let heading = update(&mut stream, "ck><Heading>Mortgage calcul");
    assert_eq!(
        heading,
        view("<Stack><Heading>Mortgage calcul</Heading></Stack>")
    );
    let pending = update(
        &mut stream,
        "ator</Heading><Row><Metric label='Total' value={12",
    );
    assert_eq!(
        pending["nodes"][0]["children"][1],
        json!({
            "kind":"Row","props":{},"children":[{"kind":"Pending","props":{"for":"Metric"}}]
        })
    );
    assert_eq!(stream.push("000}"), None);
    let metric = update(&mut stream, "/></Row><Text>Change: {1");
    assert_eq!(
        metric,
        view(
            "<Stack><Heading>Mortgage calculator</Heading><Row><Metric label='Total' value={12000}/></Row><Text>Change: </Text></Stack>"
        )
    );
    assert_eq!(stream.push("2 +"), None);
    let text = update(&mut stream, " 3}</Text></Sta");
    assert_eq!(
        text["nodes"][0]["children"][2]["children"][1]["props"],
        json!({"value":{"op":"+","args":[12,3]}})
    );
    assert_eq!(stream.push("ck>"), None);
}

#[test]
fn a_control_can_precede_the_formula_that_depends_on_it() {
    let mut stream = StreamingCompiler::default();
    let heading = "<Heading>Payments</Heading>\n";
    let early = "const [rate,setRate]=useState(4);\n<Slider value={rate} onChange={setRate}/>\n";
    let formula = "const monthly=rate/1200;\n<Math tex={'x = ' + monthly} display={rate > 5}/>";
    assert_eq!(update(&mut stream, heading), view(heading));
    let slider = update(&mut stream, early);
    assert_eq!(slider["state"], json!({"rate":4}));
    assert_eq!(slider["bindings"], json!([]));
    assert_eq!(
        slider["nodes"][1]["props"],
        json!({"value":{"ref":"rate"},"onChange":"rate"})
    );
    let end = update(&mut stream, formula);
    assert_eq!(end, view(&format!("{heading}{early}{formula}")));
    assert_eq!(
        end["bindings"],
        json!([["monthly",{"op":"/","args":[{"ref":"rate"},1200]}]])
    );
    assert_eq!(
        end["nodes"][2],
        json!({"kind":"Math","props":{
            "tex":{"op":"+","args":["x = ",{"ref":"monthly"}]},
            "display":{"op":">","args":[{"ref":"rate"},5]}
        }})
    );
    assert_eq!(
        view(r#"<Math tex="A = \pi r^2" display/>"#)["nodes"][0]["props"],
        json!({"tex":r"A = \pi r^2","display":true})
    );
    for source in [
        "<Math display/>",
        "<Math tex=''/>",
        "<Math tex={1}/>",
        "<Math tex='x' display='yes'/>",
        "<Math tex='x' display display={false}/>",
        "<Math tex={fetch('x')}/>",
        "<Text>{rate}</Text> const rate=4; <Text>{rate}</Text>",
        "const rate=4; <Text>{rate}</Text> const rate=1; <Text>{rate}</Text>",
    ] {
        assert!(compile_ui(source).is_err(), "{source}");
    }
}

#[test]
fn every_scalar_split_matches_the_strict_view() {
    let source = r#"
        <Heading>結果 &amp; costs</Heading>
        // <Text>not markup</Text>
        const rows=[{n:1,s:"; <X/>"},{n:2,s:'\'> '}]
        const label="🌡";
        <><Stack>
          <Table data={rows.filter(r => r.n > 0).map(r => ({entry:r.s}))}/>
          <Text>{label} {rows[0].n < 2 ? '}' : '>'}</Text>
        </Stack></>
        /* <Stack> */ const [yes, setYes] = useState(false)
        <Button onClick={()=>setYes(!yes)}>Toggle</Button>
        <Math tex="\frac{x}{y}" display={yes}/>
    "#;
    let mut stream = StreamingCompiler::default();
    let mut last = String::new();
    for ch in source.chars() {
        if let Some((previous, draft)) = stream.push(&ch.to_string()) {
            let _: Value = serde_json::from_str(draft).expect("valid provisional view");
            assert_eq!(previous, last);
            assert_ne!(draft, previous);
            last = draft.to_owned();
        }
    }
    assert_eq!(last, compile_ui(source).expect("strict view"));
}

#[test]
fn recovery_keeps_only_admitted_content_and_original_fallback_offset() {
    let prefix = "<Stack><Heading>利率</Heading><Text>Rate: ";
    let display = view(&format!("{prefix}</Text></Stack>"));
    for tail in [
        "",
        "{12",
        "{eval('x')}",
        "</Heading>",
        "<Text",
        "<Unknown/>",
    ] {
        let source = format!("{prefix}{tail}");
        assert!(compile_ui(&source).is_err());
        let (frozen, end) = recover_ui(&source).expect("usable prefix");
        assert_eq!(&source[end..], tail);
        assert_eq!(serde_json::from_str::<Value>(&frozen).unwrap(), display);
    }
    for source in [
        "<Text>",
        "<Stack><Text>\n",
        "<Metric label='Total' value={12",
        "<Text>{fetch(1)}",
    ] {
        assert_eq!(recover_ui(source), None);
    }
    let mut stream = StreamingCompiler::default();
    let first = update(&mut stream, "<Divider/><Metric label='Total' value={12");
    assert_eq!(first["nodes"][1]["kind"], "Pending");
    assert_eq!(update(&mut stream, " + eval('x')}/>"), view("<Divider/>"));
    assert_eq!(stream.push("<Text>no more admissions</Text>"), None);
}

#[test]
fn incremental_work_limits_span_every_chunk() {
    let mut stream = StreamingCompiler::default();
    let mut total = 0;
    let prefix = "<Code>";
    for ch in format!("{prefix}{}", "x".repeat(16_384)).chars() {
        if let Some((_, draft)) = stream.push(&ch.to_string()) {
            total += draft.len();
        }
    }
    assert!(total < 10 * 1024 * 1024, "copied {total} bytes");
    let mut stream = StreamingCompiler::default();
    let costly = format!("<Text>{{[1].map(x=>[{}])}}</Text>", "x,".repeat(32));
    assert_eq!(update(&mut stream, &costly), view(&costly));
    assert_eq!(stream.push(&costly), None);
    assert!(compile_ui(&costly.repeat(2)).is_err());
    assert_eq!(stream.push("<Divider/>"), None);
}

#[test]
fn repeated_cards_bind_rows_without_expanding_or_evaluating_jsx() {
    let source = r#"
        const rows = [{name:"Field", price:0}, {name:"Studio", price:25}];
        const [pick,setPick] = useState("");
        <Cards columns={2}>
          {rows.filter(r => r.price < 30).map(r => (
            <Card title={r.name}>
              <Badge>{pick === r.name ? "Selected" : "Available"}</Badge>
              <Metric label="Price" value={r.price}/>
              <Button onClick={() => setPick(r.name)}>Select {r.name}</Button>
            </Card>
          ))}
        </Cards>
    "#;
    let frozen = view(source);
    let cards = &frozen["nodes"][0];
    assert_eq!(cards["kind"], "Cards");
    let repeat = &cards["children"][0];
    assert_eq!(repeat["props"], json!({"data":{"ref":"#1"},"as":"#row"}));
    assert_eq!(repeat["children"].as_array().unwrap().len(), 1);
    let card = &repeat["children"][0];
    assert_eq!(card["kind"], "Card");
    let name = json!({"op":"get","args":[{"ref":"#row"},"name"]});
    assert_eq!(card["props"]["title"], name);
    assert_eq!(
        card["children"][2]["props"],
        json!({"onClick":"pick","next":name})
    );

    for bad in [
        "map(r=><Card><Text>{outside}</Text></Card>)",
        "filter(r=><Card title='X'/>)",
        "map(r=><Card><Text>{[1].map(i=>i)}</Text></Card>)",
        "map(r=><Card>{[1].map(i=><Text>{i}</Text>)}</Card>)",
        "map(r=><Text>{r}</Text>)",
        "map(r=><Card title='X'></Stack>)",
    ] {
        let source = format!("<Cards>{{[1].{bad}}}</Cards>");
        assert!(compile_ui(&source).is_err(), "{source}");
    }
    assert!(compile_ui("<Stack>{[1].map(r=><Text>{r}</Text>)}<Text>{r}</Text></Stack>").is_err());
}

#[test]
fn mapped_children_cannot_capture_the_outer_scope_of_inlined_data() {
    let frozen = view(
        r#"
        const n = 1;
        const items = [{label:"Shared",value:n}];
        <Stack>{[2].map(n=>
            <Metrics title={"Estimate "+n} items={items}/>
        )}</Stack>
    "#,
    );
    let metrics = &frozen["nodes"][0]["children"][0]["children"][0]["props"];
    assert_eq!(metrics["items"][0]["value"], 1);
    assert_eq!(metrics["title"]["args"][1], json!({"ref":"#row"}));
}

#[test]
fn untitled_metrics_keep_their_display_and_live_bindings() {
    let start = r#"
        const [seats, setSeats] = useState(4);
        <Card>
          <Slider label="Seats" min={1} max={20} value={seats} onChange={setSeats}/>
          <Metrics layout="strip">"#;
    let end = r#"<Metric label="Monthly total" value={15 + seats * 8}/></Metrics></Card>"#;
    let source = format!("{start}{end}");
    let expected = view(&source.replace("<Metrics ", "<Metrics title='Metrics' "));
    let mut stream = StreamingCompiler::default();
    assert_eq!(view(&source), expected);
    let early = update(&mut stream, start);
    assert_eq!(early["nodes"][0]["children"][0]["kind"], "Slider");
    assert_eq!(update(&mut stream, end), expected);

    let mut answer = format!("```mekugi-ui\n{source}\n```");
    crate::compile_answer(&mut answer);
    assert!(answer.starts_with("```mekugi-view\n"));
    assert!(!answer.contains("```jsx"));

    let fixed = view("<Metrics items={[{label:'Seats',value:4}]}/>");
    assert_eq!(fixed["nodes"][0]["props"]["title"], "Metrics");
    assert!(compile_ui("<Metrics title='' items={[{label:'Seats',value:4}]}/>").is_err());
}

#[test]
fn timeline_derives_its_axis_and_holds_partial_spans_out_of_recovery() {
    let prefix = "<Heading>Rollout</Heading>";
    let start = "<Timeline title='Release' unit='min'><Lane label='Deploy'><Span start={1}";
    let end = " end={4} state='blocked'/></Lane><Marker at={5} label='Approval'/></Timeline>";
    let expected = view(&format!("{prefix}{start}{end}"));
    assert_eq!(
        expected["nodes"][1],
        json!({"kind":"Display","props":{
            "type":"timeline","title":"Release","version":1,
            "axis":{"kind":"number","label":"Time","min":0,"max":5,"unit":"min"},
            "lanes":[{"label":"Deploy","spans":[{"start":1,"end":4,"state":"blocked"}]}],
            "markers":[{"label":"Approval","at":5}]
        }})
    );
    let mut stream = StreamingCompiler::default();
    let early = update(&mut stream, &format!("{prefix}{start}"));
    assert_eq!(
        early["nodes"][1],
        json!({"kind":"Pending","props":{"for":"Timeline"}})
    );
    assert_eq!(
        stream.recovered().unwrap(),
        (compile_ui(prefix).unwrap(), prefix.len())
    );
    assert_eq!(update(&mut stream, end), expected);

    let rows = r#"const spans=[{start:100,end:102}];"#;
    let bound = view(&format!(
        r#"{rows}<Timeline title="Trace" kind="epoch_seconds"><Lane label="Build" spans={{spans}}/></Timeline>"#
    ));
    assert_eq!(
        bound["nodes"][0]["props"]["axis"],
        json!({"min":100,"max":102,"kind":"epoch_seconds","label":"Time"})
    );
}

#[test]
fn visual_parts_are_admitted_only_inside_their_owner() {
    for source in [
        "<Lane label='Jobs'/>",
        "<Stack><Span start={1} end={2}/></Stack>",
        "<Timeline title='Jobs'><Span start={1} end={2}/></Timeline>",
        "<Timeline title='Jobs'><Lane label='A'><Span start={1} end={3}/><Span start={2} end={4}/></Lane></Timeline>",
        "<Timeline title='Jobs' min={0} max={1}><Lane label='A'><Span start={0} end={2}/></Lane></Timeline>",
        "<Timeline title='Jobs'><Lane label='A'></Timeline></Lane>",
        "<Steps title='Setup'><Step title='One'/></Steps>",
        "<Steps title='Setup'><Step title='One' code='run'/><Metric label='Count' value={1}/></Steps>",
        "<Diagram title='Loop'><Node id='a' label='Start'/><Edge from='a' to='a'/></Diagram>",
        "<LineChart title='Trend' labels={['A','B']}><Series name='ms' values={[1]}/></LineChart>",
        "<BarChart data={[]} x='name'/>",
        "<Status title='Jobs'><Check state='finished' label='Done'/></Status>",
        "<Status title='Jobs' sources={[{label:'Job',url:'http://example.org'}]}><Check state='passed' label='Done'/></Status>",
        "<Link label='unsafe' url='javascript:void(0)'/>",
        "<Cards><Text>Not a card</Text></Cards>",
        "<Table columns={['x']} data={[]} rows={[]}/>",
        "<Table/>",
    ] {
        assert!(compile_ui(source).is_err(), "{source}");
    }
}

#[test]
fn tables_keep_authored_columns_unless_selected_explicitly() {
    let frozen = view(
        r#"
        const data = [{name:'Build',before:10,after:13,'change %':30}];
        const rows = data.filter(r=>r.before>0);
        <Table data={rows}/>
        <Table data={rows.map(r=>({job:r.name,delta:r.after-r.before}))}/>
        <Table data={rows} columns={['after','name']}/>
    "#,
    );
    assert_eq!(
        frozen["nodes"][0]["props"]["columns"],
        json!(["name", "before", "after", "change %"])
    );
    assert_eq!(
        frozen["nodes"][1]["props"]["columns"],
        json!(["job", "delta"])
    );
    assert_eq!(
        frozen["nodes"][2]["props"]["columns"],
        json!(["after", "name"])
    );
}

#[test]
fn mapped_components_stream_and_replay_the_same_frame() {
    for sample in [
        include_str!("../../../../testdata/intelligent-ui-cards.json"),
        include_str!("../../../../testdata/intelligent-ui-filter.json"),
        include_str!("../../../../testdata/intelligent-ui-panels.json"),
        include_str!("../../../../testdata/intelligent-ui-series.json"),
    ] {
        let fixture: Value = serde_json::from_str(sample).unwrap();
        let source = fixture["source"].as_str().unwrap();
        let mut stream = StreamingCompiler::default();
        for ch in source.chars() {
            if let Some((_, draft)) = stream.push(&ch.to_string()) {
                let _: Value = serde_json::from_str(draft).expect("renderable prefix");
            }
        }
        let frozen = compile_ui(source).unwrap();
        assert_eq!(stream.current_view(), frozen);
        assert_eq!(
            serde_json::from_str::<Value>(&frozen).unwrap(),
            fixture["view"]
        );
    }
}

#[test]
fn checklist_sources_refs_and_host_actions_compile_and_resolve() {
    let source = r#"
const checks = [{ label: "Unit tests", checked: true }, { label: "Sign commits" }];
const cites = [{ label: "Spec", url: "https://example.com/spec" }];
<Stack>
  <Checklist title="Release" items={checks} />
  <Sources items={cites} />
  <Diff changeId="a1" />
  <Code path="src/main.rs" lines="1-10" />
  <Image src="SESSION_TMP/shot.png" alt="Screenshot" />
  <Row>
    <Button onClick={() => open_change("a1")}>Open diff</Button>
    <Button onClick={() => open_file("src/main.rs", 5)}>Open file</Button>
    <Button onClick={() => reference("line 5")}>Cite</Button>
    <Button onClick={() => draft_prompt("Fix line 5")}>Draft</Button>
    <Button onClick={() => submit_choice("q1", "opt_a")}>Choose</Button>
  </Row>
</Stack>
"#;
    let frozen = compile_ui(source).expect("should compile");
    assert!(frozen.contains("\"kind\":\"Checklist\""));
    assert!(frozen.contains("\"kind\":\"Sources\""));
    assert!(frozen.contains("\"changeId\":\"a1\""));
    assert!(frozen.contains("\"path\":\"src/main.rs\""));
    assert!(frozen.contains("\"kind\":\"open_change\""));
    assert!(frozen.contains("\"kind\":\"submit_choice\""));

    struct StubResolver;
    impl crate::LocalRefResolver for StubResolver {
        fn resolve_change(&self, id: &str) -> Option<(String, String)> {
            (id == "a1").then(|| ("src/main.rs".into(), "@@ -1 +1 @@\n-old\n+new".into()))
        }
        fn resolve_file(&self, path: &str, lines: Option<&str>) -> Option<(String, String)> {
            (path == "src/main.rs" && lines == Some("1-10"))
                .then(|| ("src/main.rs:1-10".into(), "fn main() {}".into()))
        }
        fn resolve_image(&self, src: &str) -> Option<String> {
            (src == "SESSION_TMP/shot.png").then(|| "/tmp/resolved/shot.png".into())
        }
    }
    let resolved = crate::resolve_view_refs(&frozen, &StubResolver).expect("should resolve");
    assert!(resolved.contains("@@ -1 +1 @@"));
    assert!(resolved.contains("fn main() {}"));
    assert!(resolved.contains("/tmp/resolved/shot.png"));

    // Reject path traversal and unsupported host actions.
    assert!(compile_ui(r#"<Code path="../secret.txt" />"#).is_err());
    assert!(compile_ui(r#"<Image src="https://evil.test/a.png" alt="x" />"#).is_err());
    assert!(compile_ui(r#"<Button onClick={() => exec_shell("rm -rf /")}>Bad</Button>"#).is_err());
}

#[test]
fn model_agnostic_jsx_idioms_compile_cleanly() {
    let src = r#"
const [n, setN] = React.useState(10);
const [on, setOn] = useState(true);
const rows = [{ id: "a", name: "Alpha" }, { id: "b", name: "Beta" }];
<Grid cols="2">
  <Slider label="Limit" min="0" max="50" step="5" value={n} onChange={(e) => setN(Number(e.target.value))} />
  <Toggle label="Active" checked={on} onChange={(e) => setOn(e.target.checked)} />
  <Details title="Notes"><Text>Details body</Text></Details>
  <Link label="Docs" href="https://example.org/docs" />
  <Math tex="x^2" display="true" />
  <Image src="plots/out.png" />
  {rows.map(r => <Card key={r.id} title={r.name}><Text>{r.id}</Text></Card>)}
</Grid>
"#;
    let compiled = compile_ui(src).expect("model-agnostic idioms should compile");
    let doc: serde_json::Value = serde_json::from_str(&compiled).unwrap();
    let grid = &doc["nodes"][0];
    assert_eq!(grid["kind"], "Grid");
    assert_eq!(grid["props"]["columns"], 2);
    let children = grid["children"].as_array().unwrap();
    assert_eq!(children[0]["props"]["min"], 0.0);
    assert_eq!(children[0]["props"]["max"], 50.0);
    assert_eq!(children[0]["props"]["onChange"], "n");
    assert_eq!(children[1]["props"]["onChange"], "on");
    assert_eq!(children[1]["props"]["value"]["ref"], "on");
    assert_eq!(children[2]["props"]["label"], "Notes");
    assert_eq!(children[3]["props"]["url"], "https://example.org/docs");
    assert_eq!(children[4]["props"]["display"], true);
    assert_eq!(children[5]["props"]["alt"], "");
    assert_eq!(children[6]["kind"], "Repeat");
}

#[test]
fn power_math_helpers_unary_minus_and_reactive_table_rows_compile() {
    let src = r#"
const [rate, setRate] = useState(6.5);
const [years, setYears] = useState(10);
const growth = (1 + rate / 100) ** years;
const neg = -years;
const rounded = Math.round(Math.abs(1000 * growth + neg));
const bounded = Math.min(Math.max(Math.floor(growth), 1), Math.ceil(Math.pow(2, 3)), Math.trunc(Math.sqrt(81)));
<Slider label="Rate" min={0} max={12} step={0.5} value={rate} onChange={setRate}/>
<Metric label="Projected" value={rounded}/>
<Text>{bounded}</Text>
<Table columns={["Metric", "Value"]} rows={[["Growth", rounded], ["Years", years]]}/>
"#;
    let compiled = compile_ui(src).expect("math and reactive table rows should compile");
    let doc: serde_json::Value = serde_json::from_str(&compiled).unwrap();
    let table = &doc["nodes"][3];
    assert_eq!(table["kind"], "Table");
    assert_eq!(table["props"]["columns"], json!(["Metric", "Value"]));
    assert_eq!(table["props"]["data"][0]["Metric"], "Growth");
    assert_eq!(table["props"]["data"][0]["Value"]["ref"], "rounded");
}
