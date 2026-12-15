//! The Rust SQL text against the Swift one, byte for byte: `fixtures/swift-parity/parity.json` holds inputs and
//! what Sources/BaseCore made of them (written by `GenerateParity.swift` next to it). Offsets in the fixture are
//! UTF-16, as Swift counts them; the Rust byte offsets are converted before comparing.

use std::collections::{BTreeMap, HashMap};

use base_core::sql_text;
use base_core::sql_tools;
use base_core::{
    ChangeSet, DatabaseKind, DesignColumn, DesignForeignKey, DesignIndex, Dialect, Filter, FilterOp, Insert,
    ResultColumn, TableDesign, TableRef,
};
use serde_json::{json, Value};

fn cases() -> Vec<Value> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/swift-parity/parity.json");
    let text = std::fs::read_to_string(path).expect("parity.json");
    serde_json::from_str(&text).expect("parity.json is JSON")
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("not a string: {v}"))
}

fn opt(v: &Value) -> Option<&str> {
    v.as_str()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|x| s(x).to_string()).collect()
}

fn utf16_at(text: &str, byte: usize) -> usize {
    text[..byte].encode_utf16().count()
}

fn byte_at(text: &str, utf16: usize) -> usize {
    let mut count = 0;
    for (i, c) in text.char_indices() {
        if count >= utf16 {
            return i;
        }
        count += c.len_utf16();
    }
    text.len()
}

fn table(schema: &Value, name: &Value) -> TableRef {
    TableRef::new(opt(schema).map(str::to_string), s(name))
}

fn columns(v: &Value) -> Vec<ResultColumn> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|c| ResultColumn { name: s(&c[0]).into(), type_name: s(&c[1]).into(), is_binary: c[2].as_bool().unwrap() })
        .collect()
}

fn values(v: &Value) -> Vec<Option<String>> {
    v.as_array().unwrap().iter().map(|x| opt(x).map(str::to_string)).collect()
}

fn cells(v: &Value) -> BTreeMap<usize, Option<String>> {
    v.as_object().unwrap().iter().map(|(k, x)| (k.parse().unwrap(), opt(x).map(str::to_string))).collect()
}

fn change_set(v: &Value) -> ChangeSet {
    let mut c = ChangeSet::default();
    for (row, edits) in v["updates"].as_object().unwrap() {
        c.updates.insert(row.parse().unwrap(), cells(edits));
    }
    c.deletes = v["deletes"].as_array().unwrap().iter().map(|r| r.as_u64().unwrap() as usize).collect();
    c.inserts = v["inserts"].as_array().unwrap().iter().map(|i| Insert::new(cells(i))).collect();
    for (row, original) in v["originals"].as_object().unwrap() {
        c.originals.insert(row.parse().unwrap(), values(original));
    }
    c
}

fn op(raw: &str) -> FilterOp {
    FilterOp::ALL.into_iter().find(|o| o.title() == raw).unwrap_or_else(|| panic!("no op {raw}"))
}

fn design(v: &Value) -> TableDesign {
    let mut d = TableDesign::new(
        table(&v["schema"], &v["name"]),
        v["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| DesignColumn {
                original: opt(&c["original"]).map(str::to_string),
                nullable: c["nullable"].as_bool().unwrap(),
                default_value: s(&c["defaultValue"]).into(),
                comment: s(&c["comment"]).into(),
                primary_key: c["primaryKey"].as_bool().unwrap(),
                extra: s(&c["extra"]).into(),
                ..DesignColumn::new(s(&c["name"]), s(&c["type"]))
            })
            .collect(),
    );
    d.primary_key_name = opt(&v["primaryKeyName"]).map(str::to_string);
    d.indexes = v["indexes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| DesignIndex {
            original: opt(&i["original"]).map(str::to_string),
            columns: strings(&i["columns"]),
            unique: i["unique"].as_bool().unwrap(),
            is_constraint: i["isConstraint"].as_bool().unwrap(),
            ..DesignIndex::new(s(&i["name"]), &[])
        })
        .collect();
    d.foreign_keys = v["foreignKeys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| DesignForeignKey {
            original: opt(&f["original"]).map(str::to_string),
            columns: strings(&f["columns"]),
            ref_schema: opt(&f["refSchema"]).map(str::to_string),
            ref_columns: strings(&f["refColumns"]),
            on_update: s(&f["onUpdate"]).into(),
            on_delete: s(&f["onDelete"]).into(),
            ..DesignForeignKey::new(s(&f["name"]), &[], s(&f["refTable"]), &[])
        })
        .collect();
    d
}

fn result(r: Result<Vec<String>, base_core::DatabaseError>) -> Value {
    match r {
        Ok(v) => json!(v),
        Err(e) => json!({ "error": e.message }),
    }
}

/// What the Rust code gives for one case, in the fixture's shape.
fn run(case: &Value) -> Value {
    let a = &case["args"];
    let kind: Option<DatabaseKind> = case.get("kind").map(|k| serde_json::from_value(k.clone()).unwrap());
    let d = kind.map(Dialect::new);
    let d = || d.as_ref().unwrap();
    match s(&case["fn"]) {
        "quote" => json!(d().quote(s(&a[0]))),
        "qualified" => json!(d().qualified(&table(&a[0], &a[1]))),
        "literal" => json!(d().literal_typed(opt(&a[0]), a[1].as_bool().unwrap(), opt(&a[2]))),
        "selectPage" => {
            let order: Vec<(String, bool)> =
                a[3].as_array().unwrap().iter().map(|o| (s(&o[0]).to_string(), o[1].as_bool().unwrap())).collect();
            json!(d().select_page(
                &table(&a[0], &a[1]),
                opt(&a[2]),
                &order,
                a[4].as_u64().unwrap() as usize,
                a[5].as_u64().unwrap() as usize
            ))
        }
        "count" => json!(d().count(&table(&a[0], &a[1]), opt(&a[2]))),
        "where" => {
            let filters: Vec<Filter> = a[0]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    let mut filter = Filter::new(s(&f[0]), op(s(&f[1])), s(&f[2]));
                    filter.enabled = f[3].as_bool().unwrap();
                    filter
                })
                .collect();
            let types: HashMap<String, String> =
                a[1].as_object().unwrap().iter().map(|(k, v)| (k.clone(), s(v).to_string())).collect();
            json!(d().where_clause(&filters, &types))
        }
        "statements" => {
            result(d().statements(&change_set(&a[2]), &table(&a[0], &a[1]), &columns(&a[3]), &strings(&a[4])))
        }
        "insertStatements" => {
            let rows: Vec<Vec<Option<String>>> = a[3].as_array().unwrap().iter().map(values).collect();
            json!(d().insert_statements(&table(&a[0], &a[1]), &columns(&a[2]), &rows))
        }
        "isWrite" => json!(sql_text::is_write(s(&a[0]), kind.unwrap())),
        "bind" => {
            let values: HashMap<String, String> =
                a[1].as_object().unwrap().iter().map(|(k, v)| (k.clone(), s(v).to_string())).collect();
            json!(sql_tools::bind(s(&a[0]), &values, d()))
        }
        "createView" => json!(d().create_view(&table(&a[0], &a[1]), s(&a[2]))),
        "split" => {
            let text = s(&a[0]);
            let out: Vec<Value> = sql_text::statements(text)
                .into_iter()
                .map(|st| json!([[utf16_at(text, st.range.start), utf16_at(text, st.range.end)], st.sql]))
                .collect();
            json!(out)
        }
        "statementAt" => {
            let text = s(&a[0]);
            let at = byte_at(text, a[1].as_u64().unwrap() as usize);
            json!(sql_text::statement_at(at, text)
                .map(|st| json!([[utf16_at(text, st.range.start), utf16_at(text, st.range.end)], st.sql])))
        }
        "tokens" => {
            let text = s(&a[0]);
            let out: Vec<Value> = sql_tools::tokens(text)
                .into_iter()
                .map(|t| json!([format!("{:?}", t.kind).to_lowercase(), t.text, utf16_at(text, t.offset)]))
                .collect();
            json!(out)
        }
        "format" => json!(sql_tools::format(s(&a[0]))),
        "parameters" => json!(sql_tools::parameters(s(&a[0]))),
        "aliases" => json!(sql_tools::table_aliases(s(&a[0]))),
        "expand" => {
            let e = sql_tools::expand_snippet(s(&a[0]), s(&a[1]));
            let stops: Vec<Value> =
                e.stops.iter().map(|r| json!([utf16_at(&e.text, r.start), utf16_at(&e.text, r.end)])).collect();
            json!({ "text": e.text, "stops": stops })
        }
        "checkInList" => json!(sql_text::check_in_list(s(&a[0]), s(&a[1]))),
        "quotedList" => json!(sql_text::quoted_list(s(&a[0]))),
        "design" => {
            let original = (!a[0].is_null()).then(|| design(&a[0]));
            result(d().design_statements(original.as_ref(), &design(&a[1])))
        }
        other => panic!("the fixture has a case this test doesn't know: {other}"),
    }
}

/// Runs every case whose function is in `fns` and lists each one where Rust and Swift differ.
fn check(fns: &[&str]) {
    let mut ran = 0;
    let mut wrong = Vec::new();
    for case in cases().iter().filter(|c| fns.contains(&s(&c["fn"]))) {
        ran += 1;
        let got = run(case);
        if got != case["out"] {
            wrong.push(format!(
                "{} {} {}\n  swift: {}\n  rust:  {}",
                s(&case["fn"]),
                case.get("kind").map_or("", |k| k.as_str().unwrap()),
                case["args"],
                case["out"],
                got
            ));
        }
    }
    assert!(ran > 0, "no cases for {fns:?}");
    assert!(
        wrong.is_empty(),
        "{} of {ran} cases differ from Swift:\n{}",
        wrong.len(),
        wrong.iter().take(25).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn statements_match_swift_for_every_sql_family() {
    // Every SQL engine is in the fixture; each writes the same fixed set of edits.
    let kinds: std::collections::BTreeSet<String> =
        cases().iter().filter(|c| c["fn"] == "statements").map(|c| c["kind"].as_str().unwrap().to_string()).collect();
    assert_eq!(kinds.len(), 12);
    check(&["statements", "insertStatements"]);
}

#[test]
fn quoting_and_literals_match_swift() {
    check(&["quote", "qualified", "literal"]);
}

#[test]
fn pages_and_filters_match_swift() {
    check(&["selectPage", "count", "where"]);
}

#[test]
fn reading_sql_matches_swift() {
    check(&["split", "statementAt", "isWrite", "checkInList", "quotedList"]);
}

#[test]
fn sql_tools_match_swift() {
    check(&["tokens", "format", "parameters", "bind", "aliases", "expand"]);
}

#[test]
fn designs_match_swift() {
    check(&["design", "createView"]);
}
