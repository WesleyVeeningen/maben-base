use base_core::{DatabaseError, DatabaseKind, EditorKind, QueryResult, ResultColumn, Row};

fn kind(t: &str) -> EditorKind {
    EditorKind::for_type(t, None)
}

#[test]
fn editor_kind_follows_the_type() {
    assert_eq!(kind("jsonb"), EditorKind::Json);
    assert_eq!(kind("date"), EditorKind::Date);
    assert_eq!(kind("timestamp with time zone"), EditorKind::DateTime);
    assert_eq!(kind("datetime(6)"), EditorKind::DateTime);
    assert_eq!(kind("time"), EditorKind::Time);
    assert_eq!(kind("tinyint(1)"), EditorKind::Boolean);
    assert_eq!(kind("boolean"), EditorKind::Boolean);
    assert_eq!(kind("bytea"), EditorKind::Binary);
    assert_eq!(kind("LONGBLOB"), EditorKind::Binary);
    assert_eq!(kind("numeric(10,2)"), EditorKind::Number);
    assert_eq!(kind("double precision"), EditorKind::Number);
    assert_eq!(kind("int unsigned"), EditorKind::Number);
    assert_eq!(kind("interval"), EditorKind::Text);
    assert_eq!(kind("text"), EditorKind::Text);
    let values = vec!["a".to_string(), "b".to_string()];
    assert_eq!(EditorKind::for_type("text", Some(&values)), EditorKind::Choice(values.clone()));
    assert_eq!(EditorKind::for_type("jsonb", Some(&[])), EditorKind::Json);
}

#[test]
fn square_up_makes_a_rectangle() {
    let col = |n: &str| ResultColumn::new(n, "text");
    let mut r = QueryResult {
        columns: vec![col("a"), col("b"), col("c")],
        rows: vec![
            vec![Some("a".into())],
            vec![Some("a".into()), Some("b".into()), Some("c".into()), Some("d".into())],
        ],
        ..Default::default()
    };
    r.square_up();
    assert_eq!(r.rows[0], vec![Some("a".to_string()), None, None]);
    assert_eq!(r.rows[1], vec![Some("a".to_string()), Some("b".to_string()), Some("c".to_string())]);
    assert!(r.has_rows());
    assert!(!QueryResult::default().has_rows());
}

#[test]
fn row_reads_none_past_the_end() {
    let row = Row(vec![Some("x".into()), None]);
    assert_eq!(row.get(0), Some("x"));
    assert_eq!(row.get(1), None);
    assert_eq!(row.get(7), None);
}

#[test]
fn kinds_keep_their_swift_names() {
    assert_eq!(serde_json::to_string(&DatabaseKind::Sqlserver).unwrap(), "\"sqlserver\"");
    assert_eq!(serde_json::to_string(&DatabaseKind::Mongodb).unwrap(), "\"mongodb\"");
    assert_eq!(serde_json::from_str::<DatabaseKind>("\"d1\"").unwrap(), DatabaseKind::D1);
    assert_eq!(DatabaseKind::ALL.len(), 14);
    assert_eq!(DatabaseKind::ALL[0], DatabaseKind::Postgres);
    assert_eq!(DatabaseKind::ALL[13], DatabaseKind::Redis);
    assert_eq!(DatabaseKind::Sqlserver.default_port(), 1433);
    assert_eq!(DatabaseKind::Mongodb.schemes(), &["mongodb", "mongodb+srv"]);
    assert!(DatabaseKind::Redis.starts_with_tls());
    assert!(!DatabaseKind::Duckdb.supports_ssh());
    assert_eq!(DatabaseKind::Oracle.tool(), Some("sqlplus"));
}

#[test]
fn error_text_skips_empty_detail() {
    assert_eq!(DatabaseError::new("Boom.").with_detail("").to_string(), "Boom.");
    assert_eq!(DatabaseError::new("Boom.").with_detail("Why.").to_string(), "Boom.\nWhy.");
    assert_eq!(DatabaseError::malformed_reply(None).message, "The server sent a reply this app doesn't understand.");
}

#[test]
fn version_comes_from_the_mac_info_plist() {
    let plist = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../Info.plist")).unwrap();
    let after = plist.split("<key>CFBundleShortVersionString</key>").nth(1).unwrap();
    let version = after.split("<string>").nth(1).unwrap().split("</string>").next().unwrap().trim();
    assert_eq!(base_core::VERSION, version);
}
