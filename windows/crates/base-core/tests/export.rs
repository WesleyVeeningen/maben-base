//! Export formats and where exported files go. Ported from ConnectionTests, FileSafetyTests and ExportTests, plus
//! the names Windows won't take as files.

use std::collections::HashSet;
use std::io::Read;

use base_core::export::{Export, Sheet};
use base_core::ResultColumn;

fn columns(names: &[&str]) -> Vec<ResultColumn> {
    names.iter().map(|n| ResultColumn::new(*n, "")).collect()
}

fn row(values: &[Option<&str>]) -> Vec<Option<String>> {
    values.iter().map(|v| v.map(String::from)).collect()
}

#[test]
fn csv() {
    let rows = Export::parse_csv("a,b\n1,\"x, \"\"y\"\"\"\n2,\"multi\nline\"\n");
    assert_eq!(rows, [vec!["a", "b"], vec!["1", "x, \"y\""], vec!["2", "multi\nline"]]);
    assert_eq!(Export::parse_csv("a;b\r\n1;2\r\n"), [vec!["a", "b"], vec!["1", "2"]]);
    assert_eq!(Export::parse_csv("\u{FEFF}a,b\r\n\r\n1,2"), [vec!["a", "b"], vec!["1", "2"]], "a BOM and a blank line");
    let csv = Export::csv(&columns(&["a", "b"]), &[row(&[Some("1"), None]), row(&[Some("x,y"), Some("q\"q")])], false);
    assert_eq!(csv, "a,b\n1,\n\"x,y\",\"q\"\"q\"\n");
}

#[test]
fn csv_formula_protection_is_a_choice_and_leaves_numbers_alone() {
    let cols = columns(&["a", "b"]);
    let rows = [
        row(&[Some("=HYPERLINK(\"http://evil\",\"x\")"), Some("+1+cmd|' /C calc'!A0")]),
        row(&[Some("-5"), Some("+3.2e4")]),
        row(&[Some("@SUM(A1)"), Some("-x")]),
        row(&[Some("\tx"), Some("\rx")]),
        row(&[Some("plain"), None]),
        row(&[Some("1=1"), Some("a-b")]),
    ];
    let protected = Export::csv(&cols, &rows, true);
    assert_eq!(
        Export::parse_csv(&protected),
        [
            vec!["a", "b"],
            vec!["'=HYPERLINK(\"http://evil\",\"x\")", "'+1+cmd|' /C calc'!A0"],
            vec!["-5", "+3.2e4"],
            vec!["'@SUM(A1)", "'-x"],
            vec!["'\tx", "'\rx"],
            vec!["plain", ""],
            vec!["1=1", "a-b"],
        ]
    );
    // Without it the file holds the values exactly as they are, so it reads back the same.
    let plain: Vec<Vec<String>> =
        rows.iter().map(|r| r.iter().map(|v| v.clone().unwrap_or_default()).collect()).collect();
    assert_eq!(Export::parse_csv(&Export::csv(&cols, &rows, false))[1..], plain[..]);
    assert_eq!(Export::csv(&cols, &[row(&[Some("=1"), Some("x")])], false), "a,b\n=1,x\n", "off unless asked for");
    for number in ["-5", "+5", "-0.25", "+3.2e4", "-1e-3"] {
        assert!(!Export::looks_like_formula(number), "{number}");
    }
    for formula in ["=1", "+A1", "-A1", "@x", "\t=1", "\r=1", "=", "-", "+", "--5", "-5-5"] {
        assert!(Export::looks_like_formula(formula), "{formula}");
    }
}

#[test]
fn table_names_become_file_names_that_stay_in_the_folder() {
    assert_eq!(Export::file_name("orders"), "orders");
    assert_eq!(Export::file_name("../../.ssh/authorized_keys"), "-..-.ssh-authorized_keys");
    assert_eq!(Export::file_name("/etc/passwd"), "-etc-passwd");
    assert_eq!(Export::file_name(".."), "table");
    assert_eq!(Export::file_name(".hidden"), "hidden");
    assert_eq!(Export::file_name(""), "table");
    assert_eq!(Export::file_name("a\nb\0c:d\\e"), "a-b-c-d-e");
    assert!(Export::file_name(&"ü".repeat(500)).len() <= 200);

    let folder = tempfile::tempdir().unwrap();
    let mut taken = HashSet::new();
    for table in [
        "orders",
        "../../../../tmp/evil",
        "/etc/cron.d/evil",
        "..",
        ".",
        "a/b",
        "Orders",
        "orders",
        "~/x",
        "...",
        "con\0trol",
    ] {
        let path = Export::destination(folder.path(), table, "csv", &mut taken).unwrap();
        assert_eq!(path.parent(), Some(folder.path()), "{table}");
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(!name.starts_with('.') && name.ends_with(".csv"), "{table}");
    }
    assert_eq!(taken.len(), 11, "two tables never share a file, also when only the case differs");
    assert!(taken.contains("orders 2.csv") && taken.contains("orders 3.csv"));
}

#[test]
fn windows_device_names_dont_become_file_names() {
    // Windows opens a device for these names, whatever comes after the dot.
    assert_eq!(Export::file_name("con"), "_con");
    assert_eq!(Export::file_name("AUX.log"), "_AUX.log");
    assert_eq!(Export::file_name("lpt9"), "_lpt9");
    assert_eq!(Export::file_name("nul "), "_nul ");
    assert_eq!(Export::file_name("com10"), "com10");
    assert_eq!(Export::file_name("console"), "console");
    // Characters a Windows file name can't hold.
    assert_eq!(Export::file_name("a<b>c|d?e*f\"g"), "a-b-c-d-e-f-g");
}

#[test]
fn markdown() {
    assert_eq!(
        Export::markdown(&columns(&["a|b"]), &[row(&[Some("x\ny")]), row(&[None])]),
        "| a\\|b |\n| --- |\n| x<br>y |\n| NULL |\n"
    );
}

#[test]
fn json_and_tsv() {
    let cols = columns(&["b", "a"]);
    let rows = [row(&[Some("1"), None]), row(&[Some("x/y")])];
    let json: serde_json::Value = serde_json::from_str(&Export::json(&cols, &rows)).unwrap();
    assert_eq!(json, serde_json::json!([{"a": null, "b": "1"}, {"a": null, "b": "x/y"}]));
    assert!(Export::json(&cols, &rows).ends_with("}\n]\n"));
    assert_eq!(
        Export::tsv(Some(&cols), &[row(&[Some("a\tb"), Some("c\nd")]), row(&[None, Some("")])]),
        "b\ta\na b\tc d\nNULL\t"
    );
    assert_eq!(Export::tsv(None, &[row(&[Some("1")])]), "1");
}

fn unzip(data: &[u8], name: &str) -> String {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(data)).unwrap();
    let mut text = String::new();
    archive.by_name(name).unwrap().read_to_string(&mut text).unwrap();
    text
}

#[test]
fn excel_file_opens() {
    let data = Export::xlsx(&[
        Sheet {
            name: "Orders: 2026".into(),
            columns: vec![ResultColumn::new("id", "int4"), ResultColumn::new("note", "text")],
            rows: vec![row(&[Some("1"), Some("a < b & \"c\"")]), row(&[Some("2"), None])],
        },
        Sheet {
            name: "Orders: 2026".into(),
            columns: vec![ResultColumn::new("x", "text")],
            rows: vec![row(&[Some("\u{1}bad")])],
        },
    ]);
    // Every part unpacks with an ordinary ZIP reader and is well-formed XML.
    let archive = zip::ZipArchive::new(std::io::Cursor::new(&data)).unwrap();
    assert_eq!(archive.len(), 7);
    for name in archive.file_names().map(|n| n.unwrap().to_string()).collect::<Vec<_>>() {
        roxmltree::Document::parse(&unzip(&data, &name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    let workbook = unzip(&data, "xl/workbook.xml");
    assert!(workbook.contains(r#"name="Orders 2026""#));
    assert!(workbook.contains(r#"name="Orders 2026 2""#));
    let sheet = unzip(&data, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("<v>1</v>"), "numbers stay numbers");
    assert!(sheet.contains("a &lt; b &amp; &quot;c&quot;"));
    assert!(!unzip(&data, "xl/worksheets/sheet2.xml").contains('\u{1}'));
}
