//! SQLText.swift: statements, the read check, CHECK lists. Ported from SQLTextTests (BaseCoreTests.swift),
//! ReadOnlyTests (InjectionTests.swift) and DesignTests.testEnumsFromChecks (ToolsTests.swift).

use base_core::sql_text::{self, check_in_list, quoted_list};
use base_core::{ColumnInfo, DatabaseKind, EditorKind};

fn parts(text: &str) -> Vec<String> {
    sql_text::statements(text).into_iter().map(|s| s.sql).collect()
}

fn is_write(sql: &str, kind: DatabaseKind) -> bool {
    sql_text::is_write(sql, kind)
}

#[test]
fn splits_on_semicolons_outside_quotes_and_comments() {
    let sql = "select 'a;b' as x; -- comment; here\n\
               select \"c;d\" from t /* ; */;\n\
               create function f() returns int as $$ begin return 1; end $$ language plpgsql;\n\
               select `e;f`";
    let parts = parts(sql);
    assert_eq!(parts.len(), 4);
    assert_eq!(parts[0], "select 'a;b' as x");
    assert!(parts[1].starts_with("-- comment; here\nselect \"c;d\""), "{:?}", parts[1]);
    assert!(parts[2].contains("return 1; end $$"));
    assert_eq!(parts[3], "select `e;f`");
}

#[test]
fn drops_empty_and_comment_only_statements() {
    assert_eq!(parts(";; -- nothing\n; select 1;"), ["select 1"]);
}

#[test]
fn statement_at_cursor() {
    let sql = "select 1;\nselect 2;\nselect 3";
    let at = |i: usize| sql_text::statement_at(i, sql).map(|s| s.sql);
    assert_eq!(at(12).as_deref(), Some("select 2"));
    assert_eq!(at(0).as_deref(), Some("select 1"));
    assert_eq!(at(sql.len()).as_deref(), Some("select 3"));
    assert_eq!(sql_text::statement_at(3, " ; "), None);
}

#[test]
fn detects_writes() {
    assert!(is_write("update t set a = 1", DatabaseKind::Postgres));
    assert!(is_write("select 1; DROP TABLE x", DatabaseKind::Postgres));
    assert!(is_write("-- hi\n  delete from t", DatabaseKind::Postgres));
    assert!(is_write("with x as (select 1) delete from t using x", DatabaseKind::Postgres));
    assert!(!is_write("select * from updates", DatabaseKind::Postgres));
    assert!(!is_write("explain select 1", DatabaseKind::Postgres));
}

#[test]
fn only_known_reads_are_reads() {
    let reads = [
        "select 1",
        "SELECT * FROM updates",
        "  -- note\n select 1;",
        "(select 1) union (select 2)",
        "with x as (select 1) select * from x",
        "values (1), (2)",
        "show tables",
        "describe t",
        "explain select 1",
        "EXPLAIN DELETE FROM t",
        "select 'insert into t' as s",
        "select \"delete\" from t",
        "select 1; select 2",
        "begin; select 1; commit",
        "start transaction read only",
        "rollback",
        "table t",
        "",
    ];
    for read in reads {
        assert!(!is_write(read, DatabaseKind::Postgres), "{read}");
    }
    let writes = [
        "insert into t values (1)",
        "update t set a = 1",
        "delete from t",
        "drop table t",
        "truncate t",
        "create table t (a int)",
        "alter table t add b int",
        "CALL do_things()",
        "DO $$ begin delete from t; end $$",
        "EXEC sp_x",
        "EXECUTE p",
        "MERGE INTO t USING s ON (1=1) WHEN MATCHED THEN DELETE",
        "COPY t FROM '/tmp/x'",
        "COPY (select 1) TO PROGRAM 'id'",
        "LOAD DATA INFILE 'x' INTO TABLE t",
        "REPLACE INTO t VALUES (1)",
        "UPSERT INTO t VALUES (1)",
        "VACUUM",
        "REFRESH MATERIALIZED VIEW v",
        "SELECT * INTO copy FROM t",
        "select 1 into outfile '/tmp/x'",
        "with x as (select 1) insert into t select * from x",
        "with d as (delete from t returning *) select * from d",
        "WITH x AS (SELECT 1) UPDATE t SET a = 1",
        "explain analyze delete from t",
        "EXPLAIN (ANALYZE) UPDATE t SET a = 1",
        "explain analyze select f(); drop table t",
        "select 1; drop table t",
        "grant all on t to u",
        "set role admin",
        "lock table t",
        "reindex table t",
        "comment on table t is 'x'",
        "begin; delete from t; commit",
        "something the app has never heard of",
        "select nextval('s'); delete from t",
        "attach database 'x' as y",
        "listen x",
        "prepare p as delete from t",
    ];
    for write in writes {
        assert!(is_write(write, DatabaseKind::Postgres), "{write}");
    }
}

#[test]
fn a_quote_cant_hide_a_second_statement() {
    // Where a backslash escapes the quote the string goes on; where it doesn't, the DELETE is a statement.
    assert!(is_write(r"select 'a\'; delete from t; --'", DatabaseKind::Mysql));
    assert!(is_write(r"select 'a\'; delete from t; --'", DatabaseKind::Postgres));
    assert!(is_write("select 1 /*! ; delete from t */", DatabaseKind::Mysql), "MySQL runs what is in /*! … */");
    assert!(is_write("select 1 --x\n; delete from t", DatabaseKind::Mysql));
    assert!(is_write("select 1 # note\n; delete from t", DatabaseKind::Mysql));
}

#[test]
fn engines_with_their_own_ways_of_writing() {
    assert!(is_write("select 1 exec sp_configure 'x', 1", DatabaseKind::Sqlserver), "no semicolon needed in T-SQL");
    assert!(is_write("select * from t drop table t", DatabaseKind::Sqlserver));
    assert!(!is_write("select [delete], [drop table] from t", DatabaseKind::Sqlserver));
    assert!(!is_write("PRAGMA table_info(t)", DatabaseKind::Sqlite));
    assert!(is_write("PRAGMA journal_mode = DELETE", DatabaseKind::Sqlite));
    assert!(is_write("PRAGMA writable_schema(1)", DatabaseKind::Sqlite));
    assert!(is_write("PRAGMA table_info(t)", DatabaseKind::Postgres));
    assert!(is_write(".shell touch /tmp/x", DatabaseKind::Duckdb));
    assert!(is_write("COPY t TO '/tmp/x.csv'", DatabaseKind::Duckdb));
    assert!(is_write("INSTALL httpfs", DatabaseKind::Duckdb));
    assert!(is_write("ALTER TABLE t DELETE WHERE 1", DatabaseKind::Clickhouse));
    assert!(is_write("HOST touch /tmp/x", DatabaseKind::Oracle));
}

#[test]
fn documents_and_keys_count_as_writes_until_their_check_is_built() {
    // RedisText.isReadOnly and MongoText.isReadOnly arrive in wave 2; until then everything asks first.
    assert!(is_write("GET a", DatabaseKind::Redis));
    assert!(is_write("db.t.find({})", DatabaseKind::Mongodb));
}

#[test]
fn enums_from_checks() {
    // The SQLite-driver and MySQLDriver halves of this test move with sqlite.rs and mysql.rs (wave 2, SQL wire).
    let create = "CREATE TABLE o (id INTEGER PRIMARY KEY, status TEXT CHECK (status IN ('new', 'it''s done')))";
    assert_eq!(check_in_list("status", create), Some(vec!["new".to_string(), "it's done".to_string()]));
    assert_eq!(quoted_list("'a','b''c'"), ["a", "b'c"]);
    let status = ColumnInfo {
        name: "status".into(),
        type_: "TEXT".into(),
        enum_values: check_in_list("status", create),
        ..Default::default()
    };
    assert_eq!(status.editor_kind(), EditorKind::Choice(vec!["new".into(), "it's done".into()]));
    assert_eq!(EditorKind::for_type("timestamp with time zone", None), EditorKind::DateTime);
    assert_eq!(EditorKind::for_type("jsonb", None), EditorKind::Json);
    assert_eq!(EditorKind::for_type("numeric(10,2)", None), EditorKind::Number);
    assert_eq!(EditorKind::for_type("bytea", None), EditorKind::Binary);
}

#[test]
fn check_lists_in_every_quoting() {
    let one = Some(vec!["a".to_string()]);
    assert_eq!(check_in_list("s", "check([s] in('a'))"), one);
    assert_eq!(check_in_list("S", "CHECK ( `s`  IN  ('a') )"), one, "names compare without case");
    assert_eq!(check_in_list("s", "CHECK (\"s\"\nIN ('a'))"), one);
    assert_eq!(check_in_list("s.x", "CHECK (sax IN ('a'))"), None, "the name is matched as it is");
    assert_eq!(check_in_list("s", "CHECK (s IN ())"), None);
    assert_eq!(check_in_list("s", "CHECK (sIN ('a'))"), None);
    assert_eq!(check_in_list("s", "CHECK (t IN ('b')), CHECK (s IN ('a'))"), one);
    assert_eq!(quoted_list(r"'a\'b', x 'c'"), ["a'b", "c"]);
}

#[test]
fn non_ascii_text_splits_lexes_and_formats() {
    let text = "select '😀;ü' ; select \"עברית\" -- é;\n; select 'e\u{301}'";
    let statements = sql_text::statements(text);
    assert_eq!(statements.len(), 3);
    for s in &statements {
        assert_eq!(text[s.range.clone()].trim(), s.sql);
    }
    assert_eq!(statements[0].sql, "select '😀;ü'");
    assert!(!is_write(text, DatabaseKind::Postgres));
}
