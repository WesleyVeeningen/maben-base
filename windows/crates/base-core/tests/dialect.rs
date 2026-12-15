//! Dialect.swift: quoting, literals, pages, filters and the SQL for staged edits. Ported from DialectTests
//! (BaseCoreTests.swift) and LiteralTests (InjectionTests.swift).

use std::collections::{BTreeMap, HashMap};

use base_core::{ChangeSet, DatabaseKind, Dialect, Filter, FilterOp, Insert, ResultColumn, TableRef};

fn pg() -> Dialect {
    Dialect::new(DatabaseKind::Postgres)
}

fn my() -> Dialect {
    Dialect::new(DatabaseKind::Mysql)
}

fn d(kind: DatabaseKind) -> Dialect {
    Dialect::new(kind)
}

/// Unicode general category Cc, or a line or paragraph separator: what SQL*Plus could read as a line break.
fn has_control(text: &str) -> bool {
    text.chars().any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
}

// MARK: Quoting and literals

#[test]
fn quoting_and_literals() {
    assert_eq!(pg().quote("we\"ird"), "\"we\"\"ird\"");
    assert_eq!(my().quote("we`ird"), "`we``ird`");
    // With a backslash, Postgres gets E'…', which reads the same whatever standard_conforming_strings is.
    assert_eq!(pg().literal("it's \\ fine"), "E'it''s \\\\ fine'");
    assert_eq!(pg().literal("it's fine"), "'it''s fine'");
    assert_eq!(my().literal("it's \\ fine"), "'it''s \\\\ fine'");
    assert_eq!(pg().literal_typed(None, false, None), "NULL");
    assert_eq!(pg().literal_typed(Some("\\xdeadbeef"), true, None), "E'\\\\xdeadbeef'");
    assert_eq!(my().literal_typed(Some("0xDEADBEEF"), true, None), "X'DEADBEEF'");
    assert_eq!(my().literal_typed(Some("not hex"), true, None), "'not hex'");
    assert_eq!(pg().qualified(&TableRef::new(Some("public".into()), "users")), "\"public\".\"users\"");
}

#[test]
fn a_backslash_cant_take_the_closing_quote_with_it() {
    // The value a hostile row would hold to break out of its string where a backslash is an escape.
    let hostile = r"x\'; DROP TABLE users; --";
    for kind in [DatabaseKind::Snowflake, DatabaseKind::Mysql, DatabaseKind::Clickhouse] {
        assert_eq!(d(kind).literal(hostile), r"'x\\''; DROP TABLE users; --'", "{kind:?}");
        assert_eq!(d(kind).literal("ends in \\"), r"'ends in \\'", "{kind:?}");
    }
    assert_eq!(d(DatabaseKind::Bigquery).literal(hostile), r"'x\\\'; DROP TABLE users; --'");
    // Postgres: E'…' reads the same whether standard_conforming_strings is on or off.
    assert_eq!(pg().literal(hostile), r"E'x\\''; DROP TABLE users; --'");
    assert_eq!(pg().literal("plain 'text'"), "'plain ''text'''");
    assert_eq!(pg().literal_typed(Some("\\xdeadbeef"), true, None), r"E'\\xdeadbeef'");
    // Where a backslash is only a backslash, it stays one.
    for kind in [DatabaseKind::Sqlite, DatabaseKind::Duckdb, DatabaseKind::Cassandra, DatabaseKind::Sqlserver] {
        assert!(d(kind).literal(hostile).ends_with(r"'x\''; DROP TABLE users; --'"), "{kind:?}");
    }
}

#[test]
fn backtick_names_cant_end_early() {
    assert_eq!(d(DatabaseKind::Clickhouse).quote("a\\"), "`a\\\\`");
    assert_eq!(d(DatabaseKind::Clickhouse).quote("a`; DROP TABLE t; --"), "`a\\`; DROP TABLE t; --`");
    assert_eq!(d(DatabaseKind::Bigquery).quote("a\\`b"), "`a\\\\\\`b`");
    assert_eq!(my().quote("a`b\\"), "`a``b\\`", "MySQL doubles the backtick and has no escapes in names");
}

#[test]
fn oracle_values_never_put_a_line_of_their_own_in_front_of_sql_plus() {
    // The literal half of the Swift test; OracleText.check arrives with oracle.rs (wave 2, Tools and SSH).
    let o = d(DatabaseKind::Oracle);
    assert_eq!(o.literal("it's"), "'it''s'");
    assert_eq!(o.literal(""), "''");
    assert_eq!(o.literal("a\nHOST touch /tmp/x\n"), "'a' || CHR(10) || 'HOST touch /tmp/x' || CHR(10)");
    assert_eq!(o.literal("a\r\n!id"), "'a' || CHR(13) || CHR(10) || '!id'");
    assert_eq!(o.literal("a\u{2028}@evil.sql"), "'a' || UNISTR('\\2028') || '@evil.sql'");
    assert_eq!(o.literal("x\u{85}."), "'x' || UNISTR('\\0085') || '.'");
    for hostile in ["x\nHOST id", "x\r!id", "x\u{0B}@f", "x\u{0C}/", "x\u{85}.", "x\u{2029}#HOST id", "tab\tand\0nul"] {
        assert!(!has_control(&o.literal(hostile)), "{hostile:?}");
    }
}

#[test]
fn my_sql_accounts_are_quoted_part_by_part() {
    // Admin.mysqlAccount is the two MySQL literals joined by @. The Admin statements built on it move with
    // admin.rs (wave 2, SQL wire), which ports the rest of this test.
    let account = |name: &str, host: &str| {
        format!("{}@{}", my().literal(name), my().literal(if host.is_empty() { "%" } else { host }))
    };
    assert_eq!(account("app", "%"), "'app'@'%'");
    assert_eq!(account("app", ""), "'app'@'%'");
    assert_eq!(account("a'@'%' IDENTIFIED BY 'x' -- ", "h\\"), r"'a''@''%'' IDENTIFIED BY ''x'' -- '@'h\\'");
    assert_eq!(account("o'brien", "10.0.0.%"), "'o''brien'@'10.0.0.%'");
}

#[test]
fn strict_engines_get_bare_numbers() {
    let bq = d(DatabaseKind::Bigquery);
    assert!(bq.strict_types());
    assert!(!pg().strict_types());
    assert_eq!(bq.literal_typed(Some(" 42 "), false, Some("INTEGER")), "42");
    assert_eq!(bq.literal_typed(Some("4x"), false, Some("INTEGER")), "'4x'");
    assert_eq!(bq.literal_typed(Some("TRUE"), false, Some("BOOL")), "true");
    let ts = d(DatabaseKind::Sqlserver);
    assert_eq!(ts.literal_typed(Some("true"), false, Some("bit")), "N'true'", "bit isn't a boolean type name");
    assert_eq!(ts.literal_typed(Some("True"), false, Some("boolean")), "1");
    assert_eq!(ts.literal_typed(Some("12.5"), false, Some("decimal(9,2)")), "12.5");
    assert_eq!(ts.literal_typed(Some("x"), false, Some("nvarchar")), "N'x'");
    let cql = d(DatabaseKind::Cassandra);
    let uuid = "123e4567-E89B-12d3-a456-426614174000";
    assert_eq!(cql.literal_typed(Some(uuid), false, Some("uuid")), uuid);
    assert_eq!(
        cql.literal_typed(Some("123e4567e89b12d3a456426614174000"), false, Some("uuid")),
        "'123e4567e89b12d3a456426614174000'"
    );
    assert_eq!(cql.literal_typed(Some("[1, 2]"), false, Some("list<int>")), "[1, 2]");
    assert_eq!(cql.literal_typed(Some("1, 2"), false, Some("list<int>")), "'1, 2'");
    assert_eq!(cql.literal_typed(Some("0x0aFF"), true, Some("blob")), "0x0aFF");
    // Postgres casts a quoted string itself, so numbers stay quoted.
    assert_eq!(pg().literal_typed(Some("42"), false, Some("int4")), "'42'");
    // Swift's Double(String) also reads hex floats and inf.
    assert_eq!(bq.literal_typed(Some("0x1p3"), false, Some("FLOAT")), "0x1p3");
    assert_eq!(bq.literal_typed(Some("inf"), false, Some("FLOAT")), "inf");
}

#[test]
fn binary_literals_for_each_family() {
    let cases = [
        (DatabaseKind::Postgres, "E'\\\\xABCD'"),
        (DatabaseKind::Sqlserver, "0xABCD"),
        (DatabaseKind::Cassandra, "0xABCD"),
        (DatabaseKind::Oracle, "HEXTORAW('ABCD')"),
        (DatabaseKind::Snowflake, "TO_BINARY('ABCD', 'HEX')"),
        (DatabaseKind::Bigquery, "FROM_HEX('ABCD')"),
        (DatabaseKind::Clickhouse, "unhex('ABCD')"),
        (DatabaseKind::Duckdb, "from_hex('ABCD')"),
        (DatabaseKind::Sqlite, "X'ABCD'"),
        (DatabaseKind::Mysql, "X'ABCD'"),
    ];
    for (kind, want) in cases {
        assert_eq!(d(kind).literal_typed(Some("\\xABCD"), true, None), want, "{kind:?}");
    }
    assert_eq!(Dialect::hex_digits("0Xab"), Some("ab".to_string()));
    assert_eq!(Dialect::hex_digits("0xabc"), None, "odd length");
    assert_eq!(Dialect::hex_digits("abcd"), None, "no prefix");
    assert_eq!(Dialect::hex_digits("0x"), Some(String::new()));
    assert_eq!(Dialect::hex_digits("0xＡＢ"), Some("ＡＢ".to_string()), "Swift's isHexDigit takes fullwidth digits");
}

// MARK: Pages, counts and filters

fn no_types() -> HashMap<String, String> {
    HashMap::new()
}

fn t(name: &str) -> TableRef {
    TableRef::new(None, name)
}

#[test]
fn filters() {
    assert_eq!(
        pg().where_clause(&[Filter::new("name", FilterOp::Contains, "50%")], &no_types()).as_deref(),
        Some("\"name\"::text ILIKE E'%50\\\\%%' ESCAPE E'\\\\'")
    );
    assert_eq!(
        my().where_clause(&[Filter::new("id", FilterOp::In, "1, 2")], &no_types()).as_deref(),
        Some("`id` IN ('1', '2')")
    );
    let mut off = Filter::new("x", FilterOp::IsNull, "");
    off.enabled = false;
    assert_eq!(pg().where_clause(&[off], &no_types()), None);
    assert_eq!(
        pg().where_clause(
            &[Filter::new("", FilterOp::Sql, "a > 1"), Filter::new("b", FilterOp::IsNotNull, "")],
            &no_types()
        )
        .as_deref(),
        Some("(a > 1) AND \"b\" IS NOT NULL")
    );
}

#[test]
fn page_query() {
    assert_eq!(
        pg().select_page(
            &TableRef::new(Some("s".into()), "t"),
            Some("\"a\" = '1'"),
            &[("a".to_string(), false)],
            300,
            600
        ),
        "SELECT * FROM \"s\".\"t\" WHERE \"a\" = '1' ORDER BY \"a\" DESC LIMIT 300 OFFSET 600"
    );
}

#[test]
fn the_like_escape_is_written_the_way_the_engine_reads_it() {
    let f = [Filter::new("name", FilterOp::Contains, "50%")];
    assert_eq!(
        d(DatabaseKind::Postgres).where_clause(&f, &no_types()).as_deref(),
        Some(r#""name"::text ILIKE E'%50\\%%' ESCAPE E'\\'"#)
    );
    assert!(d(DatabaseKind::Snowflake).where_clause(&f, &no_types()).unwrap().ends_with(r"ESCAPE '\\'"));
    assert!(d(DatabaseKind::Sqlite).where_clause(&f, &no_types()).unwrap().ends_with(r"ESCAPE '\'"));
}

#[test]
fn pages_for_each_family() {
    let none: [(String, bool); 0] = [];
    assert_eq!(
        d(DatabaseKind::Sqlserver).select_page(&t("t"), None, &none, 10, 0),
        "SELECT * FROM [t] ORDER BY (SELECT NULL) OFFSET 0 ROWS FETCH NEXT 10 ROWS ONLY"
    );
    assert_eq!(
        d(DatabaseKind::Oracle).select_page(&t("t"), Some(""), &none, 10, 5),
        "SELECT * FROM \"t\" OFFSET 5 ROWS FETCH NEXT 10 ROWS ONLY"
    );
    // CQL: no OFFSET and no ORDER BY outside clustering columns.
    assert_eq!(
        d(DatabaseKind::Cassandra).select_page(&t("t"), Some("x"), &[("a".to_string(), true)], 10, 20),
        "/* skip 20 */ SELECT * FROM \"t\" WHERE x LIMIT 30 ALLOW FILTERING"
    );
    assert_eq!(d(DatabaseKind::Sqlite).select_page(&t("t"), None, &none, 10, 0), "SELECT * FROM \"t\" LIMIT 10");
    assert_eq!(
        d(DatabaseKind::Cassandra).count(&t("t"), Some("x")),
        "SELECT COUNT(*) FROM \"t\" WHERE x ALLOW FILTERING"
    );
    assert_eq!(my().count(&t("t"), Some("")), "SELECT COUNT(*) FROM `t`");
}

#[test]
fn conditions_for_each_operator() {
    let c = |op: FilterOp, v: &str| my().condition(&Filter::new("c", op, v), None);
    assert_eq!(c(FilterOp::NotEquals, "1").as_deref(), Some("`c` <> '1'"));
    assert_eq!(c(FilterOp::LessOrEqual, "1").as_deref(), Some("`c` <= '1'"));
    assert_eq!(c(FilterOp::NotContains, "a_b").as_deref(), Some("CAST(`c` AS CHAR) NOT LIKE '%a\\\\_b%'"));
    assert_eq!(c(FilterOp::StartsWith, "x").as_deref(), Some("CAST(`c` AS CHAR) LIKE 'x%'"));
    assert_eq!(c(FilterOp::In, " , ,").as_deref(), Some("`c` IN ('', '')"));
    assert_eq!(c(FilterOp::In, ",,"), None);
    assert_eq!(c(FilterOp::Sql, " \n "), None);
    assert_eq!(my().condition(&Filter::new(Filter::ANY_COLUMN, FilterOp::Equals, "1"), None), None);
    assert_eq!(my().condition(&Filter::new("", FilterOp::Equals, "1"), None), None);
    // Oracle and BigQuery LIKE care about case, so both sides go upper case.
    assert_eq!(
        d(DatabaseKind::Oracle).condition(&Filter::new("c", FilterOp::EndsWith, "x"), None).as_deref(),
        Some("UPPER(TO_CHAR(\"c\")) LIKE UPPER('%x') ESCAPE '\\'")
    );
    // Strict engines get the column's type.
    let mut types = HashMap::new();
    types.insert("n".to_string(), "integer".to_string());
    assert_eq!(
        d(DatabaseKind::Clickhouse).where_clause(&[Filter::new("n", FilterOp::Greater, "5")], &types).as_deref(),
        Some("`n` > 5")
    );
}

#[test]
fn rows_as_insert_statements() {
    let columns = [ResultColumn::new("id", "int4"), ResultColumn::binary("data", "bytea")];
    assert_eq!(
        pg().insert_statements(&t("t"), &columns, &[vec![Some("1".into()), Some("\\x00ff".into())], vec![None, None]]),
        [
            "INSERT INTO \"t\" (\"id\", \"data\") VALUES ('1', E'\\\\x00ff');",
            "INSERT INTO \"t\" (\"id\", \"data\") VALUES (NULL, NULL);"
        ]
    );
}

// MARK: Staged edits

fn row(values: &[&str]) -> Vec<Option<String>> {
    values.iter().map(|v| Some(v.to_string())).collect()
}

fn keys(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

#[test]
fn change_set_statements() {
    let columns = [ResultColumn::new("id", "int4"), ResultColumn::new("name", "text")];
    let mut changes = ChangeSet::default();
    changes.set(0, 1, Some("Ann".into()), &row(&["1", "Anne"]));
    changes.set(1, 1, None, &row(&["2", "Bob"]));
    changes.delete(2, &row(&["3", "Cy"]));
    changes.inserts.push(Insert::new(BTreeMap::from([(1, Some("Dee".to_string()))])));
    changes.inserts.push(Insert::new(BTreeMap::new()));
    let sql =
        pg().statements(&changes, &TableRef::new(Some("public".into()), "people"), &columns, &keys(&["id"])).unwrap();
    assert_eq!(
        sql,
        [
            "DELETE FROM \"public\".\"people\" WHERE \"id\" = '3'",
            "UPDATE \"public\".\"people\" SET \"name\" = 'Ann' WHERE \"id\" = '1'",
            "UPDATE \"public\".\"people\" SET \"name\" = NULL WHERE \"id\" = '2'",
            "INSERT INTO \"public\".\"people\" (\"name\") VALUES ('Dee')",
            "INSERT INTO \"public\".\"people\" DEFAULT VALUES",
        ]
    );
}

#[test]
fn editing_back_to_original_clears_the_change() {
    let mut changes = ChangeSet::default();
    changes.set(0, 1, Some("x".into()), &row(&["1", "a"]));
    changes.set(0, 1, Some("a".into()), &row(&["1", "a"]));
    assert!(changes.is_empty());
}

#[test]
fn refuses_updates_without_primary_key() {
    let mut changes = ChangeSet::default();
    changes.set(0, 0, Some("x".into()), &row(&["a"]));
    assert!(pg().statements(&changes, &t("t"), &[ResultColumn::new("a", "text")], &[]).is_err());
    // A key column that isn't in the result is as good as none.
    assert!(pg().statements(&changes, &t("t"), &[ResultColumn::new("a", "text")], &keys(&["id"])).is_err());
}

#[test]
fn a_short_original_row_is_refused() {
    // A row narrower than the result can't say what its key was: no "IS NULL" guess, no panic.
    let columns = [ResultColumn::new("id", "int4"), ResultColumn::new("name", "text")];
    let mut changes = ChangeSet::default();
    changes.delete(0, &row(&["1"]));
    assert!(pg().statements(&changes, &t("t"), &columns, &keys(&["name"])).is_err());
    // An edit or insert of a column the result doesn't have is refused too.
    let mut changes = ChangeSet::default();
    changes.set(0, 5, Some("x".into()), &row(&["1", "a"]));
    assert!(pg().statements(&changes, &t("t"), &columns, &keys(&["id"])).is_err());
    let mut changes = ChangeSet::default();
    changes.inserts.push(Insert::new(BTreeMap::from([(2, Some("x".to_string()))])));
    assert!(pg().statements(&changes, &t("t"), &columns, &[]).is_err());
}

#[test]
fn click_house_edits_are_mutations() {
    let columns = [ResultColumn::new("id", "UInt64"), ResultColumn::new("name", "String")];
    let mut changes = ChangeSet::default();
    changes.delete(0, &row(&["1", "a"]));
    changes.set(1, 1, Some("x".into()), &row(&["2", "b"]));
    assert_eq!(
        d(DatabaseKind::Clickhouse).statements(&changes, &t("t"), &columns, &keys(&["id"])).unwrap(),
        [
            "ALTER TABLE `t` DELETE WHERE `id` = '1' SETTINGS mutations_sync = 2",
            "ALTER TABLE `t` UPDATE `name` = 'x' WHERE `id` = '2' SETTINGS mutations_sync = 2",
        ]
    );
}

#[test]
fn a_deleted_row_isnt_also_updated() {
    let columns = [ResultColumn::new("id", "int4"), ResultColumn::new("name", "text")];
    let mut changes = ChangeSet::default();
    changes.set(0, 1, Some("x".into()), &row(&["1", "a"]));
    changes.delete(0, &row(&["1", "a"]));
    assert_eq!(
        pg().statements(&changes, &t("t"), &columns, &keys(&["id"])).unwrap(),
        ["DELETE FROM \"t\" WHERE \"id\" = '1'"]
    );
    // A NULL key is found with IS NULL.
    let mut changes = ChangeSet::default();
    changes.delete(0, &[None, Some("a".into())]);
    assert_eq!(
        pg().statements(&changes, &t("t"), &columns, &keys(&["id"])).unwrap(),
        ["DELETE FROM \"t\" WHERE \"id\" IS NULL"]
    );
}

#[test]
fn my_sql_inserts_an_empty_row_with_empty_lists() {
    let mut changes = ChangeSet::default();
    changes.inserts.push(Insert::new(BTreeMap::new()));
    assert_eq!(my().statements(&changes, &t("t"), &[], &[]).unwrap(), ["INSERT INTO `t` () VALUES ()"]);
}

#[test]
fn documents_and_keys_are_not_built_yet() {
    let mut changes = ChangeSet::default();
    changes.inserts.push(Insert::new(BTreeMap::new()));
    for kind in [DatabaseKind::Mongodb, DatabaseKind::Redis] {
        let err = d(kind).statements(&changes, &t("t"), &[], &[]).unwrap_err();
        assert!(err.message.contains("isn't in the Windows version yet"), "{}", err.message);
    }
}
