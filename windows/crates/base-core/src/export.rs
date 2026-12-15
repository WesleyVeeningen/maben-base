//! `Export` from Store.swift and Formats.swift: results as CSV, TSV, JSON, Markdown and Excel, reading CSV back, and
//! where an exported table's file goes.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::connection::is_control;
use crate::formats::Zip;
use crate::model::{DatabaseError, DbResult, EditorKind, ResultColumn};

pub struct Export;

/// One sheet of an Excel workbook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet {
    pub name: String,
    pub columns: Vec<ResultColumn>,
    pub rows: Vec<Vec<Option<String>>>,
}

/// Names Windows keeps for devices, whatever extension follows them.
const DEVICE_NAMES: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2",
    "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// A number as a spreadsheet takes it: finite, so `inf` and `nan` stay text.
fn is_number(s: &str) -> bool {
    s.parse::<f64>().is_ok_and(f64::is_finite)
}

impl Export {
    /// True for text a spreadsheet would run as a formula when the file is opened: it starts with = + - @, a tab or a
    /// return. Numbers (-5, +3.2e4) are numbers, not formulas.
    pub fn looks_like_formula(s: &str) -> bool {
        matches!(s.chars().next(), Some('=' | '+' | '-' | '@' | '\t' | '\r')) && s.parse::<f64>().is_err()
    }

    /// `protect_formulas` puts an apostrophe in front of text a spreadsheet would run as a formula (a cell that says
    /// =HYPERLINK(…) or @SUM(…) is data here, but a command to Excel). The apostrophe is then part of the file, so it
    /// is a choice: without it, the file holds the values exactly as they are.
    pub fn csv(columns: &[ResultColumn], rows: &[Vec<Option<String>>], protect_formulas: bool) -> String {
        let field = |value: Option<&str>| -> String {
            let Some(value) = value else { return String::new() };
            let mut s = value.to_string();
            if protect_formulas && Self::looks_like_formula(&s) {
                s.insert(0, '\'');
            }
            if s.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s
            }
        };
        let mut out = columns.iter().map(|c| field(Some(&c.name))).collect::<Vec<_>>().join(",") + "\n";
        for row in rows {
            out += &row.iter().map(|v| field(v.as_deref())).collect::<Vec<_>>().join(",");
            out.push('\n');
        }
        out
    }

    /// A file name for a table: the name with everything taken out that could put the file somewhere else (slashes, a
    /// leading dot, "..") or that a Windows file name can't hold, and never a name Windows keeps for a device.
    pub fn file_name(name: &str) -> String {
        let mut out: String = name
            .chars()
            .map(|c| if is_control(c) || "/:\\<>\"|?*".contains(c) { '-' } else { c })
            .skip_while(|c| *c == '.' || *c == ' ')
            .collect();
        while out.len() > 200 {
            out.pop();
        }
        if out.is_empty() {
            return "table".into();
        }
        let stem = out.split('.').next().unwrap_or("").trim_end().to_lowercase();
        if DEVICE_NAMES.contains(&stem.as_str()) {
            out.insert(0, '_');
        }
        out
    }

    /// Where a table's file goes inside the folder you chose: a name made by `file_name`, numbered when two tables
    /// would get the same one, and checked to really be inside that folder.
    pub fn destination(folder: &Path, table: &str, extension: &str, taken: &mut HashSet<String>) -> DbResult<PathBuf> {
        let base = Self::file_name(table);
        let mut name = format!("{base}.{extension}");
        let mut n = 2;
        while !taken.insert(name.to_lowercase()) {
            name = format!("{base} {n}.{extension}");
            n += 1;
        }
        let path = folder.join(&name);
        if path.parent() != Some(folder) || path.file_name().and_then(|f| f.to_str()) != Some(name.as_str()) {
            let shown: String = table.chars().take(60).collect();
            return Err(DatabaseError::new(format!("The table {shown} can't be written as a file in that folder.")));
        }
        Ok(path)
    }

    pub fn tsv(columns: Option<&[ResultColumn]>, rows: &[Vec<Option<String>>]) -> String {
        let clean = |s: &Option<String>| s.as_deref().unwrap_or("NULL").replace(['\t', '\n'], " ");
        let mut lines: Vec<String> = Vec::new();
        if let Some(columns) = columns {
            lines.push(columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join("\t"));
        }
        lines.extend(rows.iter().map(|row| row.iter().map(clean).collect::<Vec<_>>().join("\t")));
        lines.join("\n")
    }

    /// An array of objects, keys in order, a missing value as null.
    pub fn json(columns: &[ResultColumn], rows: &[Vec<Option<String>>]) -> String {
        let objects: Vec<BTreeMap<&str, Option<&str>>> = rows
            .iter()
            .map(|row| {
                columns
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.name.as_str(), row.get(i).and_then(|v| v.as_deref())))
                    .collect()
            })
            .collect();
        serde_json::to_string_pretty(&objects).unwrap_or_default() + "\n"
    }

    pub fn markdown(columns: &[ResultColumn], rows: &[Vec<Option<String>>]) -> String {
        let cell =
            |s: Option<&str>| s.unwrap_or("NULL").replace('|', "\\|").replace("\r\n", "<br>").replace('\n', "<br>");
        let mut out = format!("| {} |\n", columns.iter().map(|c| cell(Some(&c.name))).collect::<Vec<_>>().join(" | "));
        out += &format!("|{}\n", " --- |".repeat(columns.len()));
        for row in rows {
            out += &format!("| {} |\n", row.iter().map(|v| cell(v.as_deref())).collect::<Vec<_>>().join(" | "));
        }
        out
    }

    /// Parses CSV (RFC 4180, comma or semicolon). The first row is the header.
    pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
        let first_line: String = text.chars().take_while(|c| *c != '\n' && *c != '\r').collect();
        let sep = if first_line.matches(';').count() > first_line.matches(',').count() { ';' } else { ',' };
        let mut chars: Vec<char> = text.chars().collect();
        if chars.first() == Some(&'\u{FEFF}') {
            chars.remove(0);
        }
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut row: Vec<String> = Vec::new();
        let mut field = String::new();
        let mut quoted = false;
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if quoted {
                if c == '"' {
                    if chars.get(i + 1) == Some(&'"') {
                        field.push('"');
                        i += 1;
                    } else {
                        quoted = false;
                    }
                } else {
                    field.push(c);
                }
            } else if c == '"' {
                quoted = true;
            } else if c == sep {
                row.push(std::mem::take(&mut field));
            } else if c == '\n' || c == '\r' {
                // \r\n is one line break.
                if c == '\r' && chars.get(i + 1) == Some(&'\n') {
                    i += 1;
                }
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            } else {
                field.push(c);
            }
            i += 1;
        }
        if !field.is_empty() || !row.is_empty() {
            row.push(field);
            rows.push(row);
        }
        rows.retain(|r| !(r.len() == 1 && r[0].is_empty()));
        rows
    }

    /// An Excel workbook (.xlsx), one sheet per result, header row in bold. Numbers in numeric columns stay numbers.
    pub fn xlsx(sheets: &[Sheet]) -> Vec<u8> {
        let mut used = HashSet::new();
        let names: Vec<String> = sheets
            .iter()
            .map(|sheet| {
                let mut n: String = sheet.name.chars().filter(|c| !"[]:*?/\\".contains(*c)).take(31).collect();
                if n.is_empty() {
                    n = "Sheet".into();
                }
                let mut candidate = n.clone();
                let mut k = 2;
                while !used.insert(candidate.to_lowercase()) {
                    candidate = format!("{} {k}", n.chars().take(28).collect::<String>());
                    k += 1;
                }
                candidate
            })
            .collect();
        const HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
        let indices = 1..=names.len();
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        let overrides: String = indices
            .clone()
            .map(|i| format!(r#"<Override PartName="/xl/worksheets/sheet{i}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#))
            .collect();
        files.push((
            "[Content_Types].xml".into(),
            format!(
                "{HEAD}\n{}{overrides}</Types>",
                concat!(
                    r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
                    r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
                    r#"<Default Extension="xml" ContentType="application/xml"/>"#,
                    r#"<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>"#,
                    r#"<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>"#,
                )
            )
            .into_bytes(),
        ));
        files.push((
            "_rels/.rels".into(),
            format!(
                "{HEAD}\n{}",
                concat!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
                    r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>"#,
                    "</Relationships>"
                )
            )
            .into_bytes(),
        ));
        let sheet_list: String = names
            .iter()
            .enumerate()
            .map(|(i, name)| format!(r#"<sheet name="{}" sheetId="{}" r:id="rId{}"/>"#, Self::xml(name), i + 1, i + 1))
            .collect();
        files.push((
            "xl/workbook.xml".into(),
            format!(
                r#"{HEAD}
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{sheet_list}</sheets></workbook>"#
            )
            .into_bytes(),
        ));
        let sheet_rels: String = indices
            .clone()
            .map(|i| format!(r#"<Relationship Id="rId{i}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{i}.xml"/>"#))
            .collect();
        files.push((
            "xl/_rels/workbook.xml.rels".into(),
            format!(
                r#"{HEAD}
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{sheet_rels}<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#,
                names.len() + 1
            )
            .into_bytes(),
        ));
        files.push((
            "xl/styles.xml".into(),
            format!(
                "{HEAD}\n{}",
                concat!(
                    r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
                    r#"<fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font></fonts>"#,
                    r#"<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>"#,
                    r#"<borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>"#,
                    r#"<cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>"#,
                    r#"<cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/></cellXfs>"#,
                    "</styleSheet>"
                )
            )
            .into_bytes(),
        ));
        for (i, sheet) in sheets.iter().enumerate() {
            files.push((format!("xl/worksheets/sheet{}.xml", i + 1), Self::worksheet(sheet)));
        }
        Zip::archive(&files)
    }

    fn worksheet(sheet: &Sheet) -> Vec<u8> {
        let numeric: Vec<bool> =
            sheet.columns.iter().map(|c| EditorKind::for_type(&c.type_name, None) == EditorKind::Number).collect();
        // A1, B1, …, Z1, AA1.
        let cell_ref = |col: usize, row: usize| -> String {
            let mut n = col + 1;
            let mut letters = Vec::new();
            while n > 0 {
                letters.push(b'A' + ((n - 1) % 26) as u8);
                n = (n - 1) / 26;
            }
            letters.reverse();
            format!("{}{row}", String::from_utf8(letters).unwrap_or_default())
        };
        let text = |s: &str, r: &str, bold: bool| -> String {
            let clipped: String = s.chars().take(32_000).collect();
            format!(
                r#"<c r="{r}" t="inlineStr"{}><is><t xml:space="preserve">{}</t></is></c>"#,
                if bold { r#" s="1""# } else { "" },
                Self::xml(&clipped)
            )
        };
        let mut out = String::from(concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
            r#"<sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews><sheetData>"#,
        ));
        out += r#"<row r="1">"#;
        for (c, column) in sheet.columns.iter().enumerate() {
            out += &text(&column.name, &cell_ref(c, 1), true);
        }
        out += "</row>";
        for (r, row) in sheet.rows.iter().enumerate() {
            out += &format!(r#"<row r="{}">"#, r + 2);
            for (c, value) in row.iter().enumerate() {
                let Some(value) = value else { continue };
                if numeric.get(c) == Some(&true) && is_number(value) {
                    out += &format!(r#"<c r="{}"><v>{value}</v></c>"#, cell_ref(c, r + 2));
                } else {
                    out += &text(value, &cell_ref(c, r + 2), false);
                }
            }
            out += "</row>";
        }
        out += "</sheetData></worksheet>";
        out.into_bytes()
    }

    /// Text as XML: & < > " escaped, and the control characters XML 1.0 doesn't allow left out.
    pub fn xml(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            match c {
                '&' => out += "&amp;",
                '<' => out += "&lt;",
                '>' => out += "&gt;",
                '"' => out += "&quot;",
                '\t' | '\n' | '\r' => out.push(c),
                c if (c as u32) >= 0x20 && c != '\u{FFFE}' && c != '\u{FFFF}' => out.push(c),
                _ => {}
            }
        }
        out
    }
}
