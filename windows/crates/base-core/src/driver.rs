//! The `Driver` protocol and `runAsUnit` from Model.swift.

use std::sync::Arc;

use crate::dialect::{ChangeSet, Dialect, Transactions};
use crate::model::{
    ColumnInfo, DatabaseError, DatabaseKind, DbObject, DbResult, ForeignKeyInfo, IndexInfo, QueryResult, ResultColumn,
    Row, TableRef,
};

/// Asks the server to stop the running statement. Taken from a driver before a call starts, and safe to call
/// from any thread while the driver is busy on its own.
pub type Canceller = Arc<dyn Fn() + Send + Sync>;

/// Everything the app needs from a database engine. One instance is one open connection and is used from one
/// thread at a time (the app's session thread); only its `Canceller` is used from another.
pub trait Driver: Send {
    fn kind(&self) -> DatabaseKind;
    fn server_version(&self) -> String;
    fn dialect(&self) -> &Dialect;

    /// Runs one or more statements. Results past `row_limit` rows are read and dropped.
    fn execute(&mut self, sql: &str, row_limit: usize) -> DbResult<Vec<QueryResult>>;

    /// Runs what the user typed in the query editor. The same as `execute`, except for engines whose tool has
    /// commands that reach this computer (DuckDB's .shell): those run only from here, never from a file or from
    /// text the app put together.
    fn execute_typed(&mut self, sql: &str, row_limit: usize) -> DbResult<Vec<QueryResult>> {
        self.execute(sql, row_limit)
    }

    /// Writes staged edits as one unit. SQL engines run the dialect's statements; engines whose commands aren't
    /// SQL build them from the values themselves, so a value is never read back as command text.
    fn apply(
        &mut self,
        changes: &ChangeSet,
        table: &TableRef,
        columns: &[ResultColumn],
        primary_key: &[String],
    ) -> DbResult<()> {
        let statements = self.dialect().statements(changes, table, columns, primary_key)?;
        run_as_unit(self, &statements, true)
    }

    /// How to stop a running statement from another thread.
    fn canceller(&self) -> Canceller;
    fn close(&mut self);

    fn databases(&mut self) -> DbResult<Vec<String>>;
    fn current_database(&self) -> Option<String>;
    fn use_database(&mut self, name: &str) -> DbResult<()>;
    /// Schemas (Postgres); empty for engines without them.
    fn schemas(&mut self) -> DbResult<Vec<String>>;
    fn objects(&mut self, schema: Option<&str>) -> DbResult<Vec<DbObject>>;
    fn columns(&mut self, table: &TableRef) -> DbResult<Vec<ColumnInfo>>;
    fn indexes(&mut self, table: &TableRef) -> DbResult<Vec<IndexInfo>>;
    /// The CREATE statement, when the engine can give it.
    fn definition(&mut self, object: &DbObject) -> DbResult<Option<String>>;
    fn foreign_keys(&mut self, table: &TableRef) -> DbResult<Vec<ForeignKeyInfo>>;
    /// A fast row count from the statistics, if the engine keeps one. May be stale.
    fn estimated_count(&mut self, table: &TableRef) -> DbResult<Option<u64>>;
}

/// Runs statements as one unit where the engine can: a transaction (rolled back on any error), one
/// BEGIN … COMMIT script (Snowflake, BigQuery), or one by one (engines without transactions).
/// With `check_found`, an UPDATE or DELETE that matched no row stops it (and rolls back where possible).
pub fn run_as_unit<D: Driver + ?Sized>(driver: &mut D, statements: &[String], check_found: bool) -> DbResult<()> {
    fn run<D: Driver + ?Sized>(driver: &mut D, s: &str, check_found: bool) -> DbResult<()> {
        let results = driver.execute(s, usize::MAX)?;
        if check_found
            && results.last().and_then(|r| r.affected_rows) == Some(0)
            && !s.to_uppercase().starts_with("INSERT")
            && !s.contains(".insertOne(")
        {
            return Err(DatabaseError::new("A row wasn't found any more, so nothing was saved.")
                .with_detail(format!("Someone may have changed or removed it. Refresh and try again.\n\n{s}")));
        }
        Ok(())
    }
    match driver.dialect().transactions() {
        Transactions::Statements { begin } => {
            driver.execute(begin, usize::MAX)?;
            // COMMIT is inside, as in Swift: a COMMIT the server refuses is rolled back too, so no transaction
            // stays open after the user was told nothing was saved.
            let outcome = statements
                .iter()
                .try_for_each(|s| run(driver, s, check_found))
                .and_then(|()| driver.execute("COMMIT", usize::MAX).map(|_| ()));
            match outcome {
                Ok(()) => Ok(()),
                Err(e) => {
                    let _ = driver.execute("ROLLBACK", usize::MAX);
                    Err(e)
                }
            }
        }
        Transactions::Script { begin, commit } => {
            let script: Vec<&str> = std::iter::once(begin)
                .chain(statements.iter().map(String::as_str))
                .chain(std::iter::once(commit))
                .collect();
            driver.execute(&script.join(";\n"), usize::MAX).map(|_| ())
        }
        Transactions::None => statements.iter().try_for_each(|s| run(driver, s, check_found)),
    }
}

/// The first result of a statement that returns rows.
pub fn rows<D: Driver + ?Sized>(driver: &mut D, sql: &str) -> DbResult<Vec<Row>> {
    Ok(driver
        .execute(sql, usize::MAX)?
        .into_iter()
        .find(QueryResult::has_rows)
        .map(|r| r.rows.into_iter().map(Row).collect())
        .unwrap_or_default())
}
