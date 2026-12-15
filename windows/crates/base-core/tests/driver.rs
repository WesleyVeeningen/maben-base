//! `run_as_unit`: staged edits are written as one unit, and a row that has gone stops the save.

use std::sync::Arc;

use base_core::{
    run_as_unit, Canceller, ChangeSet, ColumnInfo, DatabaseKind, DbObject, DbResult, Dialect, Driver, ForeignKeyInfo,
    IndexInfo, QueryResult, ResultColumn, TableRef,
};

struct FakeDriver {
    dialect: Dialect,
    ran: Vec<String>,
    /// Rows each statement reports as changed, by statement text.
    affected: Vec<(String, u64)>,
    /// Statements the server refuses.
    failing: Vec<String>,
}

impl FakeDriver {
    fn new(kind: DatabaseKind) -> Self {
        Self { dialect: Dialect::new(kind), ran: vec![], affected: vec![], failing: vec![] }
    }
}

impl Driver for FakeDriver {
    fn kind(&self) -> DatabaseKind {
        self.dialect.kind
    }
    fn server_version(&self) -> String {
        "fake".into()
    }
    fn dialect(&self) -> &Dialect {
        &self.dialect
    }
    fn execute(&mut self, sql: &str, _row_limit: usize) -> DbResult<Vec<QueryResult>> {
        self.ran.push(sql.to_string());
        if self.failing.iter().any(|f| f == sql) {
            return Err(base_core::DatabaseError::new("database is locked"));
        }
        let n = self.affected.iter().find(|(s, _)| s == sql).map(|(_, n)| *n).unwrap_or(1);
        Ok(vec![QueryResult { affected_rows: Some(n), ..Default::default() }])
    }
    fn canceller(&self) -> Canceller {
        Arc::new(|| {})
    }
    fn close(&mut self) {}
    fn databases(&mut self) -> DbResult<Vec<String>> {
        Ok(vec![])
    }
    fn current_database(&self) -> Option<String> {
        None
    }
    fn use_database(&mut self, _name: &str) -> DbResult<()> {
        Ok(())
    }
    fn schemas(&mut self) -> DbResult<Vec<String>> {
        Ok(vec![])
    }
    fn objects(&mut self, _schema: Option<&str>) -> DbResult<Vec<DbObject>> {
        Ok(vec![])
    }
    fn columns(&mut self, _table: &TableRef) -> DbResult<Vec<ColumnInfo>> {
        Ok(vec![])
    }
    fn indexes(&mut self, _table: &TableRef) -> DbResult<Vec<IndexInfo>> {
        Ok(vec![])
    }
    fn definition(&mut self, _object: &DbObject) -> DbResult<Option<String>> {
        Ok(None)
    }
    fn foreign_keys(&mut self, _table: &TableRef) -> DbResult<Vec<ForeignKeyInfo>> {
        Ok(vec![])
    }
    fn estimated_count(&mut self, _table: &TableRef) -> DbResult<Option<u64>> {
        Ok(None)
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

#[test]
fn run_as_unit_wraps_statements_in_a_transaction() {
    let mut d = FakeDriver::new(DatabaseKind::Postgres);
    run_as_unit(&mut d, &s(&["UPDATE t SET a = 1 WHERE id = 1", "DELETE FROM t WHERE id = 2"]), true).unwrap();
    assert_eq!(d.ran, s(&["BEGIN", "UPDATE t SET a = 1 WHERE id = 1", "DELETE FROM t WHERE id = 2", "COMMIT"]));

    let mut m = FakeDriver::new(DatabaseKind::Mysql);
    run_as_unit(&mut m, &s(&["x"]), false).unwrap();
    assert_eq!(m.ran.first().map(String::as_str), Some("START TRANSACTION"));
}

#[test]
fn run_as_unit_stops_when_an_update_finds_no_row() {
    let mut d = FakeDriver::new(DatabaseKind::Postgres);
    d.affected.push(("DELETE FROM t WHERE id = 2".into(), 0));
    let err = run_as_unit(
        &mut d,
        &s(&["UPDATE t SET a = 1 WHERE id = 1", "DELETE FROM t WHERE id = 2", "UPDATE t SET b = 2 WHERE id = 3"]),
        true,
    )
    .unwrap_err();
    assert_eq!(err.message, "A row wasn't found any more, so nothing was saved.");
    assert_eq!(
        err.detail.as_deref(),
        Some("Someone may have changed or removed it. Refresh and try again.\n\nDELETE FROM t WHERE id = 2")
    );
    assert_eq!(d.ran.last().map(String::as_str), Some("ROLLBACK"));
    assert!(!d.ran.iter().any(|x| x == "COMMIT" || x.contains("b = 2")));
}

#[test]
fn an_insert_that_affects_no_row_is_not_an_error() {
    let mut d = FakeDriver::new(DatabaseKind::Sqlite);
    d.affected.push(("insert into t default values".into(), 0));
    d.affected.push(("db.t.insertOne({})".into(), 0));
    run_as_unit(&mut d, &s(&["insert into t default values", "db.t.insertOne({})"]), true).unwrap();
    assert_eq!(d.ran.last().map(String::as_str), Some("COMMIT"));
}

#[test]
fn without_the_check_a_missing_row_is_fine() {
    let mut d = FakeDriver::new(DatabaseKind::Postgres);
    d.affected.push(("DELETE FROM t".into(), 0));
    run_as_unit(&mut d, &s(&["DELETE FROM t"]), false).unwrap();
}

#[test]
fn script_engines_send_one_script() {
    let mut d = FakeDriver::new(DatabaseKind::Bigquery);
    run_as_unit(&mut d, &s(&["UPDATE t SET a = 1", "DELETE FROM t"]), true).unwrap();
    assert_eq!(d.ran, s(&["BEGIN TRANSACTION;\nUPDATE t SET a = 1;\nDELETE FROM t;\nCOMMIT TRANSACTION"]));
}

#[test]
fn engines_without_transactions_run_one_by_one() {
    let mut d = FakeDriver::new(DatabaseKind::Redis);
    run_as_unit(&mut d, &s(&["SET a 1", "DEL b"]), true).unwrap();
    assert_eq!(d.ran, s(&["SET a 1", "DEL b"]));
}

#[test]
fn change_set_forgets_an_edit_back_to_the_original() {
    let original = vec![Some("1".to_string()), Some("a".to_string())];
    let mut c = ChangeSet::default();
    c.set(0, 1, Some("b".into()), &original);
    assert_eq!(c.count(), 1);
    assert_eq!(c.value(0, 1), Some(&Some("b".to_string())));
    c.set(0, 1, Some("a".into()), &original);
    assert!(c.is_empty());
    c.delete(3, &original);
    assert_eq!(c.count(), 1);
    c.undelete(3);
    assert!(c.is_empty());
}

#[test]
fn apply_writes_the_edits() {
    // `apply` builds the dialect's statements and runs them as one checked unit.
    let mut d = FakeDriver::new(DatabaseKind::Postgres);
    let mut c = ChangeSet::default();
    c.delete(0, &[Some("1".into())]);
    d.apply(&c, &TableRef::new(None, "t"), &[ResultColumn::new("id", "int4")], &["id".into()]).unwrap();
    assert_eq!(d.ran, s(&["BEGIN", "DELETE FROM \"t\" WHERE \"id\" = '1'", "COMMIT"]));
}

#[test]
fn a_commit_that_fails_is_rolled_back() {
    // SQLite can refuse COMMIT (busy, a deferred foreign key). The transaction must not stay open: the user is told
    // nothing was saved, so nothing may be.
    let mut d = FakeDriver::new(DatabaseKind::Sqlite);
    d.failing.push("COMMIT".into());
    let err = run_as_unit(&mut d, &s(&["UPDATE t SET a = 1 WHERE id = 1"]), true).unwrap_err();
    assert_eq!(err.message, "database is locked");
    assert_eq!(d.ran, s(&["BEGIN", "UPDATE t SET a = 1 WHERE id = 1", "COMMIT", "ROLLBACK"]));
}
