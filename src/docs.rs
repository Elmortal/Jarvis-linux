//! Документы .docx и таблицы .xlsx по описанию: содержание пишет ИИ, файл собираем сами.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value as Json;

use crate::ai::Ai;
use crate::catalog::user_dir;
use crate::sys::{Fail, Res, demo, fail, home};
use crate::zip;

const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006";

fn escape(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control() || matches!(c, '\t' | '\n')).collect();
    clean.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn write(path: &Path, bytes: Vec<u8>) -> Res<()> {
    std::fs::write(path, bytes).map_err(|e| Fail(format!("Не удалось сохранить {}: {e}", path.display())))
}

fn target(title: &str, ext: &str) -> Res<PathBuf> {
    let dir = user_dir("DOCUMENTS").filter(|d| *d != home()).unwrap_or_else(|| home().join("Documents"));
    std::fs::create_dir_all(&dir).map_err(|e| Fail(format!("Нет папки для документов: {e}")))?;
    let name: String = title.chars().filter(|c| c.is_alphanumeric() || c.is_whitespace() || "_-".contains(*c)).take(50).collect();
    let name = if name.trim().is_empty() { "Документ" } else { name.trim() };
    let path = dir.join(format!("{name}{ext}"));
    Ok(if path.exists() { dir.join(format!("{name} {}{ext}", chrono::Local::now().format("%H-%M-%S"))) } else { path })
}

fn package(main: &str, files: Vec<(&str, String)>) -> Vec<u8> {
    let base = "application/vnd.openxmlformats-officedocument.";
    let kind = |file: &str| {
        Some(match file {
            "word/document.xml" => "wordprocessingml.document.main+xml",
            "word/styles.xml" => "wordprocessingml.styles+xml",
            "xl/workbook.xml" => "spreadsheetml.sheet.main+xml",
            "xl/worksheets/sheet1.xml" => "spreadsheetml.worksheet+xml",
            "xl/styles.xml" => "spreadsheetml.styles+xml",
            _ => return None,
        })
    };
    let types: String =
        files.iter().filter_map(|(f, _)| Some(format!("<Override PartName=\"/{f}\" ContentType=\"{base}{}\"/>", kind(f)?))).collect();
    let mut all = vec![
        (
            "[Content_Types].xml",
            format!(
                "{XML}<Types xmlns=\"{PKG}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
                 <Default Extension=\"xml\" ContentType=\"application/xml\"/>{types}</Types>"
            ),
        ),
        (
            "_rels/.rels",
            format!("{XML}<Relationships xmlns=\"{PKG}/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"{main}\"/></Relationships>"),
        ),
    ];
    all.extend(files.into_iter().map(|(name, body)| (name, format!("{XML}{body}"))));
    zip::pack(&all)
}

// --- текст ------------------------------------------------------------------

fn runs(text: &str) -> String {
    let run = |text: &str, bold: bool| {
        if text.is_empty() {
            return String::new();
        }
        let style = if bold { "<w:rPr><w:b/></w:rPr>" } else { "" };
        format!("<w:r>{style}<w:t xml:space=\"preserve\">{}</w:t></w:r>", escape(text))
    };
    let parts: Vec<&str> = text.split("**").collect();
    // Нечётный кусок между парами звёздочек — жирный; незакрытую пару оставляем как есть
    let closed = parts.len() % 2 == 1;
    if closed { parts.iter().enumerate().map(|(i, p)| run(p, i % 2 == 1)).collect() } else { run(text, false) }
}

/// Понимает заголовки #, списки и **жирный** — ровно то, что просим у ИИ.
pub fn docx(markdown: &str) -> Vec<u8> {
    static LINE: LazyLock<[Regex; 2]> =
        LazyLock::new(|| [r"^(#{1,3})\s+(.*)$", r"^\s*(?:[-*•]|(\d+[.)]))\s+(.*)$"].map(|r| Regex::new(r).unwrap()));
    let mut body = String::new();
    for line in markdown.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
        body += &if let Some(m) = LINE[0].captures(line) {
            format!("<w:p><w:pPr><w:pStyle w:val=\"Heading{}\"/></w:pPr>{}</w:p>", m[1].len(), runs(&m[2]))
        } else if let Some(m) = LINE[1].captures(line) {
            let mark = m.get(1).map_or("•", |m| m.as_str());
            format!("<w:p><w:pPr><w:ind w:left=\"567\" w:hanging=\"283\"/></w:pPr>{}</w:p>", runs(&format!("{mark} {}", &m[2])))
        } else {
            format!("<w:p>{}</w:p>", runs(line))
        };
    }
    let ns = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"";
    let heads: String = [(1, 36), (2, 30), (3, 26)]
        .iter()
        .map(|(n, size)| {
            format!(
                "<w:style w:type=\"paragraph\" w:styleId=\"Heading{n}\"><w:name w:val=\"heading {n}\"/><w:basedOn w:val=\"Normal\"/>\
                 <w:pPr><w:keepNext/><w:spacing w:before=\"{}\" w:after=\"80\"/><w:outlineLvl w:val=\"{}\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"{size}\"/></w:rPr></w:style>",
                240 - n * 20,
                n - 1
            )
        })
        .collect();
    package(
        "word/document.xml",
        vec![
            ("word/document.xml", format!("<w:document {ns}><w:body>{body}</w:body></w:document>")),
            (
                "word/styles.xml",
                format!(
                    "<w:styles {ns}><w:docDefaults><w:pPrDefault><w:pPr><w:spacing w:after=\"120\" w:line=\"276\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults>\
                     <w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:rPr><w:sz w:val=\"24\"/></w:rPr></w:style>{heads}</w:styles>"
                ),
            ),
            (
                "word/_rels/document.xml.rels",
                format!("<Relationships xmlns=\"{PKG}/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/styles\" Target=\"styles.xml\"/></Relationships>"),
            ),
        ],
    )
}

// --- таблица ----------------------------------------------------------------

fn column(mut n: usize) -> String {
    let mut name = String::new();
    loop {
        name.insert(0, char::from(b'A' + (n % 26) as u8));
        if n < 26 {
            return name;
        }
        n = n / 26 - 1;
    }
}

pub fn xlsx(rows: &[Vec<Json>]) -> Vec<u8> {
    let shown = |v: &Json| v.as_str().map_or_else(|| if v.is_null() { String::new() } else { v.to_string() }, String::from);
    let count = rows.iter().map(Vec::len).max().unwrap_or(0);
    let cols: String = (0..count)
        .map(|c| {
            let width = rows.iter().filter_map(|r| r.get(c)).map(|v| shown(v).chars().count()).max().unwrap_or(0).min(60) + 3;
            format!("<col min=\"{0}\" max=\"{0}\" width=\"{width}\" customWidth=\"1\"/>", c + 1)
        })
        .collect();
    let mut body = String::new();
    for (i, row) in rows.iter().enumerate() {
        let style = if i == 0 { " s=\"1\"" } else { "" };
        let cells = row.iter().enumerate().map(|(j, value)| {
            let place = format!("{}{}", column(j), i + 1);
            match value {
                Json::Number(n) => format!("<c r=\"{place}\"{style}><v>{n}</v></c>"),
                Json::String(s) if s.starts_with('=') => format!("<c r=\"{place}\"{style}><f>{}</f></c>", escape(&s[1..])),
                other => format!("<c r=\"{place}\" t=\"inlineStr\"{style}><is><t>{}</t></is></c>", escape(&shown(other))),
            }
        });
        body += &format!("<row r=\"{}\">{}</row>", i + 1, cells.collect::<String>());
    }
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    package(
        "xl/workbook.xml",
        vec![
            (
                "xl/workbook.xml",
                format!("<workbook xmlns=\"{ns}\" xmlns:r=\"{REL}\"><sheets><sheet name=\"Лист1\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"),
            ),
            (
                "xl/worksheets/sheet1.xml",
                format!(
                    "<worksheet xmlns=\"{ns}\"><sheetViews><sheetView workbookViewId=\"0\"><pane ySplit=\"1\" topLeftCell=\"A2\" state=\"frozen\"/></sheetView></sheetViews>\
                     <cols>{cols}</cols><sheetData>{body}</sheetData></worksheet>"
                ),
            ),
            (
                "xl/styles.xml",
                format!(
                    "<styleSheet xmlns=\"{ns}\"><fonts count=\"2\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font><font><b/><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts>\
                     <fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills><borders count=\"1\"><border/></borders>\
                     <cellStyleXfs count=\"1\"><xf/></cellStyleXfs><cellXfs count=\"2\"><xf fontId=\"0\"/><xf fontId=\"1\" applyFont=\"1\"/></cellXfs></styleSheet>"
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    "<Relationships xmlns=\"{PKG}/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/worksheet\" Target=\"worksheets/sheet1.xml\"/>\
                     <Relationship Id=\"rId2\" Type=\"{REL}/styles\" Target=\"styles.xml\"/></Relationships>"
                ),
            ),
        ],
    )
}

// --- запросы к ИИ -----------------------------------------------------------

pub fn make_text(ai: &Ai, topic: &str) -> Res<PathBuf> {
    let text = ai.complete(
        &format!(
            "Составь документ: {topic}. Верни только текст документа на русском в Markdown: первая строка — заголовок с «# », \
             дальше разделы «## », абзацы и списки. Без пояснений от себя."
        ),
        3000,
        true,
    )?;
    if demo() {
        return Ok(PathBuf::from(format!("{topic}.docx")));
    }
    let title = text.lines().find_map(|l| l.strip_prefix("# ")).unwrap_or(topic);
    let path = target(title, ".docx")?;
    write(&path, docx(&text))?;
    Ok(path)
}

pub fn make_table(ai: &Ai, topic: &str) -> Res<PathBuf> {
    let text = ai.complete(
        &format!(
            "Составь таблицу: {topic}. Верни только JSON вида {{\"title\": \"…\", \"rows\": [[\"Заголовок 1\", \"Заголовок 2\"], [\"значение\", 10]]}}. \
             Числа — числами, итоги — формулами Excel вида \"=SUM(B2:B9)\"."
        ),
        3000,
        true,
    )?;
    if demo() {
        return Ok(PathBuf::from(format!("{topic}.xlsx")));
    }
    let data: Json = text.find('{').zip(text.rfind('}')).and_then(|(a, b)| serde_json::from_str(text.get(a..=b)?).ok()).unwrap_or_default();
    let rows: Vec<Vec<Json>> =
        data["rows"].as_array().into_iter().flatten().filter_map(|r| r.as_array().filter(|r| !r.is_empty()).cloned()).collect();
    if rows.is_empty() {
        return fail("ИИ вернул таблицу в непонятном виде. Попробуйте ещё раз или смените модель");
    }
    let path = target(data["title"].as_str().unwrap_or(topic), ".xlsx")?;
    write(&path, xlsx(&rows))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pieces() {
        assert_eq!([0, 25, 26, 701, 702].map(column), ["A", "Z", "AA", "ZZ", "AAA"]);
        assert_eq!(runs("a **b** <c>").matches("<w:b/>").count(), 1);
        assert!(runs("a ** b").contains("a ** b"));
        let dir = std::env::temp_dir().join(format!("jarvis-docs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.docx"), docx("# Отчёт\n\nТекст **важный** & нужный\n- пункт\n1. первый")).unwrap();
        std::fs::write(dir.join("a.xlsx"), xlsx(&[vec![json!("Имя"), json!("Сумма")], vec![json!("А"), json!(10)], vec![json!("Итого"), json!("=SUM(B2:B2)")]])).unwrap();
        zip::Archive::open(&dir.join("a.docx")).unwrap().unpack(&dir, |_| true).unwrap();
        zip::Archive::open(&dir.join("a.xlsx")).unwrap().unpack(&dir, |_| true).unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        let (text, table) = (read("word/document.xml"), read("xl/worksheets/sheet1.xml"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(text.contains("Heading1") && text.contains("&amp; нужный") && text.contains("1. первый"));
        assert!(table.contains("<f>SUM(B2:B2)</f>") && table.contains("<c r=\"B2\"><v>10</v></c>"));
    }
}
