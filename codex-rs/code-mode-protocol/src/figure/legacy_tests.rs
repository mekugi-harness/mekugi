use super::*;

#[test]
fn validates_bar_table_trend_diagram_and_formats_compact_receipts() {
    let bar = validate_figure_json(
            r#"{"type":"bar","title":"Build times","unit":"s","items":[{"label":"Linux","value":8},{"label":"macOS","value":3}]}"#,
        )
        .expect("valid bar");
    assert_eq!(format_figure_receipt(&bar), "[figure: bar]");

    let table = validate_figure_json(
            r#"{"version":1,"type":"table","title":"OS Matrix","columns":["OS","Sec"],"rows":[["Linux",8],["macOS",3]]}"#,
        )
        .expect("valid table");
    assert_eq!(format_figure_receipt(&table), "[figure: table]");

    let trend = validate_figure_json(
            r#"{"type":"trend","title":"Latency","unit":"ms","labels":["Mon","Tue","Wed"],"series":[{"name":"p50","values":[12,11,9]},{"name":"p95","values":[40,36,28]}]}"#,
        )
        .expect("valid trend");
    assert_eq!(format_figure_receipt(&trend), "[figure: trend]");

    let diagram = validate_figure_json(
            r#"{"type":"diagram","title":"Release Flow","nodes":[{"id":"build","label":"Build"},{"id":"test","label":"Test"},{"id":"ship","label":"Ship"}],"edges":[{"from":"build","to":"test"},{"from":"test","to":"ship"},{"from":"build","to":"ship","label":"fast-path"}]}"#,
        )
        .expect("valid diagram");
    assert_eq!(format_figure_receipt(&diagram), "[figure: diagram]");
}

#[test]
fn rejects_bad_version_unknown_fields_and_shape_mismatches() {
    assert!(
        validate_figure_json(
            r#"{"version":3,"type":"bar","title":"T","items":[{"label":"a","value":1}]}"#
        )
        .is_err()
    );
    assert!(
        validate_figure_json(
            r#"{"type":"bar","title":"T","extra":1,"items":[{"label":"a","value":1}]}"#
        )
        .is_err()
    );
    assert!(
        validate_figure_json(
            r#"{"type":"table","title":"T","columns":["a","b"],"rows":[["only-one"]]}"#
        )
        .is_err()
    );
    assert!(validate_figure_json(r#"{"type":"trend","title":"T","labels":["a","b"],"series":[{"name":"s","values":[1]}]}"#).is_err());
    assert!(validate_figure_json(r#"{"type":"diagram","title":"T","nodes":[{"id":"a","label":"A"}],"edges":[{"from":"a","to":"missing"}]}"#).is_err());
    assert!(validate_figure_json(r#"{"type":"diagram","title":"T","nodes":[{"id":"a","label":"A"},{"id":"b","label":"B"}],"edges":[{"from":"a","to":"b"},{"from":"b","to":"a"}]}"#).is_err());
    assert!(validate_figure_json(r#"{"type":"diagram","title":"T","nodes":[{"id":"a","label":"A"}],"edges":[{"from":"a","to":"a"}]}"#).is_err());
    assert!(validate_figure_json(r#"{"type":"diagram","title":"T","nodes":[{"id":"a","label":"A"},{"id":"a","label":"Dup"}],"edges":[]}"#).is_err());
    assert!(validate_figure_json(r#"{"type":"pie","title":"T","items":[]}"#).is_err());
    assert!(
        validate_figure_json(r#"{"type":"bar","title":"  ","items":[{"label":"a","value":1}]}"#)
            .is_err()
    );
    let huge = format!(
        r#"{{"type":"bar","title":"{}","items":[{{"label":"a","value":1}}]}}"#,
        "x".repeat(MAX_FIGURE_JSON_BYTES)
    );
    assert!(validate_figure_json(&huge).is_err());
}

#[test]
fn v1_diagram_allows_blank_edge_labels_but_requires_node_labels() {
    for label in ["", "   "] {
        let mut diagram = serde_json::json!({
        "version":1,"type":"diagram","title":"CI",
        "nodes":[{"id":"a","label":"Build"},{"id":"b","label":"Test"}],
        "edges":[{"from":"a","to":"b","label":label}]
        });
        let frozen = validate_figure_json(&diagram.to_string()).expect("optional edge label");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&frozen).unwrap(),
            diagram
        );
        diagram["nodes"][0]["label"] = label.into();
        assert!(validate_figure_json(&diagram.to_string()).is_err());
    }
}
