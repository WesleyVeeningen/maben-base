//! Design.swift: a table's structure as an editable draft: columns, primary key, indexes and foreign keys.
//! Compare a draft with the original to get the ALTER statements, or turn a new one into CREATE TABLE.

use std::collections::{HashMap, HashSet};

use crate::dialect::{next_id, parses_as_double, Dialect};
use crate::model::{ColumnInfo, DatabaseError, DatabaseKind, DbResult, Family, ForeignKeyInfo, IndexInfo, TableRef};

/// A column of the draft (Swift's `TableDesign.Column`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DesignColumn {
    pub id: u64,
    /// The name in the database; `None` for a column that's being added.
    pub original: Option<String>,
    pub name: String,
    pub type_: String,
    pub nullable: bool,
    /// A SQL expression, as typed: 'text', 42, now(). Empty means no default.
    pub default_value: String,
    pub comment: String,
    pub primary_key: bool,
    /// Kept as it is: auto_increment (MySQL) or identity (Postgres).
    pub extra: String,
}

impl DesignColumn {
    /// A nullable column without default, comment or key.
    pub fn new(name: impl Into<String>, type_: impl Into<String>) -> Self {
        Self {
            id: next_id(),
            original: None,
            name: name.into(),
            type_: type_.into(),
            nullable: true,
            default_value: String::new(),
            comment: String::new(),
            primary_key: false,
            extra: String::new(),
        }
    }

    pub fn with_original(mut self, original: impl Into<String>) -> Self {
        self.original = Some(original.into());
        self
    }

    pub fn not_null(mut self) -> Self {
        self.nullable = false;
        self
    }

    pub fn primary(mut self) -> Self {
        self.primary_key = true;
        self
    }

    pub fn with_default(mut self, expression: impl Into<String>) -> Self {
        self.default_value = expression.into();
        self
    }

    pub fn with_comment(mut self, comment: impl Into<String>) -> Self {
        self.comment = comment.into();
        self
    }

    pub fn with_extra(mut self, extra: impl Into<String>) -> Self {
        self.extra = extra.into();
        self
    }
}

/// An index of the draft (Swift's `TableDesign.Index`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DesignIndex {
    pub id: u64,
    pub original: Option<String>,
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    /// Postgres: the index belongs to a UNIQUE constraint and is dropped through it.
    pub is_constraint: bool,
}

impl DesignIndex {
    pub fn new(name: impl Into<String>, columns: &[&str]) -> Self {
        Self {
            id: next_id(),
            original: None,
            name: name.into(),
            columns: columns.iter().map(|c| c.to_string()).collect(),
            unique: false,
            is_constraint: false,
        }
    }

    pub fn with_original(mut self, original: impl Into<String>) -> Self {
        self.original = Some(original.into());
        self
    }

    pub fn unique(mut self) -> Self {
        self.unique = true;
        self
    }

    pub fn constraint(mut self) -> Self {
        self.is_constraint = true;
        self
    }
}

/// A foreign key of the draft (Swift's `TableDesign.ForeignKey`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DesignForeignKey {
    pub id: u64,
    pub original: Option<String>,
    pub name: String,
    pub columns: Vec<String>,
    pub ref_table: String,
    pub ref_schema: Option<String>,
    pub ref_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
}

impl DesignForeignKey {
    /// A key with NO ACTION on update and delete.
    pub fn new(name: impl Into<String>, columns: &[&str], ref_table: impl Into<String>, ref_columns: &[&str]) -> Self {
        Self {
            id: next_id(),
            original: None,
            name: name.into(),
            columns: columns.iter().map(|c| c.to_string()).collect(),
            ref_table: ref_table.into(),
            ref_schema: None,
            ref_columns: ref_columns.iter().map(|c| c.to_string()).collect(),
            on_update: "NO ACTION".into(),
            on_delete: "NO ACTION".into(),
        }
    }

    pub fn with_original(mut self, original: impl Into<String>) -> Self {
        self.original = Some(original.into());
        self
    }

    pub fn with_ref_schema(mut self, schema: impl Into<String>) -> Self {
        self.ref_schema = Some(schema.into());
        self
    }

    pub fn on_update(mut self, action: impl Into<String>) -> Self {
        self.on_update = action.into();
        self
    }

    pub fn on_delete(mut self, action: impl Into<String>) -> Self {
        self.on_delete = action.into();
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDesign {
    pub table: TableRef,
    pub columns: Vec<DesignColumn>,
    pub indexes: Vec<DesignIndex>,
    pub foreign_keys: Vec<DesignForeignKey>,
    /// The primary key constraint's name (Postgres needs it to drop the key).
    pub primary_key_name: Option<String>,
}

impl TableDesign {
    pub fn new(table: TableRef, columns: Vec<DesignColumn>) -> Self {
        Self { table, columns, indexes: vec![], foreign_keys: vec![], primary_key_name: None }
    }

    /// The design of an existing table, as the driver describes it.
    pub fn from_info(
        table: TableRef,
        kind: DatabaseKind,
        columns: &[ColumnInfo],
        indexes: &[IndexInfo],
        foreign_keys: &[ForeignKeyInfo],
    ) -> Self {
        let columns = columns
            .iter()
            .map(|c| DesignColumn {
                original: Some(c.name.clone()),
                nullable: c.nullable,
                default_value: Self::default_expression(c.default_value.as_deref(), kind, c.extra.as_deref()),
                comment: c.comment.clone().unwrap_or_default(),
                primary_key: c.is_primary_key,
                extra: c.extra.clone().unwrap_or_default(),
                ..DesignColumn::new(c.name.clone(), c.type_.clone())
            })
            .collect();
        let design_indexes = indexes
            .iter()
            .filter(|i| !i.primary)
            .map(|i| DesignIndex {
                original: Some(i.name.clone()),
                columns: i.columns.clone(),
                unique: i.unique,
                is_constraint: i.is_constraint,
                ..DesignIndex::new(i.name.clone(), &[])
            })
            .collect();
        let foreign_keys = foreign_keys
            .iter()
            .map(|f| DesignForeignKey {
                original: Some(f.name.clone()),
                columns: f.columns.clone(),
                ref_schema: f.ref_schema.clone(),
                ref_columns: f.ref_columns.clone(),
                on_update: f.on_update.clone(),
                on_delete: f.on_delete.clone(),
                ..DesignForeignKey::new(f.name.clone(), &[], f.ref_table.clone(), &[])
            })
            .collect();
        Self {
            table,
            columns,
            indexes: design_indexes,
            foreign_keys,
            primary_key_name: indexes.iter().find(|i| i.primary).map(|i| i.name.clone()),
        }
    }

    /// A new table with an id column, ready to fill in (Swift's `TableDesign.new(table:kind:)`).
    pub fn new_table(table: TableRef, kind: DatabaseKind) -> Self {
        let id = match kind.family() {
            Family::Postgres => DesignColumn::new("id", "bigserial"),
            Family::Duckdb => DesignColumn::new("id", "bigint"),
            Family::Mysql => DesignColumn::new("id", "bigint").with_extra("auto_increment"),
            _ => DesignColumn::new("id", "integer"),
        };
        Self::new(table, vec![id.not_null().primary()])
    }

    /// MySQL lists defaults as bare values ("abc", CURRENT_TIMESTAMP); the others as expressions.
    fn default_expression(value: Option<&str>, kind: DatabaseKind, extra: Option<&str>) -> String {
        let Some(value) = value else { return String::new() };
        if kind != DatabaseKind::Mysql || parses_as_double(value) {
            return value.to_string();
        }
        let upper = value.to_uppercase();
        if upper.starts_with("CURRENT_TIMESTAMP") || upper == "NULL" || upper.starts_with("NOW(") {
            return value.to_string();
        }
        if extra.is_some_and(|e| e.to_uppercase().contains("DEFAULT_GENERATED")) {
            return if value.starts_with('(') { value.to_string() } else { format!("({value})") };
        }
        Dialect::new(DatabaseKind::Mysql).literal(value)
    }

    pub fn primary_key(&self) -> Vec<String> {
        self.columns.iter().filter(|c| c.primary_key).map(|c| c.name.clone()).collect()
    }

    /// Renames a column and every index and foreign key that uses it.
    pub fn rename_column(&mut self, id: u64, new_name: &str) {
        let Some(column) = self.columns.iter_mut().find(|c| c.id == id) else { return };
        let old = std::mem::replace(&mut column.name, new_name.to_string());
        let rename = |columns: &mut Vec<String>| {
            for c in columns.iter_mut().filter(|c| **c == old) {
                *c = new_name.to_string();
            }
        };
        self.indexes.iter_mut().for_each(|i| rename(&mut i.columns));
        self.foreign_keys.iter_mut().for_each(|f| rename(&mut f.columns));
    }

    /// Problems that stop the statements from being built.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if crate::dialect::trim_spaces(&self.table.name).is_empty() {
            out.push("The table needs a name.".to_string());
        }
        if self.columns.is_empty() {
            out.push("A table needs at least one column.".to_string());
        }
        let mut seen = HashSet::new();
        for c in &self.columns {
            if crate::dialect::trim_spaces(&c.name).is_empty() {
                out.push("Every column needs a name.".to_string());
                break;
            }
            if crate::dialect::trim_spaces(&c.type_).is_empty() {
                out.push(format!("{} needs a type.", c.name));
            }
            if !seen.insert(c.name.to_lowercase()) {
                out.push(format!("There are two columns called {}.", c.name));
            }
        }
        let names: HashSet<&str> = self.columns.iter().map(|c| c.name.as_str()).collect();
        for i in &self.indexes {
            if i.name.is_empty() {
                out.push("Every index needs a name.".to_string());
            }
            if i.columns.is_empty() {
                out.push(format!("Index {} has no columns.", i.name));
            }
            for c in i.columns.iter().filter(|c| !names.contains(c.as_str())) {
                out.push(format!("Index {} uses {c}, which isn't a column.", i.name));
            }
        }
        for f in &self.foreign_keys {
            if f.name.is_empty() {
                out.push("Every foreign key needs a name.".to_string());
            }
            if f.columns.is_empty() || f.ref_table.is_empty() || f.ref_columns.is_empty() {
                out.push(format!("Foreign key {} isn't complete.", f.name));
            }
            if f.columns.len() != f.ref_columns.len() {
                out.push(format!("Foreign key {} needs as many columns on both sides.", f.name));
            }
            for c in f.columns.iter().filter(|c| !names.contains(c.as_str())) {
                out.push(format!("Foreign key {} uses {c}, which isn't a column.", f.name));
            }
        }
        out
    }
}

/// Original name → new name for every column that has one.
fn renames(draft: &TableDesign) -> HashMap<&str, &str> {
    draft.columns.iter().filter_map(|c| c.original.as_deref().map(|o| (o, c.name.as_str()))).collect()
}

fn mapped(renamed: &HashMap<&str, &str>, columns: &[String]) -> Vec<String> {
    columns.iter().map(|c| renamed.get(c.as_str()).map_or_else(|| c.clone(), |n| n.to_string())).collect()
}

/// `now` against `was`, with `was`'s columns passed through the renames.
fn same_foreign_key(now: &DesignForeignKey, was: &DesignForeignKey, renamed: &HashMap<&str, &str>) -> bool {
    now.name == was.name
        && now.columns == mapped(renamed, &was.columns)
        && now.ref_table == was.ref_table
        && now.ref_schema == was.ref_schema
        && now.ref_columns == was.ref_columns
        && now.on_update == was.on_update
        && now.on_delete == was.on_delete
}

impl Dialect {
    /// The engines the structure editor writes for, by the SQL they share: libSQL and D1 are SQLite; DuckDB
    /// follows Postgres.
    fn design_kind(&self) -> DatabaseKind {
        match self.family() {
            Family::Sqlite => DatabaseKind::Sqlite,
            Family::Mysql => DatabaseKind::Mysql,
            _ => DatabaseKind::Postgres,
        }
    }

    fn quoted_list(&self, columns: &[String]) -> String {
        columns.iter().map(|c| self.quote(c)).collect::<Vec<_>>().join(", ")
    }

    /// The statements that turn `original` into `draft`, or create `draft` when there's no original.
    /// Postgres and SQLite run them in one transaction; MySQL commits each DDL statement itself.
    pub fn design_statements(&self, original: Option<&TableDesign>, draft: &TableDesign) -> DbResult<Vec<String>> {
        if !self.supports_design() {
            return Err(DatabaseError::new(format!(
                "Changing structure isn't available for {} here; use SQL in a query tab.",
                self.kind.title()
            )));
        }
        let problems = draft.problems();
        if !problems.is_empty() {
            return Err(DatabaseError::new(problems.join("\n")));
        }
        let Some(original) = original else { return Ok(self.create_statements(draft)) };
        let kind = self.design_kind();
        if kind == DatabaseKind::Sqlite && sqlite_needs_rebuild(original, draft) {
            return Ok(self.sqlite_rebuild(original, draft));
        }

        let t = self.qualified(&draft.table);
        let mut out = Vec::new();
        let original_columns: HashMap<&str, &DesignColumn> =
            original.columns.iter().filter_map(|c| c.original.as_deref().map(|o| (o, c))).collect();
        let draft_originals: HashSet<&str> = draft.columns.iter().filter_map(|c| c.original.as_deref()).collect();
        // Renamed columns: the database carries renames into indexes and keys itself.
        let renamed = renames(draft);
        let pk_changed = mapped(&renamed, &original.primary_key()) != draft.primary_key();
        let schema_prefix = draft.table.schema.as_ref().map_or(String::new(), |s| self.quote(s) + ".");

        // 1. Drop foreign keys and indexes that went away or changed.
        let fk_by_original: HashMap<&str, &DesignForeignKey> =
            draft.foreign_keys.iter().filter_map(|f| f.original.as_deref().map(|o| (o, f))).collect();
        for f in &original.foreign_keys {
            let Some(name) = f.original.as_deref() else { continue };
            if fk_by_original.get(name).is_some_and(|now| same_foreign_key(now, f, &renamed)) {
                continue;
            }
            match kind {
                DatabaseKind::Postgres => out.push(format!("ALTER TABLE {t} DROP CONSTRAINT {}", self.quote(name))),
                DatabaseKind::Mysql => out.push(format!("ALTER TABLE {t} DROP FOREIGN KEY {}", self.quote(name))),
                _ => {}
            }
        }
        let index_by_original: HashMap<&str, &DesignIndex> =
            draft.indexes.iter().filter_map(|i| i.original.as_deref().map(|o| (o, i))).collect();
        let mut renamed_indexes: Vec<(&str, &str)> = Vec::new();
        for i in &original.indexes {
            let Some(name) = i.original.as_deref() else { continue };
            if let Some(now) = index_by_original.get(name) {
                if now.columns == mapped(&renamed, &i.columns) && now.unique == i.unique {
                    if now.name != name {
                        renamed_indexes.push((name, &now.name));
                    }
                    continue;
                }
            }
            out.push(self.drop_index(i, &draft.table));
        }
        if pk_changed && !original.primary_key().is_empty() {
            match kind {
                DatabaseKind::Postgres => {
                    let name =
                        original.primary_key_name.clone().unwrap_or_else(|| format!("{}_pkey", original.table.name));
                    out.push(format!("ALTER TABLE {t} DROP CONSTRAINT {}", self.quote(&name)));
                }
                DatabaseKind::Mysql => out.push(format!("ALTER TABLE {t} DROP PRIMARY KEY")),
                _ => {}
            }
        }

        // 2. Columns: drops, then renames and changes, then additions.
        for c in &original.columns {
            if !draft_originals.contains(c.original.as_deref().unwrap_or("")) {
                out.push(format!("ALTER TABLE {t} DROP COLUMN {}", self.quote(c.original.as_ref().unwrap_or(&c.name))));
            }
        }
        for c in &draft.columns {
            let Some(was) = c.original.as_deref().and_then(|name| original_columns.get(name)) else { continue };
            out.extend(self.alter_column(&t, was, c));
        }
        for c in draft.columns.iter().filter(|c| c.original.is_none()) {
            out.push(format!("ALTER TABLE {t} ADD COLUMN {}", self.column_definition(c, false, false)));
            if kind == DatabaseKind::Postgres && !c.comment.is_empty() {
                out.push(format!("COMMENT ON COLUMN {t}.{} IS {}", self.quote(&c.name), self.literal(&c.comment)));
            }
        }

        // 3. Primary key, indexes, foreign keys.
        let draft_pk = draft.primary_key();
        if pk_changed && !draft_pk.is_empty() && kind != DatabaseKind::Sqlite {
            out.push(format!("ALTER TABLE {t} ADD PRIMARY KEY ({})", self.quoted_list(&draft_pk)));
        }
        for (old, new) in renamed_indexes {
            match kind {
                DatabaseKind::Postgres => {
                    out.push(format!("ALTER INDEX {schema_prefix}{} RENAME TO {}", self.quote(old), self.quote(new)))
                }
                DatabaseKind::Mysql => {
                    out.push(format!("ALTER TABLE {t} RENAME INDEX {} TO {}", self.quote(old), self.quote(new)))
                }
                _ => {
                    if let Some(i) = draft.indexes.iter().find(|i| i.original.as_deref() == Some(old)) {
                        out.push(format!("DROP INDEX {}", self.quote(old)));
                        out.push(self.create_index(i, &draft.table));
                    }
                }
            }
        }
        for i in &draft.indexes {
            let was = i
                .original
                .as_deref()
                .and_then(|name| original.indexes.iter().find(|o| o.original.as_deref() == Some(name)));
            if was.is_some_and(|was| mapped(&renamed, &was.columns) == i.columns && was.unique == i.unique) {
                continue;
            }
            out.push(self.create_index(i, &draft.table));
        }
        let original_fks: HashMap<&str, &DesignForeignKey> =
            original.foreign_keys.iter().filter_map(|f| f.original.as_deref().map(|o| (o, f))).collect();
        for f in &draft.foreign_keys {
            let was = f.original.as_deref().and_then(|name| original_fks.get(name));
            if was.is_some_and(|was| same_foreign_key(f, was, &renamed)) {
                continue;
            }
            out.push(format!("ALTER TABLE {t} ADD {}", self.foreign_key_clause(f)));
        }
        Ok(out)
    }

    fn alter_column(&self, t: &str, was: &DesignColumn, c: &DesignColumn) -> Vec<String> {
        let mut out = Vec::new();
        match self.design_kind() {
            DatabaseKind::Mysql => {
                // CHANGE COLUMN restates the whole column, which covers rename, type, null, default and comment.
                if was.name != c.name
                    || was.type_ != c.type_
                    || was.nullable != c.nullable
                    || was.default_value != c.default_value
                    || was.comment != c.comment
                    || was.extra != c.extra
                {
                    out.push(format!(
                        "ALTER TABLE {t} CHANGE COLUMN {} {}",
                        self.quote(&was.name),
                        self.column_definition(c, false, false)
                    ));
                }
            }
            DatabaseKind::Postgres => {
                if was.name != c.name {
                    out.push(format!(
                        "ALTER TABLE {t} RENAME COLUMN {} TO {}",
                        self.quote(&was.name),
                        self.quote(&c.name)
                    ));
                }
                let col = self.quote(&c.name);
                if was.type_ != c.type_ {
                    out.push(format!("ALTER TABLE {t} ALTER COLUMN {col} TYPE {} USING {col}::{}", c.type_, c.type_));
                }
                if was.nullable != c.nullable {
                    out.push(format!(
                        "ALTER TABLE {t} ALTER COLUMN {col} {} NOT NULL",
                        if c.nullable { "DROP" } else { "SET" }
                    ));
                }
                if was.default_value != c.default_value {
                    out.push(if c.default_value.is_empty() {
                        format!("ALTER TABLE {t} ALTER COLUMN {col} DROP DEFAULT")
                    } else {
                        format!("ALTER TABLE {t} ALTER COLUMN {col} SET DEFAULT {}", c.default_value)
                    });
                }
                if was.comment != c.comment {
                    let comment = if c.comment.is_empty() { "NULL".to_string() } else { self.literal(&c.comment) };
                    out.push(format!("COMMENT ON COLUMN {t}.{col} IS {comment}"));
                }
            }
            _ => {
                if was.name != c.name {
                    out.push(format!(
                        "ALTER TABLE {t} RENAME COLUMN {} TO {}",
                        self.quote(&was.name),
                        self.quote(&c.name)
                    ));
                }
            }
        }
        out
    }

    /// A column as CREATE TABLE and ADD COLUMN write it.
    pub fn column_definition(&self, c: &DesignColumn, in_create: bool, inline_pk: bool) -> String {
        let kind = self.design_kind();
        let mut s = format!("{} {}", self.quote(&c.name), c.type_);
        // SQLite: INTEGER PRIMARY KEY makes the column the rowid, which fills itself in.
        if inline_pk {
            s += " PRIMARY KEY";
        }
        if !c.nullable {
            s += " NOT NULL";
        }
        if !c.default_value.is_empty() {
            s += &format!(" DEFAULT {}", c.default_value);
        }
        if kind == DatabaseKind::Mysql {
            if c.extra.to_lowercase().contains("auto_increment") {
                s += " AUTO_INCREMENT";
            }
            if !c.comment.is_empty() {
                s += &format!(" COMMENT {}", self.literal(&c.comment));
            }
        }
        if kind == DatabaseKind::Postgres && c.extra == "identity" && in_create {
            s += " GENERATED BY DEFAULT AS IDENTITY";
        }
        s
    }

    fn foreign_key_clause(&self, f: &DesignForeignKey) -> String {
        let mut target = self.quote(&f.ref_table);
        if let Some(schema) = f.ref_schema.as_deref().filter(|s| !s.is_empty()) {
            if self.design_kind() != DatabaseKind::Sqlite {
                target = format!("{}.{target}", self.quote(schema));
            }
        }
        let mut s = format!(
            "CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {target} ({})",
            self.quote(&f.name),
            self.quoted_list(&f.columns),
            self.quoted_list(&f.ref_columns)
        );
        if f.on_update != "NO ACTION" {
            s += &format!(" ON UPDATE {}", f.on_update);
        }
        if f.on_delete != "NO ACTION" {
            s += &format!(" ON DELETE {}", f.on_delete);
        }
        s
    }

    fn create_index(&self, i: &DesignIndex, table: &TableRef) -> String {
        format!(
            "CREATE {}INDEX {} ON {} ({})",
            if i.unique { "UNIQUE " } else { "" },
            self.quote(&i.name),
            self.qualified(table),
            self.quoted_list(&i.columns)
        )
    }

    fn drop_index(&self, i: &DesignIndex, table: &TableRef) -> String {
        let name = self.quote(i.original.as_ref().unwrap_or(&i.name));
        match self.design_kind() {
            DatabaseKind::Postgres => {
                if i.is_constraint {
                    return format!("ALTER TABLE {} DROP CONSTRAINT {name}", self.qualified(table));
                }
                let schema = table.schema.as_ref().map_or(String::new(), |s| self.quote(s) + ".");
                format!("DROP INDEX {schema}{name}")
            }
            DatabaseKind::Mysql => format!("DROP INDEX {name} ON {}", self.qualified(table)),
            _ => format!("DROP INDEX {name}"),
        }
    }

    /// The CREATE TABLE statement for a design, under the name `table`.
    pub fn create_table(&self, d: &TableDesign, table: &TableRef) -> String {
        let pk = d.primary_key();
        let inline_pk = self.design_kind() == DatabaseKind::Sqlite
            && pk.len() == 1
            && d.columns.iter().find(|c| c.primary_key).is_some_and(|c| c.type_.to_lowercase() == "integer");
        let mut lines: Vec<String> = d
            .columns
            .iter()
            .map(|c| format!("  {}", self.column_definition(c, true, inline_pk && c.primary_key)))
            .collect();
        if !pk.is_empty() && !inline_pk {
            lines.push(format!("  PRIMARY KEY ({})", self.quoted_list(&pk)));
        }
        lines.extend(d.foreign_keys.iter().map(|f| format!("  {}", self.foreign_key_clause(f))));
        format!("CREATE TABLE {} (\n{}\n)", self.qualified(table), lines.join(",\n"))
    }

    fn create_statements(&self, d: &TableDesign) -> Vec<String> {
        let mut out = vec![self.create_table(d, &d.table)];
        out.extend(d.indexes.iter().map(|i| self.create_index(i, &d.table)));
        if self.design_kind() == DatabaseKind::Postgres {
            for c in d.columns.iter().filter(|c| !c.comment.is_empty()) {
                out.push(format!(
                    "COMMENT ON COLUMN {}.{} IS {}",
                    self.qualified(&d.table),
                    self.quote(&c.name),
                    self.literal(&c.comment)
                ));
            }
        }
        out
    }

    // MARK: SQLite rebuild

    /// The documented way to change a SQLite table: build the new one, copy the rows, swap, recreate indexes.
    fn sqlite_rebuild(&self, o: &TableDesign, d: &TableDesign) -> Vec<String> {
        let temp = TableRef::new(None, format!("_mb_new_{}", d.table.name));
        let mut out = vec!["PRAGMA defer_foreign_keys = ON".to_string(), self.create_table(d, &temp)];
        let copied: Vec<&DesignColumn> = d.columns.iter().filter(|c| c.original.is_some()).collect();
        if !copied.is_empty() {
            let to: Vec<String> = copied.iter().map(|c| self.quote(&c.name)).collect();
            let from: Vec<String> =
                copied.iter().filter_map(|c| c.original.as_deref()).map(|o| self.quote(o)).collect();
            out.push(format!(
                "INSERT INTO {} ({}) SELECT {} FROM {}",
                self.quote(&temp.name),
                to.join(", "),
                from.join(", "),
                self.quote(&o.table.name)
            ));
        }
        out.push(format!("DROP TABLE {}", self.quote(&o.table.name)));
        out.push(format!("ALTER TABLE {} RENAME TO {}", self.quote(&temp.name), self.quote(&d.table.name)));
        out.extend(d.indexes.iter().map(|i| self.create_index(i, &d.table)));
        out
    }

    pub fn create_view(&self, table: &TableRef, body: &str) -> String {
        format!("CREATE VIEW {} AS\n{}", self.qualified(table), body.trim().trim_matches(';'))
    }
}

/// SQLite's ALTER TABLE can only rename, add (nullable or with a default) and drop plain columns.
fn sqlite_needs_rebuild(o: &TableDesign, d: &TableDesign) -> bool {
    let renamed = renames(d);
    if mapped(&renamed, &o.primary_key()) != d.primary_key() {
        return true;
    }
    let originals: HashMap<&str, &DesignColumn> =
        o.columns.iter().filter_map(|c| c.original.as_deref().map(|name| (name, c))).collect();
    for c in &d.columns {
        if let Some(was) = c.original.as_deref().and_then(|name| originals.get(name)) {
            if was.type_ != c.type_ || was.nullable != c.nullable || was.default_value != c.default_value {
                return true;
            }
        } else if c.primary_key || (!c.nullable && c.default_value.is_empty()) {
            return true;
        }
    }
    let keep: HashSet<&str> = d.columns.iter().filter_map(|c| c.original.as_deref()).collect();
    let indexed: HashSet<&str> = o
        .indexes
        .iter()
        .flat_map(|i| &i.columns)
        .chain(o.foreign_keys.iter().flat_map(|f| &f.columns))
        .map(String::as_str)
        .collect();
    if o.columns.iter().any(|c| {
        !keep.contains(c.original.as_deref().unwrap_or("")) && (c.primary_key || indexed.contains(c.name.as_str()))
    }) {
        return true;
    }
    // Swift compares these as joined strings; comparing the parts is the same without the separator's ambiguity.
    let key = |f: &DesignForeignKey, columns: Vec<String>| {
        (f.name.clone(), columns, f.ref_table.clone(), f.ref_columns.clone(), f.on_update.clone(), f.on_delete.clone())
    };
    let before: Vec<_> = o.foreign_keys.iter().map(|f| key(f, mapped(&renamed, &f.columns))).collect();
    let now: Vec<_> = d.foreign_keys.iter().map(|f| key(f, f.columns.clone())).collect();
    before != now
}
