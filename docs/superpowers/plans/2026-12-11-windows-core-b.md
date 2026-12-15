# Windows Core-B: SQL text, dialects and table design. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Translate `Dialect.swift`, `SQLText.swift`, `SQLTools.swift` and `Design.swift` into `base-core`, so every
SQL engine gets the same quoting, literals, pages, filters, staged-edit SQL, statement splitting, read/write check,
lexer, formatter, parameters, aliases, snippets and structure-editor SQL as the Mac app, byte for byte.

**Architecture:** Four modules, one per Swift file: `dialect.rs` (fills in the Wave 0 shell), `sql_text.rs`,
`sql_tools.rs`, `design.rs`. Pure functions on `&str`, no I/O, no new crates. Exactness is held by the ported Swift
tests plus a parity fixture: a JSON file of inputs and the outputs the real Swift code gave for them, produced by a
generator test run against `Sources/BaseCore` and checked by a Rust test.

**Tech Stack:** Rust 1.100 stable, std only (serde_json in tests to read the fixture). Swift 6.4 on the Mac to make
the fixture.

**Spec:** `docs/superpowers/specs/2026-12-10-windows-port-design.md`; wave plan
`docs/superpowers/plans/2026-12-11-windows-port.md`, section "Core-B".

## Global Constraints

- One Rust module per Swift file, same function names in snake_case, same why-comments.
- Generated SQL matches the Swift output byte for byte for every SQL family.
- Swift tests are ported with the same name in snake_case (`testPageQuery` → `page_query`).
- Mongo and Redis arms call `MongoText`/`RedisText`, which arrive in wave 2 ("Documents and keys"): `statements`
  returns an error for them; every other such arm goes through one marked function that wave 2 replaces.
- Territory: `dialect.rs` (keep the Wave 0 public shapes, add to them), `sql_text.rs`, `sql_tools.rs`, `design.rs`,
  `tests/`, own lines in `lib.rs`.
- Before every commit, from `windows/`: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`
  and `cargo xwin build --target x86_64-pc-windows-msvc`. rustfmt `max_width = 120`.
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. No push, no merge.

## Decisions this plan makes

- **Offsets are byte offsets** into the Rust `String` (statement ranges, token offsets, snippet stops), not UTF-16:
  the Rust editor (wave 3) slices `&str`. The lexer works on bytes: every byte of a non-ASCII char is ≥ 128, which
  the Swift lexer treats as a word character per UTF-16 unit, so tokens come out the same.
- **Swift whitespace sets:** `.whitespacesAndNewlines` = Rust `char::is_whitespace` (`str::trim`); `.whitespaces`
  (Zs + tab, no newlines) gets its own helper `trim_spaces`.
- **`Double(String)`**: Rust `f64` parsing plus Swift's hex-float form (`0x1p3`), in `parses_as_double`.
- **`Character` vs `char`:** `SQLText::words` walks chars, not grapheme clusters. It differs from Swift only on text
  with combining marks, and there it reads the way the server does (a quote followed by a combining mark is a quote).
- **Hex detection** follows Swift's `isHexDigit`, fullwidth digits included (first ruled ASCII-only; reversed when
  the parity fixture showed the difference: Swift's output there is refused by the server, so matching it is safe).
- **`Double(String)`** is matched to Swift 6.4 exactly, as probed: lower-case `0x` only, `p`/`P` exponent,
  `inf`/`infinity`, `nan`/`snan` with a C-integer payload. The probes are in the parity fixture.
- **`SQLText.stripComments`** is not translated: nothing in Swift calls it.
- **`is_control`** (from `ConnectionConfig.isControl`, Core-A's file) is a private copy in `dialect.rs` until the
  merge; Core-A's can replace it.
- **No panics on bad input:** an edit or original row that points past the columns gives a `DatabaseError` (Swift
  traps). Duplicate `original` names in a design: the last wins (Swift traps).
- **Design types** are `DesignColumn`, `DesignIndex`, `DesignForeignKey` (Swift's nested `TableDesign.Column` …),
  ids are `u64` from the same counter as `Filter`/`Insert`. Swift's `TableDesign.new(table:kind:)` is
  `TableDesign::new_table`.
- **Snippets:** `Store.Snippet` is Core-A's; `sql_tools` exposes `BUILT_IN_SNIPPETS: [BuiltInSnippet; 11]` (plain
  `&'static str` fields) that the store turns into its own type.
- **Tests that need other threads' code:** `my_sql_accounts_are_quoted_part_by_part` keeps its quoting asserts
  (made from `Dialect::literal`); the `Admin` statements move with `admin.rs` (wave 2, SQL wire).
  `enums_from_checks` keeps `check_in_list`, `quoted_list` and `EditorKind`; the SQLite-driver half goes to SQL wire.
  `sqlite_simple_changes_dont_rebuild` is pure, so it is ported here too.
- **Test files** are named by module (`tests/dialect.rs`, `tests/sql_text.rs`, `tests/sql_tools.rs`,
  `tests/design.rs`, `tests/swift_parity.rs`), not by Swift test file, so they don't collide with Core-A's.

## Review Focus

1. **A value with a backslash, quote or line break** must stay one literal on every engine. Pinned by
   `a_backslash_cant_take_the_closing_quote_with_it` and the parity fixture's hostile values (Task 1, Task 7).
2. **A row edited where the result has no primary key, or a short original row**, must refuse with an error, never
   write `IS NULL` for a missing value or panic. Test: `a_short_original_row_is_refused` (Task 3).
3. **Non-ASCII text** (emoji, RTL, combining marks) in SQL must split, lex and format without slicing a UTF-8 char.
   Test: `non_ascii_text_splits_lexes_and_formats` (Task 4/5).
4. **A statement the read check doesn't know** must count as a write. Pinned by `only_known_reads_are_reads` (Task 4).
5. **Formatting twice changes nothing; formatting never drops a token.** Pinned by `formatter` and the fixture
   (Task 5, Task 7).

---

### Task 1: Quoting and literals (`dialect.rs`)

**Files:** Modify `windows/crates/base-core/src/dialect.rs`; Test `windows/crates/base-core/tests/dialect.rs`

**Interfaces — Produces:**
- `Dialect::quote(&self, identifier: &str) -> String`, `Dialect::qualified(&self, table: &TableRef) -> String`
- `Dialect::strict_types(&self) -> bool`
- `Dialect::literal(&self, value: &str) -> String` (plain text value)
- `Dialect::literal_typed(&self, value: Option<&str>, binary: bool, type_name: Option<&str>) -> String` (Swift's
  `literal(_:binary:type:)`; `None` → `NULL`)
- `Dialect::oracle_literal(value: &str) -> String`, `Dialect::hex_digits(value: &str) -> Option<String>`
- `pub(crate) fn trim_spaces(&str) -> &str`, `pub(crate) fn parses_as_double(&str) -> bool`,
  `pub(crate) fn next_id() -> u64`

- [ ] Write tests `quoting_and_literals`, `a_backslash_cant_take_the_closing_quote_with_it`,
  `backtick_names_cant_end_early`, `oracle_values_never_put_a_line_of_their_own_in_front_of_sql_plus` (literal part:
  the four exact strings and "no control character" for the hostile list), `my_sql_accounts_are_quoted_part_by_part`
  (`"{}@{}"` of two MySQL literals equals `'a''@''%'' IDENTIFIED BY ''x'' -- '@'h\\'`), and
  `strict_engines_get_bare_numbers` (BigQuery `int64` "42" → `42`; T-SQL `bit` "true" → `1`; CQL `uuid` → bare;
  CQL `list<int>` "[1,2]" → bare; Postgres `int4` "42" → `'42'`). Exact values from the Swift tests.
- [ ] Run `cargo test --test dialect`: fails to compile.
- [ ] Implement, following `Dialect.swift` lines 11–110. The Mongo/Redis arms of `literal_typed` call
  `documents_and_keys_pending(kind) -> !` (see Task 3).
- [ ] Run: passes. fmt, clippy, xwin. Commit "Quoting and literals for every engine".

### Task 2: Pages, counts and filters

**Files:** Modify `dialect.rs`; Test `tests/dialect.rs`

**Interfaces — Produces:**
- `Dialect::select_page(&self, table: &TableRef, filter: Option<&str>, order: &[(String, bool)], limit: usize,
  offset: usize) -> String`
- `Dialect::count(&self, table: &TableRef, filter: Option<&str>) -> String`
- `Dialect::condition(&self, filter: &Filter, type_name: Option<&str>) -> Option<String>`
- `Dialect::where_clause(&self, filters: &[Filter], types: &HashMap<String, String>) -> Option<String>`
- `Dialect::insert_statements(&self, table: &TableRef, columns: &[ResultColumn], rows: &[Vec<Option<String>>])
  -> Vec<String>`

- [ ] Tests `filters`, `page_query`, `the_like_escape_is_written_the_way_the_engine_reads_it` (Swift values), plus
  `pages_for_each_family` (T-SQL without order gets `ORDER BY (SELECT NULL) OFFSET 0 ROWS FETCH NEXT 10 ROWS ONLY`;
  CQL `/* skip 20 */ SELECT * FROM "t" WHERE x LIMIT 30 ALLOW FILTERING`; count with CQL filter ends in
  `ALLOW FILTERING`).
- [ ] Fail, implement (`Dialect.swift` 112–195), pass, checks, commit "Pages, counts and filters".

### Task 3: Statements for staged edits

**Files:** Modify `dialect.rs`; Modify `tests/driver.rs` (replace `saving_edits_needs_the_dialect`); Test
`tests/dialect.rs`

**Interfaces — Produces:** `Dialect::statements` body (signature unchanged); private
`fn documents_and_keys_pending(kind: DatabaseKind) -> !` used by the non-`Result` Mongo/Redis arms, with the comment
naming wave 2 "Documents and keys".

- [ ] Tests `change_set_statements`, `editing_back_to_original_clears_the_change`,
  `refuses_updates_without_primary_key` (Swift), `a_short_original_row_is_refused` (original `["1"]`, columns
  `id, name`, primary key `name` → `Err`), `click_house_edits_are_mutations` (`ALTER TABLE … DELETE WHERE … SETTINGS
  mutations_sync = 2`), `my_sql_inserts_an_empty_row_with_empty_lists` (`INSERT INTO \`t\` () VALUES ()`),
  `documents_and_keys_are_not_built_yet` (Mongo and Redis `statements` → `Err` whose message says so).
- [ ] In `tests/driver.rs`, replace `saving_edits_needs_the_dialect` with `apply_writes_the_edits`: a Postgres
  `FakeDriver` with one delete of row `["1"]`, columns `[id int4]`, key `["id"]` runs exactly
  `["BEGIN", "DELETE FROM \"t\" WHERE \"id\" = '1'", "COMMIT"]`.
- [ ] Fail, implement (`Dialect.swift` 225–275), pass, checks, commit "SQL for staged edits".

### Task 4: `sql_text.rs`

**Files:** Create `windows/crates/base-core/src/sql_text.rs`; Modify `lib.rs`; Test `tests/sql_text.rs`

**Interfaces — Produces** (free functions in `sql_text`, Swift's `SQLText` enum is the module):
- `pub struct Statement { pub range: Range<usize>, pub sql: String }`
- `statements(text: &str) -> Vec<Statement>`, `statement_at(location: usize, text: &str) -> Option<Statement>`
- `is_write(sql: &str, kind: DatabaseKind) -> bool`, `is_read_only(sql: &str, kind: DatabaseKind) -> bool`
- `quoted_list(text: &str) -> Vec<String>`, `check_in_list(column: &str, create: &str) -> Option<Vec<String>>`
  (hand-written matcher for `CHECK\s*\(\s*["`\[]?NAME["`\]]?\s+IN\s*\(([^)]*)\)`, case-insensitive, no regex crate)
- `pub const KEYWORDS: &[&str]`
- crate-private: `is_only_comments`, `words(sql, backslash_escapes, family) -> Vec<String>`, `strip_comments`
- Mongo/Redis in `is_read_only` return `false` (leans to write, as the Swift comment asks) until wave 2.

- [ ] Tests `splits_on_semicolons_outside_quotes_and_comments`, `drops_empty_and_comment_only_statements`,
  `statement_at_cursor`, `detects_writes`, `only_known_reads_are_reads`, `a_quote_cant_hide_a_second_statement`,
  `engines_with_their_own_ways_of_writing`, `enums_from_checks` (the check/quoted-list/EditorKind half),
  `non_ascii_text_splits_lexes_and_formats` (split half: `select '😀;ü' ; select "עברית"` → 2 statements whose ranges
  slice the text).
- [ ] Fail, implement, pass, checks, commit "Statement splitting and the read check".

### Task 5: Lexer and formatter (`sql_tools.rs`)

**Files:** Create `windows/crates/base-core/src/sql_tools.rs`; Modify `lib.rs`; Test `tests/sql_tools.rs`

**Interfaces — Produces:**
- `pub enum TokenKind { Word, Quoted, String, Number, Comment, Op, Open, Close, Comma, Semicolon, Dot, Param, Space }`
- `pub struct SqlToken { pub kind: TokenKind, pub text: String, pub offset: usize }`
- `sql_lexer::tokens(sql: &str) -> Vec<SqlToken>` → exposed as `sql_tools::tokens`
- `sql_tools::format(sql: &str) -> String`; `pub(crate) const JOIN_WORDS`

- [ ] Tests `formatter` (Swift), `lexer_keeps_strings_comments_and_dollar_bodies_whole`, the format half of
  `non_ascii_text_splits_lexes_and_formats`.
- [ ] Fail, implement, pass, checks, commit "SQL lexer and formatter".

### Task 6: Parameters, aliases and snippets

**Files:** Modify `sql_text.rs` (parameters, bind, table_aliases: Swift puts them in an `SQLText` extension in
SQLTools.swift; Rust keeps them in `sql_tools.rs` next to the lexer, re-exported from `sql_text`), `sql_tools.rs`;
Test `tests/sql_tools.rs`

**Interfaces — Produces:** `sql_tools::parameters(sql) -> Vec<String>`,
`sql_tools::bind(sql, values: &HashMap<String, String>, dialect: &Dialect) -> String`,
`sql_tools::table_aliases(sql) -> HashMap<String, String>`, `pub struct Expanded { text: String, stops:
Vec<Range<usize>> }`, `snippet_text::expand(body, indent) -> Expanded` as `sql_tools::expand_snippet`,
`pub struct BuiltInSnippet { trigger, name, body: &'static str }`, `BUILT_IN_SNIPPETS`.

- [ ] Tests `parameters`, `aliases` (Swift), `snippets_expand_in_tab_order` (`"SELECT ${2:*}\nFROM ${1:table};$0"`
  with indent `"  "` → text `"SELECT *\n  FROM table;"`, stops `[16..21, 7..8, 22..22]`).
- [ ] Fail, implement, pass, checks, commit "Parameters, aliases and snippets".

### Task 7: Table design (`design.rs`)

**Files:** Create `windows/crates/base-core/src/design.rs`; Modify `lib.rs`; Test `tests/design.rs`

**Interfaces — Produces:** `TableDesign { table, columns: Vec<DesignColumn>, indexes: Vec<DesignIndex>,
foreign_keys: Vec<DesignForeignKey>, primary_key_name: Option<String> }`; `TableDesign::new(table, columns)`,
`TableDesign::new_table(table, kind)`, `TableDesign::from_info(table, kind, &[ColumnInfo], &[IndexInfo],
&[ForeignKeyInfo])`, `primary_key() -> Vec<String>`, `rename_column(id: u64, new_name: &str)`,
`problems() -> Vec<String>`; builders `DesignColumn::new(name, type).with_original(..).not_null().primary()
.with_default(..).with_comment(..).with_extra(..)`, `DesignIndex::new(name, columns).with_original(..).unique()
.constraint()`, `DesignForeignKey::new(name, columns, ref_table, ref_columns).with_original(..).with_ref_schema(..)
.on_update(..).on_delete(..)`; `Dialect::design_statements(&self, original: Option<&TableDesign>, draft:
&TableDesign) -> DbResult<Vec<String>>`, `Dialect::create_view(&self, table, body) -> String`,
`Dialect::column_definition`, `Dialect::create_table` (pub, used by data tools later).

- [ ] Tests `postgres_alter`, `my_sql_alter_and_primary_key`, `nothing_changed_means_no_statements`, `create_table`,
  `problems_stop_the_build`, `sqlite_simple_changes_dont_rebuild` (Swift), `sqlite_rebuild_statements` (from the
  parity fixture), `default_expressions_from_my_sql`.
- [ ] Fail, implement, pass, checks, commit "Table design and its SQL".

### Task 8: Swift parity fixture

**Files:** Create `windows/crates/base-core/tests/fixtures/swift-parity/GenerateParity.swift` (the generator, run
by copying it into a test target next to `Sources/BaseCore`), `tests/fixtures/swift-parity/parity.json`,
`tests/swift_parity.rs`

- [ ] The generator runs, for every SQL kind (all 12 SQL engines): quote/literal over hostile values and types,
  `select_page`, `count`, `where_clause` for every `FilterOp`, `statements` for one fixed `ChangeSet` (deletes,
  updates incl. NULL and binary, inserts incl. empty), `insert_statements`; and kind-free: `statements` splitting,
  `is_write` over the read/write lists for every kind, `tokens`, `format`, `parameters`, `bind`,
  `table_aliases`, `expand`, `design_statements` (alter, create, SQLite rebuild). Output: JSON with the inputs and
  Swift's outputs.
- [ ] Test `statements_match_swift_for_every_sql_family` and `everything_else_matches_swift` read the fixture and
  compare each case; a mismatch names the case.
- [ ] Run, fix every mismatch at its source, checks, commit "Byte-for-byte parity with the Swift SQL".
