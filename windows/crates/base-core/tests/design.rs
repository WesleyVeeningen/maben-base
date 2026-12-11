//! Design.swift: the structure editor's draft and the SQL that applies it. Ported from DesignTests (ToolsTests.swift).

use base_core::{
    ColumnInfo, DatabaseKind, DesignColumn, DesignForeignKey, DesignIndex, Dialect, IndexInfo, TableDesign, TableRef,
};

fn sample(kind: DatabaseKind) -> TableDesign {
    let schema = (kind == DatabaseKind::Postgres).then(|| "public".to_string());
    let mut design = TableDesign::new(
        TableRef::new(schema, "people"),
        vec![
            DesignColumn::new("id", "integer").with_original("id").not_null().primary(),
            DesignColumn::new("name", "text").with_original("name").not_null(),
            DesignColumn::new("age", "integer").with_original("age"),
        ],
    );
    design.indexes = vec![DesignIndex::new("people_name", &["name"]).with_original("people_name")];
    design.primary_key_name = Some("people_pkey".into());
    design
}

fn statements(kind: DatabaseKind, original: Option<&TableDesign>, draft: &TableDesign) -> Vec<String> {
    Dialect::new(kind).design_statements(original, draft).unwrap()
}

#[test]
fn postgres_alter() {
    let original = sample(DatabaseKind::Postgres);
    let mut draft = original.clone();
    draft.rename_column(draft.columns[1].id, "full_name");
    draft.columns[1].nullable = true;
    draft.columns[2].type_ = "bigint".into();
    draft.columns[2].default_value = "0".into();
    draft.columns[2].comment = "Years".into();
    draft.columns.push(DesignColumn::new("email", "text").not_null().with_default("''"));
    draft.indexes[0].unique = true;
    draft.foreign_keys.push(
        DesignForeignKey::new("people_team", &["age"], "teams", &["id"]).with_ref_schema("public").on_delete("CASCADE"),
    );
    assert_eq!(
        statements(DatabaseKind::Postgres, Some(&original), &draft),
        [
            r#"DROP INDEX "public"."people_name""#,
            r#"ALTER TABLE "public"."people" RENAME COLUMN "name" TO "full_name""#,
            r#"ALTER TABLE "public"."people" ALTER COLUMN "full_name" DROP NOT NULL"#,
            r#"ALTER TABLE "public"."people" ALTER COLUMN "age" TYPE bigint USING "age"::bigint"#,
            r#"ALTER TABLE "public"."people" ALTER COLUMN "age" SET DEFAULT 0"#,
            r#"COMMENT ON COLUMN "public"."people"."age" IS 'Years'"#,
            r#"ALTER TABLE "public"."people" ADD COLUMN "email" text NOT NULL DEFAULT ''"#,
            r#"CREATE UNIQUE INDEX "people_name" ON "public"."people" ("full_name")"#,
            r#"ALTER TABLE "public"."people" ADD CONSTRAINT "people_team" FOREIGN KEY ("age") REFERENCES "public"."teams" ("id") ON DELETE CASCADE"#,
        ]
    );
}

#[test]
fn my_sql_alter_and_primary_key() {
    let original = sample(DatabaseKind::Mysql);
    let mut draft = original.clone();
    draft.rename_column(draft.columns[1].id, "full_name");
    draft.columns[1].primary_key = true;
    draft.columns.remove(2);
    assert_eq!(
        statements(DatabaseKind::Mysql, Some(&original), &draft),
        [
            "ALTER TABLE `people` DROP PRIMARY KEY",
            "ALTER TABLE `people` DROP COLUMN `age`",
            "ALTER TABLE `people` CHANGE COLUMN `name` `full_name` text NOT NULL",
            "ALTER TABLE `people` ADD PRIMARY KEY (`id`, `full_name`)",
        ]
    );
}

#[test]
fn nothing_changed_means_no_statements() {
    for kind in DatabaseKind::ALL {
        let d = Dialect::new(kind);
        let result = d.design_statements(Some(&sample(kind)), &sample(kind));
        if d.supports_design() {
            assert_eq!(result.unwrap(), Vec::<String>::new(), "{}", kind.title());
        } else {
            let err = result.unwrap_err();
            assert_eq!(
                err.message,
                format!("Changing structure isn't available for {} here; use SQL in a query tab.", kind.title())
            );
        }
    }
}

#[test]
fn create_table() {
    let mut design = TableDesign::new_table(TableRef::new(None, "notes"), DatabaseKind::Sqlite);
    design.columns.push(DesignColumn::new("body", "text").not_null().with_default("''"));
    design.indexes.push(DesignIndex::new("notes_body", &["body"]).unique());
    assert_eq!(
        statements(DatabaseKind::Sqlite, None, &design),
        [
            "CREATE TABLE \"notes\" (\n  \"id\" integer PRIMARY KEY NOT NULL,\n  \"body\" text NOT NULL DEFAULT ''\n)",
            "CREATE UNIQUE INDEX \"notes_body\" ON \"notes\" (\"body\")",
        ]
    );
    let mut mysql = TableDesign::new_table(TableRef::new(None, "notes"), DatabaseKind::Mysql);
    mysql.columns.push(DesignColumn::new("body", "varchar(200)").with_comment("Text"));
    assert_eq!(
        statements(DatabaseKind::Mysql, None, &mysql),
        ["CREATE TABLE `notes` (\n  `id` bigint NOT NULL AUTO_INCREMENT,\n  `body` varchar(200) COMMENT 'Text',\n  PRIMARY KEY (`id`)\n)"]
    );
}

#[test]
fn problems_stop_the_build() {
    let mut design = sample(DatabaseKind::Postgres);
    design.columns.push(DesignColumn::new("name", "text"));
    let err = Dialect::new(DatabaseKind::Postgres)
        .design_statements(Some(&sample(DatabaseKind::Postgres)), &design)
        .unwrap_err();
    assert_eq!(err.message, "There are two columns called name.");
    let mut empty = TableDesign::new(TableRef::new(None, " "), vec![]);
    empty.indexes.push(DesignIndex::new("", &[]));
    empty.foreign_keys.push(DesignForeignKey::new("fk", &["a"], "t", &[]));
    assert_eq!(
        empty.problems(),
        [
            "The table needs a name.",
            "A table needs at least one column.",
            "Every index needs a name.",
            "Index  has no columns.",
            "Foreign key fk isn't complete.",
            "Foreign key fk needs as many columns on both sides.",
            "Foreign key fk uses a, which isn't a column.",
        ]
    );
}

#[test]
fn sqlite_simple_changes_dont_rebuild() {
    let original = sample(DatabaseKind::Sqlite);
    let mut draft = original.clone();
    draft.rename_column(draft.columns[1].id, "full_name");
    draft.columns.push(DesignColumn::new("email", "text"));
    draft.columns.remove(2);
    assert_eq!(
        statements(DatabaseKind::Sqlite, Some(&original), &draft),
        [
            "ALTER TABLE \"people\" DROP COLUMN \"age\"",
            "ALTER TABLE \"people\" RENAME COLUMN \"name\" TO \"full_name\"",
            "ALTER TABLE \"people\" ADD COLUMN \"email\" text",
        ]
    );
}

#[test]
fn sqlite_rebuild_statements() {
    // What sqlite_rebuild_keeps_data (wave 2, SQL wire) runs against a real file.
    let original = sample(DatabaseKind::Sqlite);
    let mut draft = original.clone();
    draft.columns[2].type_ = "real".into();
    draft.rename_column(draft.columns[1].id, "full_name");
    assert_eq!(
        statements(DatabaseKind::Libsql, Some(&original), &draft),
        [
            "PRAGMA defer_foreign_keys = ON",
            "CREATE TABLE \"_mb_new_people\" (\n  \"id\" integer PRIMARY KEY NOT NULL,\n  \"full_name\" text NOT NULL,\n  \"age\" real\n)",
            "INSERT INTO \"_mb_new_people\" (\"id\", \"full_name\", \"age\") SELECT \"id\", \"name\", \"age\" FROM \"people\"",
            "DROP TABLE \"people\"",
            "ALTER TABLE \"_mb_new_people\" RENAME TO \"people\"",
            "CREATE INDEX \"people_name\" ON \"people\" (\"full_name\")",
        ]
    );
}

#[test]
fn a_design_read_from_the_server() {
    let columns = [
        ColumnInfo {
            name: "a".into(),
            type_: "varchar(5)".into(),
            default_value: Some("abc".into()),
            is_primary_key: true,
            ..Default::default()
        },
        ColumnInfo {
            name: "b".into(),
            type_: "char(36)".into(),
            nullable: true,
            default_value: Some("uuid()".into()),
            extra: Some("DEFAULT_GENERATED".into()),
            ..Default::default()
        },
        ColumnInfo {
            name: "c".into(),
            type_: "timestamp".into(),
            default_value: Some("CURRENT_TIMESTAMP".into()),
            ..Default::default()
        },
        ColumnInfo { name: "d".into(), type_: "int".into(), default_value: Some("-1.5".into()), ..Default::default() },
    ];
    let indexes = [
        IndexInfo {
            name: "PRIMARY".into(),
            columns: vec!["a".into()],
            unique: true,
            primary: true,
            ..Default::default()
        },
        IndexInfo { name: "b_ix".into(), columns: vec!["b".into()], ..Default::default() },
    ];
    let design = TableDesign::from_info(TableRef::new(None, "t"), DatabaseKind::Mysql, &columns, &indexes, &[]);
    let defaults: Vec<&str> = design.columns.iter().map(|c| c.default_value.as_str()).collect();
    assert_eq!(defaults, ["'abc'", "(uuid())", "CURRENT_TIMESTAMP", "-1.5"]);
    assert_eq!(design.primary_key(), ["a"]);
    assert_eq!(design.primary_key_name.as_deref(), Some("PRIMARY"));
    assert_eq!(design.indexes.len(), 1);
    assert_eq!(design.indexes[0].original.as_deref(), Some("b_ix"));
    let pg = TableDesign::from_info(TableRef::new(None, "t"), DatabaseKind::Postgres, &columns, &[], &[]);
    assert_eq!(pg.columns[0].default_value, "abc", "only MySQL lists defaults as bare values");
}

#[test]
fn views_lose_their_trailing_semicolon() {
    assert_eq!(
        Dialect::new(DatabaseKind::Postgres).create_view(&TableRef::new(None, "v"), "\n select 1;;\n"),
        "CREATE VIEW \"v\" AS\nselect 1"
    );
}
