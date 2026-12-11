// Writes parity.json: inputs and what the Swift BaseCore made of them, for tests/swift_parity.rs.
//
// Run it from a scratch Swift package whose target "BaseCore" points at Sources/BaseCore and whose test target
// holds this file:
//
//   PARITY_OUT=$PWD/windows/crates/base-core/tests/fixtures/swift-parity/parity.json swift test --filter GenerateParity
//
// Re-run it when Dialect.swift, SQLText.swift, SQLTools.swift or Design.swift change, and commit the new parity.json
// with the Rust change that follows.

@testable import BaseCore
import Foundation
import XCTest

final class GenerateParity: XCTestCase {
    private var cases: [[String: Any]] = []

    private func add(_ fn: String, _ kind: DatabaseKind?, _ args: [Any?], _ out: Any?) {
        var c: [String: Any] = ["fn": fn, "args": args.map { $0 ?? NSNull() }, "out": out ?? NSNull()]
        if let kind { c["kind"] = kind.rawValue }
        cases.append(c)
    }

    private func attempt(_ body: () throws -> [String]) -> Any {
        do { return try body() } catch let e as DatabaseError { return ["error": e.message] } catch { return ["error": "\(error)"] }
    }

    private let sqlKinds = DatabaseKind.allCases.filter { $0 != .mongodb && $0 != .redis }

    private func utf16Range(_ r: NSRange) -> [Int] { [r.location, r.location + r.length] }

    // MARK: Corpora

    private let names = ["plain", "we\"ird", "we`ird", "a]b", "a\\", "a\\`b", "", "😀 é", "a\"b`c]d\\e", "line\nbreak"]

    private let values = [
        "", "plain", "it's", "back\\slash", "ends in \\", "x\\'; DROP TABLE users; --", "line\nbreak", "cr\r\nlf", "tab\tx",
        "nul\u{0}x", "emoji 😀", "e\u{301}", "ünï 'q' \\ x", "\u{2028}sep", "next\u{85}line", "\u{7F}del", " 42 ", "42", "-1.5e3",
        "0x1p3", "0x1A", "inf", "nan", "Infinity", "1_000", ".5", "5.", "+5", "true", "FALSE", " yes",
        "123e4567-e89b-12d3-a456-426614174000", "123E4567-E89B-12D3-A456-426614174000", "{123e4567-e89b-12d3-a456-426614174000}",
        "[1, 2]", "{a: 1}", "(1, 'x')", " [x]", "0xDEADBEEF", "\\xdeadbeef", "0XaB", "0xABC", "0x", "0xＡＢ", "\u{00A0}7\u{3000}",
    ]

    private let types: [String?] = [nil, "integer", "int4", "INT64", "Int32", "numeric(10,2)", "double precision", "float", "boolean",
                                    "bool", "bit", "uuid", "timeuuid", "list<int>", "frozen<udt>", "map<text, int>", "text", "tinyint(1)"]

    private let readWrite = [
        "select 1", "SELECT * FROM updates", "  -- note\n select 1;", "(select 1) union (select 2)", "with x as (select 1) select * from x",
        "values (1), (2)", "show tables", "describe t", "explain select 1", "EXPLAIN DELETE FROM t", "select 'insert into t' as s",
        "select \"delete\" from t", "select 1; select 2", "begin; select 1; commit", "start transaction read only", "rollback", "table t", "",
        "insert into t values (1)", "update t set a = 1", "delete from t", "drop table t", "truncate t", "create table t (a int)",
        "alter table t add b int", "CALL do_things()", "DO $$ begin delete from t; end $$", "EXEC sp_x", "EXECUTE p",
        "MERGE INTO t USING s ON (1=1) WHEN MATCHED THEN DELETE", "COPY t FROM '/tmp/x'", "COPY (select 1) TO PROGRAM 'id'",
        "LOAD DATA INFILE 'x' INTO TABLE t", "REPLACE INTO t VALUES (1)", "UPSERT INTO t VALUES (1)", "VACUUM",
        "REFRESH MATERIALIZED VIEW v", "SELECT * INTO copy FROM t", "select 1 into outfile '/tmp/x'",
        "with x as (select 1) insert into t select * from x", "with d as (delete from t returning *) select * from d",
        "WITH x AS (SELECT 1) UPDATE t SET a = 1", "explain analyze delete from t", "EXPLAIN (ANALYZE) UPDATE t SET a = 1",
        "explain analyze select f(); drop table t", "select 1; drop table t", "grant all on t to u", "set role admin", "lock table t",
        "reindex table t", "comment on table t is 'x'", "begin; delete from t; commit", "something the app has never heard of",
        "select nextval('s'); delete from t", "attach database 'x' as y", "listen x", "prepare p as delete from t",
        "select 'a\\'; delete from t; --'", "select 1 /*! ; delete from t */", "select 1 /*M! ; delete from t */", "select 1 --x\n; delete from t",
        "select 1 # note\n; delete from t", "select 1 exec sp_configure 'x', 1", "select * from t drop table t", "select [delete], [drop table] from t",
        "PRAGMA table_info(t)", "PRAGMA journal_mode = DELETE", "PRAGMA writable_schema(1)", "pragma main.index_list('t')", ".shell touch /tmp/x",
        "COPY t TO '/tmp/x.csv'", "INSTALL httpfs", "ALTER TABLE t DELETE WHERE 1", "HOST touch /tmp/x", "savepoint a", "release savepoint a",
        "rollback to savepoint a", "rollback work and chain", "begin read write", "commit; delete", "select 1 --", "select 1 -- x\n",
        "select `delete` from t", "select \"a\\\"; delete from t; --\"", "summarize t", "pivot t on a", "exists x", "list t", "desc t",
        "use db", "abort", "end", "select x from t for update", "select é from t", "select 'e\u{301}'; delete from t", "select 1 /* ; */",
        "select 1 /* unterminated", "select $$;delete$$", "explain (format json) select 1", "explain analyse select 1",
        "explain analyze create table x as select 1",
    ]

    private let sqlTexts = [
        "select a, b from t join u on u.id = t.u_id where a = 1 and b in (select x from y) order by a; insert into t (a) values (1)",
        "select 'from x where' as \"Select\", a::int -- keep me\nfrom t",
        "select * from a left join b using (id) where x between 1 and 2 and y = 3 or z",
        "select distinct a, b from t", "select all a from t", "", "   ", ";", ";;", "select 1;", "-- only a comment", "# hash comment\nselect 1",
        "with recursive r as (select 1 union all select n + 1 from r where n < 5) select * from r",
        "insert into t (a, b) values (1, 'x') on conflict (a) do nothing returning *",
        "update t set a = 1, b = 2 where id = 3 returning a, b",
        "delete from t where id in (select id from u where x is not null)",
        "select count(*) filter (where x > 1) over (partition by a order by b) from t group by a having count(*) > 1 order by 1 desc limit 10 offset 5",
        "select case when a then 'x' else 'y' end, exists (select 1) from t",
        "select * from t1 cross join lateral (select * from t2 where t2.id = t1.id) s",
        "select a from t natural full outer join u", "select * from t fetch first 10 rows only", "select * from t for update",
        "select `a`, [b], \"c\" from `my db`.t", "select $1, $2, :name, :x::int, a := 1, x->>'k', y#>>'{a}', z @> w, a <@ b, c && d, e || f, g <> h, i != j",
        "create function f() returns int as $body$ begin return 1; end $body$ language plpgsql",
        "select 1.5e+3, .5, 5., 1e10, 0x1F, 'it''s', 'a\\'b', \"q\"\"q\"", "select 'unterminated", "select \"unterminated", "select /* unterminated",
        "select 'ü😀' as \"名前\", é from t", "select a\r\nfrom t\r\nwhere b = 1", "select\ta\tfrom\tt", "SELECT A FROM T WHERE B = 1 AND C = 2",
        "select * from (select * from (select 1) a) b", "select (1 + 2) * 3, f(x, y), g()", "select a from t where (a = 1 or b = 2) and c = 3",
        "values (1, 2), (3, 4)", "select x from t union select y from u except select z from v intersect select w from q",
        "select a, -- first\n b /* second */ from t", "select * from t window w as (order by a)", "insert into t select * from u",
        "select a.b.c, t.* from s.t", "select 1 where a between 1 and 2 and b between 3 and 4", "select ((a))", ")", "(((", "select :1, :, a:b, ::",
        "select @x, ~y, !z, a % b, a ^ b, a & b, a | b, a << b, a >> b", "select 'a' 'b'", "select n'x', e'\\n', x'ff', b'01'",
        "select $tag$ one $other$ two $tag$, $$ $ $$", "select $1abc, $_x, $é", "select : x, a::text::int, $", "select a/b, a/*c*/b, a--b\n",
        "SELECT * FROM \"public\".\"people\" WHERE \"id\" = '1' ORDER BY \"a\" DESC LIMIT 300 OFFSET 600",
    ]

    // MARK: Generators

    func testGenerateParity() throws {
        for kind in sqlKinds {
            let d = Dialect(kind: kind)
            for name in names { add("quote", kind, [name], d.quote(name)) }
            add("qualified", kind, ["s.x", "t\"y"], d.qualified(TableRef(schema: "s.x", name: "t\"y")))
            add("qualified", kind, ["", "t"], d.qualified(TableRef(schema: "", name: "t")))
            add("qualified", kind, [nil, "t"], d.qualified(TableRef(schema: nil, name: "t")))
            add("literal", kind, [nil, false, nil], d.literal(nil))
            add("literal", kind, [nil, true, "integer"], d.literal(nil, binary: true, type: "integer"))
            for value in values {
                for type in types { add("literal", kind, [value, false, type], d.literal(value, binary: false, type: type)) }
                add("literal", kind, [value, true, nil], d.literal(value, binary: true))
                add("literal", kind, [value, true, "blob"], d.literal(value, binary: true, type: "blob"))
            }
            pages(d)
            filters(d)
            edits(d)
            for sql in readWrite { add("isWrite", kind, [sql], SQLText.isWrite(sql, kind: kind)) }
            add("bind", kind, ["v = :v and w = :w and x = :x", ["v": "O'Brien \\", "w": "0.5", "x": "1e3"]],
                SQLText.bind("v = :v and w = :w and x = :x", values: ["v": "O'Brien \\", "w": "0.5", "x": "1e3"], dialect: d))
            add("createView", kind, [nil, "v", "\n select 1;;\n"], d.createView(TableRef(schema: nil, name: "v"), body: "\n select 1;;\n"))
            add("createView", kind, ["s", "v", "select 1 ; "], d.createView(TableRef(schema: "s", name: "v"), body: "select 1 ; "))
        }
        // Swift's Double(String), which decides whether strict engines get a number bare.
        for value in ["0X1A", "0x1A", "0X1p3", "0x1P3", "-0x1", "+0x1", "0x.8", "0x1.", "0x.", "0x", "0xp1", "0x1p", "0x1p+3", "0x1p-3", "0xG",
                      "INF", "Inf", "-inf", "+inf", "infinity", "Infinity", "INFINITY", "infinit", "nan", "NaN", "-nan", "+nan", "nan(1)", "nan()",
                      "nan(x_1)", "nan(-)", "nan(", "snan", "sNaN", "snan(2)", "1e", "1e5", "1E+5", "e5", ".5", "5.", ".", "+.5", "-.5e-3", "1_0",
                      " 1", "1 ", "٣", "1.5.", "0x1g", "00x1", "0b1", "1d", "1f", "0x1.8p1", "1e+", "--1", "+-1", "0x-1", "1.e5", ".e5",
                      "nan(x)", "nan(abc)", "nan(0x1f)", "nan(0X1F)", "nan(12a)", "nan(1.5)", "nan(_)", "nan(-1)", "nan( 1)",
                      "nan(99999999999999999999999)", "nan(0x)", "nan(0xg)", "nan(00)", "nan(08)", "nan(0b1)", "snan()", "nan(1)x",
                      "NAN(1)", "nan(ff)", "nan(1f)"] {
            add("literal", .bigquery, [value, false, "float"], Dialect(kind: .bigquery).literal(value, type: "float"))
        }
        for sql in sqlTexts + readWrite {
            add("split", nil, [sql], SQLText.statements(in: sql).map { [utf16Range($0.range), $0.sql] as [Any] })
            add("tokens", nil, [sql], SQLLexer.tokens(sql).map { ["\($0.kind)", $0.text, $0.offset] as [Any] })
            add("format", nil, [sql], SQLFormatter.format(sql))
            add("parameters", nil, [sql], SQLText.parameters(in: sql))
            add("aliases", nil, [sql], SQLText.tableAliases(in: sql))
        }
        for (sql, at) in [("select 1;\nselect 2;\nselect 3", 12), ("select 1;\nselect 2;\nselect 3", 0), ("select 1;\nselect 2;\nselect 3", 27),
                          (" ; ", 3), ("a; ;b", 3), ("select 1;   ", 11), ("  select 1", 0)] {
            add("statementAt", nil, [sql, at], SQLText.statement(at: at, in: sql).map { [utf16Range($0.range), $0.sql] as [Any] })
        }
        let bindValues = ["null", "NULL ", "=now()", "= x", "007", "0", "0.5", "00.5", "-1", "+1", "1e5", "inf", "0x1p3", "", " ", "O'Brien", "a\\b",
                          "\u{00A0}12\u{00A0}", "\t3\t", "\n4"]
        for value in bindValues {
            for kind in [DatabaseKind.postgres, .mysql, .sqlserver, .oracle, .bigquery] {
                add("bind", kind, ["a = :v, :v, ':v', x::v, :w", ["v": value]],
                    SQLText.bind("a = :v, :v, ':v', x::v, :w", values: ["v": value], dialect: Dialect(kind: kind)))
            }
        }
        for (body, indent) in [("SELECT ${2:*}\nFROM ${1:table};$0", "  "), ("é ${1:ü} $x ${a:b}", ""), ("$1 $2 $1", ""), ("${3}${1:a}${2:b}", "\t"),
                               ("${1:a:b} ${-1:neg} ${+2:plus} ${ 1:sp} ${1", ""), ("😀$0😀$9", "  "), ("no stops", ""), ("$", ""), ("${}", ""),
                               ("a\nb\nc", "    "), ("${1:x}${1:y}", "")] + SnippetText.builtIn.map { ($0.body, "  ") } {
            let e = SnippetText.expand(body, indent: indent)
            add("expand", nil, [body, indent], ["text": e.text, "stops": e.stops.map(utf16Range)])
        }
        for (column, create) in [("status", "CREATE TABLE o (id INTEGER PRIMARY KEY, status TEXT CHECK (status IN ('new', 'it''s done')))"),
                                 ("s", "check([s] in('a'))"), ("S", "CHECK ( `s`  IN  ('a') )"), ("s", "CHECK (\"s\"\nIN ('a'))"),
                                 ("s.x", "CHECK (sax IN ('a'))"), ("s", "CHECK (s IN ())"), ("s", "CHECK (sIN ('a'))"),
                                 ("s", "CHECK (t IN ('b')), CHECK (s IN ('a'))"), ("s", "CHECK (s IN ('a', 'b'"), ("é", "check (É in ('x'))"),
                                 ("s", "CHECK (\"s IN ('a'))"), ("s", "CHECK(s IN('a\\'b', 'c'))"), ("s", "no check here")] {
            add("checkInList", nil, [column, create], SQLText.checkInList(column: column, in: create))
        }
        for text in ["'a','b''c'", "'a\\'b', x 'c'", "", "'", "''", "'unterminated", "enum('x', 'y')", "'é\\"] {
            add("quotedList", nil, [text], SQLText.quotedList(text))
        }
        designs()

        let lines = try cases.map { c -> String in
            String(decoding: try JSONSerialization.data(withJSONObject: c, options: [.sortedKeys, .withoutEscapingSlashes]), as: UTF8.self)
        }
        let path = ProcessInfo.processInfo.environment["PARITY_OUT"] ?? NSTemporaryDirectory() + "parity.json"
        try ("[\n" + lines.joined(separator: ",\n") + "\n]\n").write(toFile: path, atomically: true, encoding: .utf8)
        print("wrote \(cases.count) cases to \(path)")
    }

    private func pages(_ d: Dialect) {
        let tables: [TableRef] = [TableRef(schema: nil, name: "t"), TableRef(schema: "s", name: "we\"ird")]
        let orders: [[(column: String, ascending: Bool)]] = [[], [("a", true)], [("a", false), ("b`]", true)]]
        for table in tables {
            for filter in [nil, "", "x = 1"] as [String?] {
                for order in orders {
                    for (limit, offset) in [(300, 0), (10, 20)] {
                        add("selectPage", d.kind, [table.schema, table.name, filter, order.map { [$0.column, $0.ascending] as [Any] }, limit, offset],
                            d.selectPage(table, filter: filter, order: order, limit: limit, offset: offset))
                    }
                }
                add("count", d.kind, [table.schema, table.name, filter], d.count(table, filter: filter))
            }
        }
    }

    private func filters(_ d: Dialect) {
        let filterValues = ["50%_\\x", "it's", "1, 2,,3 , ", ",", "", "a > 1", " \n ", "42", "ü😀"]
        for op in Filter.Op.allCases {
            for value in filterValues {
                for column in ["name", "", Filter.anyColumn] {
                    let f = Filter(column: column, op: op, value: value)
                    add("where", d.kind, [[[column, op.rawValue, value, true]], [String: String]()], d.whereClause([f]))
                    add("where", d.kind, [[[column, op.rawValue, value, true]], ["name": "integer"]], d.whereClause([f], types: ["name": "integer"]))
                }
            }
        }
        let all: [[Any]] = [["a", "=", "1", true], ["b", "is NULL", "", false], ["", "SQL", "x < 2", true], ["c", "contains", "z", true]]
        let built = all.map { a -> Filter in
            var f = Filter(column: a[0] as! String, op: Filter.Op(rawValue: a[1] as! String)!, value: a[2] as! String)
            f.enabled = a[3] as! Bool
            return f
        }
        add("where", d.kind, [all, ["a": "int4"]], d.whereClause(built, types: ["a": "int4"]))
        add("where", d.kind, [[[Any]](), [String: String]()], d.whereClause([]))
    }

    private func edits(_ d: Dialect) {
        let columns = [ResultColumn(name: "id", typeName: "integer"), ResultColumn(name: "name", typeName: "text"),
                       ResultColumn(name: "data", typeName: "bytea", isBinary: true), ResultColumn(name: "n", typeName: "numeric(10,2)")]
        var changes = ChangeSet()
        changes.set(row: 0, column: 1, value: "O'Brien \\ 😀\nHOST x", original: ["1", "Ob", "0x00", "1.5"])
        changes.set(row: 0, column: 3, value: "2.5", original: ["1", "Ob", "0x00", "1.5"])
        changes.set(row: 1, column: 1, value: nil, original: ["2", "B", nil, nil])
        changes.set(row: 1, column: 2, value: "0xBEEF", original: ["2", "B", nil, nil])
        changes.delete(row: 2, original: ["3", "C", "\\x0a0b", "0"])
        changes.delete(row: 3, original: [nil, "D", nil, nil])
        changes.set(row: 4, column: 1, value: "gone", original: ["5", "E", nil, nil])
        changes.delete(row: 4, original: ["5", "E", nil, nil])
        changes.inserts.append(.init(values: [1: "new\r\nline", 2: "0x00", 3: " 7 "]))
        changes.inserts.append(.init(values: [:]))
        changes.inserts.append(.init(values: [1: nil]))
        let encoded: [String: Any] = [
            "updates": Dictionary(uniqueKeysWithValues: changes.updates.map { (String($0.key), Dictionary(uniqueKeysWithValues: $0.value.map { (String($0.key), $0.value as Any? ?? NSNull()) })) }),
            "deletes": changes.deletes.sorted(),
            "inserts": changes.inserts.map { Dictionary(uniqueKeysWithValues: $0.values.map { (String($0.key), $0.value as Any? ?? NSNull()) }) },
            "originals": Dictionary(uniqueKeysWithValues: changes.originals.map { (String($0.key), $0.value.map { $0 as Any? ?? NSNull() }) }),
        ]
        let cols = columns.map { [$0.name, $0.typeName, $0.isBinary] as [Any] }
        for (schema, pk) in [("public", ["id"]), (nil, ["id", "name"]), (nil, [String]()), (nil, ["missing"])] as [(String?, [String])] {
            let table = TableRef(schema: schema, name: "people")
            add("statements", d.kind, [schema, "people", encoded, cols, pk],
                attempt { try d.statements(for: changes, table: table, columns: columns, primaryKey: pk) })
        }
        var onlyInserts = ChangeSet()
        onlyInserts.inserts.append(.init(values: [:]))
        let encodedInserts: [String: Any] = ["updates": [String: Any](), "deletes": [Int](), "inserts": [[String: Any]()], "originals": [String: Any]()]
        add("statements", d.kind, [nil, "t", encodedInserts, cols, [String]()],
            attempt { try d.statements(for: onlyInserts, table: TableRef(schema: nil, name: "t"), columns: columns, primaryKey: []) })
        let rows: [[String?]] = [["1", "a'b", "0xFF", "2"], [nil, nil, nil, nil], ["3", "x\ny", "nothex", " 4 "]]
        add("insertStatements", d.kind, ["s", "t", cols, rows.map { $0.map { $0 as Any? ?? NSNull() } }],
            d.insertStatements(table: TableRef(schema: "s", name: "t"), columns: columns, rows: rows))
    }

    // MARK: Designs

    private func enc(_ t: TableDesign) -> [String: Any] {
        [
            "schema": t.table.schema as Any? ?? NSNull(), "name": t.table.name, "primaryKeyName": t.primaryKeyName as Any? ?? NSNull(),
            "columns": t.columns.map { ["original": $0.original as Any? ?? NSNull(), "name": $0.name, "type": $0.type, "nullable": $0.nullable,
                                        "defaultValue": $0.defaultValue, "comment": $0.comment, "primaryKey": $0.primaryKey, "extra": $0.extra] as [String: Any] },
            "indexes": t.indexes.map { ["original": $0.original as Any? ?? NSNull(), "name": $0.name, "columns": $0.columns, "unique": $0.unique,
                                        "isConstraint": $0.isConstraint] as [String: Any] },
            "foreignKeys": t.foreignKeys.map { ["original": $0.original as Any? ?? NSNull(), "name": $0.name, "columns": $0.columns, "refTable": $0.refTable,
                                                "refSchema": $0.refSchema as Any? ?? NSNull(), "refColumns": $0.refColumns, "onUpdate": $0.onUpdate,
                                                "onDelete": $0.onDelete] as [String: Any] },
        ]
    }

    private func design(_ kind: DatabaseKind, _ original: TableDesign?, _ draft: TableDesign) {
        add("design", kind, [original.map(enc) as Any? ?? NSNull(), enc(draft)],
            attempt { try Dialect(kind: kind).designStatements(original: original, draft: draft) })
    }

    private func sample(schema: String?) -> TableDesign {
        TableDesign(table: TableRef(schema: schema, name: "people"), columns: [
            .init(original: "id", name: "id", type: "integer", nullable: false, primaryKey: true),
            .init(original: "name", name: "name", type: "text", nullable: false),
            .init(original: "age", name: "age", type: "integer"),
            .init(original: "team", name: "team", type: "integer", comment: "The team"),
        ], indexes: [.init(original: "people_name", name: "people_name", columns: ["name"]),
                     .init(original: "people_uq", name: "people_uq", columns: ["age", "team"], unique: true, isConstraint: true)],
           foreignKeys: [.init(original: "people_team", name: "people_team", columns: ["team"], refTable: "teams", refSchema: schema, refColumns: ["id"])],
           primaryKeyName: "people_pkey")
    }

    private func designs() {
        for kind in DatabaseKind.allCases {
            let schema: String? = kind == .postgres || kind == .duckdb ? "public" : nil
            let o = sample(schema: schema)
            design(kind, o, o)

            var a = o
            a.renameColumn(a.columns[1].id, to: "full_name")
            a.columns[1].nullable = true
            a.columns[2].type = "bigint"
            a.columns[2].defaultValue = "0"
            a.columns[2].comment = "Years"
            a.columns[3].comment = ""
            a.columns.append(.init(name: "email", type: "text", nullable: false, defaultValue: "''", comment: "It's"))
            a.indexes[0].unique = true
            a.foreignKeys.append(.init(name: "people_boss", columns: ["age"], refTable: "people", refSchema: schema, refColumns: ["id"], onUpdate: "CASCADE", onDelete: "SET NULL"))
            design(kind, o, a)

            var b = o
            b.renameColumn(b.columns[1].id, to: "full_name")
            b.columns[1].primaryKey = true
            b.columns.remove(at: 2)
            b.indexes[0].name = "people_full_name"
            design(kind, o, b)

            var c = o
            c.renameColumn(c.columns[3].id, to: "squad")
            c.columns.append(.init(name: "email", type: "text"))
            c.indexes[0].name = "renamed_index"
            design(kind, o, c)

            var e = o
            e.foreignKeys = []
            e.indexes.remove(at: 1)
            e.columns[2].extra = "auto_increment"
            e.columns[0].defaultValue = "nextval('x')"
            design(kind, o, e)

            var f = o
            f.columns.remove(at: 3)
            f.foreignKeys = []
            design(kind, o, f)

            var g = o
            g.primaryKeyName = nil
            var g2 = g
            g2.columns[0].primaryKey = false
            design(kind, g, g2)

            var bad = o
            bad.columns.append(.init(name: "NAME", type: " "))
            bad.indexes.append(.init(name: "", columns: ["nope"]))
            design(kind, o, bad)

            var n = TableDesign.new(table: TableRef(schema: schema, name: "notes"), kind: kind)
            n.columns.append(.init(name: "body", type: "varchar(200)", nullable: false, defaultValue: "''", comment: "Text"))
            n.columns.append(.init(name: "made", type: "timestamp", defaultValue: "now()", extra: "identity"))
            n.indexes.append(.init(name: "notes_body", columns: ["body"], unique: true))
            n.foreignKeys.append(.init(name: "notes_people", columns: ["made"], refTable: "people", refSchema: "other", refColumns: ["id"], onDelete: "CASCADE"))
            design(kind, nil, n)

            var composite = TableDesign(table: TableRef(schema: nil, name: "pairs"), columns: [
                .init(name: "a", type: "integer", nullable: false, primaryKey: true), .init(name: "b", type: "INTEGER", primaryKey: true)])
            design(kind, nil, composite)
            composite.columns.remove(at: 1)
            design(kind, nil, composite)
            design(kind, nil, TableDesign(table: TableRef(schema: nil, name: "single"), columns: [.init(name: "a", type: "INTEGER", primaryKey: true, extra: "identity")]))
        }
    }
}
