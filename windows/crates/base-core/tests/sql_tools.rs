//! SQLTools.swift: lexer, formatter, parameters, aliases and snippets. Ported from SQLToolsTests (ToolsTests.swift).

use base_core::sql_tools::{self, TokenKind};

#[test]
fn formatter() {
    let out = sql_tools::format(
        "select a, b from t join u on u.id = t.u_id where a = 1 and b in (select x from y) order by a; insert into t (a) values (1)",
    );
    assert_eq!(
        out,
        "SELECT\n  a,\n  b\nFROM t\nJOIN u ON u.id = t.u_id\nWHERE a = 1\n  AND b IN (\n    SELECT x\n    FROM y\n  )\n\
         ORDER BY a;\n\nINSERT INTO t (a)\nVALUES (1)\n"
    );
    // Strings, quoted names, casts and comments survive untouched.
    let tricky = "select 'from x where' as \"Select\", a::int -- keep me\nfrom t";
    let formatted = sql_tools::format(tricky);
    assert!(formatted.contains("'from x where'"));
    assert!(formatted.contains("\"Select\""));
    assert!(formatted.contains("a::int"));
    assert!(formatted.contains("-- keep me"));
    assert_eq!(sql_tools::format(&formatted), formatted, "formatting twice changes nothing");
}

#[test]
fn formatter_handles_between_joins_and_empty_text() {
    assert_eq!(
        sql_tools::format("select * from a left join b using (id) where x between 1 and 2 and y = 3 or z"),
        "SELECT *\nFROM a\nLEFT JOIN b USING (id)\nWHERE x BETWEEN 1 AND 2\n  AND y = 3\n  OR z\n"
    );
    assert_eq!(sql_tools::format(""), "\n");
    assert_eq!(sql_tools::format("select distinct a, b from t"), "SELECT DISTINCT\n  a,\n  b\nFROM t\n");
}

#[test]
fn lexer_keeps_strings_comments_and_dollar_bodies_whole() {
    let sql = "select 'a''b', $q$x;y$q$ -- c\n/* d */ :p $1 a::int x->>'k' 1.5e+3 .5 t.c";
    let tokens: Vec<(TokenKind, &str)> =
        sql_tools::tokens(sql).iter().map(|t| (t.kind, &sql[t.offset..t.offset + t.text.len()])).collect();
    let want = [
        (TokenKind::Word, "select"),
        (TokenKind::Space, " "),
        (TokenKind::String, "'a''b'"),
        (TokenKind::Comma, ","),
        (TokenKind::Space, " "),
        (TokenKind::String, "$q$x;y$q$"),
        (TokenKind::Space, " "),
        (TokenKind::Comment, "-- c"),
        (TokenKind::Space, "\n"),
        (TokenKind::Comment, "/* d */"),
        (TokenKind::Space, " "),
        (TokenKind::Param, ":p"),
        (TokenKind::Space, " "),
        (TokenKind::Param, "$1"),
        (TokenKind::Space, " "),
        (TokenKind::Word, "a"),
        (TokenKind::Op, "::"),
        (TokenKind::Word, "int"),
        (TokenKind::Space, " "),
        (TokenKind::Word, "x"),
        (TokenKind::Op, "->>"),
        (TokenKind::String, "'k'"),
        (TokenKind::Space, " "),
        (TokenKind::Number, "1.5e+3"),
        (TokenKind::Space, " "),
        (TokenKind::Number, ".5"),
        (TokenKind::Space, " "),
        (TokenKind::Word, "t"),
        (TokenKind::Dot, "."),
        (TokenKind::Word, "c"),
    ];
    assert_eq!(tokens, want);
    // Every token is the text it covers, so the tokens put back together are the source.
    let joined: String = sql_tools::tokens(sql).iter().map(|t| t.text.as_str()).collect();
    assert_eq!(joined, sql);
    // An unterminated string or comment runs to the end.
    assert_eq!(sql_tools::tokens("'abc").last().map(|t| t.kind), Some(TokenKind::String));
    assert_eq!(sql_tools::tokens("/* abc").last().map(|t| t.text.as_str()), Some("/* abc"));
}

#[test]
fn non_ascii_text_splits_lexes_and_formats() {
    let sql = "select 'ü😀' as \"名前\", é from t";
    let tokens = sql_tools::tokens(sql);
    assert_eq!(tokens.iter().map(|t| t.text.as_str()).collect::<String>(), sql);
    assert!(tokens.iter().any(|t| t.kind == TokenKind::Word && t.text == "é"));
    assert_eq!(sql_tools::format(sql), "SELECT\n  'ü😀' AS \"名前\",\n  é\nFROM t\n");
    // A backslash before a multi-byte char inside a string doesn't cut the char.
    let tricky = "select 'a\\é' x";
    assert_eq!(sql_tools::tokens(tricky).iter().map(|t| t.text.as_str()).collect::<String>(), tricky);
}
