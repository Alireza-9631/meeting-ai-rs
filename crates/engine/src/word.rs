//! A Word file (.docx) with the minutes and the transcript. The minutes
//! come as the page's Markdown blocks (`ui/markdown.js`), so that Word and
//! the page show the same thing; everything they hold is written as text.

use std::fmt::Write as _;
use std::io::{Cursor, Write as _};

use anyhow::Result;
use meetingai_core::lang;
use meetingai_core::text::Segment;
use serde_json::Value;
use zip::write::SimpleFileOptions;

const NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
/// Width of the text on an A4 page with 2 cm margins, in twentieths of a point.
const WIDTH: usize = 9638;
/// Word's number for the bullets; the numbered lists come after.
const BULLETS: usize = 1;

pub struct Page<'a> {
    pub title: &'a str,
    /// Under the title: the date.
    pub about: &'a str,
    pub minutes: &'a [Value],
    pub lines: &'a [Segment],
}

/// Text for XML: markup escaped, and the characters XML forbids left out.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            '\n' | '\t' => out.push(' '),
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

fn run(text: &str, props: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let props = if props.is_empty() { String::new() } else { format!("<w:rPr>{props}</w:rPr>") };
    format!("<w:r>{props}<w:t xml:space=\"preserve\">{}</w:t></w:r>", esc(text))
}

/// Marked pieces of a line: `[{t: "text"|"b"|"i"|"code", s: text or pieces}]`.
fn spans(v: &Value, bold: bool, italic: bool) -> String {
    let mut out = String::new();
    for p in v.as_array().into_iter().flatten() {
        let kind = p["t"].as_str().unwrap_or("");
        match &p["s"] {
            Value::String(s) => {
                // in the order Word's schema wants
                let mut props = String::new();
                if kind == "code" {
                    props += "<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/>";
                }
                if bold {
                    props += "<w:b/>";
                }
                if italic {
                    props += "<w:i/>";
                }
                out += &run(s, &props);
            }
            inner => out += &spans(inner, bold || kind == "b", italic || kind == "i"),
        }
    }
    out
}

fn para(props: &str, runs: &str) -> String {
    let props = if props.is_empty() { String::new() } else { format!("<w:pPr>{props}</w:pPr>") };
    format!("<w:p>{props}{runs}</w:p>")
}

fn style(name: &str) -> String {
    format!("<w:pStyle w:val=\"{name}\"/>")
}

/// The body, and the first number of each numbered list.
#[derive(Default)]
struct Doc {
    body: String,
    starts: Vec<u64>,
}

impl Doc {
    fn list(&mut self, b: &Value) {
        // the Word list of each depth; a shallower item ends the deeper ones
        let mut open: Vec<Option<usize>> = Vec::new();
        for it in b["items"].as_array().into_iter().flatten() {
            let depth = it["depth"].as_u64().unwrap_or(0).min(3) as usize;
            open.resize(depth + 1, None);
            let num = if it["kind"] == "ol" {
                *open[depth].get_or_insert_with(|| {
                    let first = if depth == 0 { b["start"].as_u64().unwrap_or(1).min(999) } else { 1 };
                    self.starts.push(first);
                    BULLETS + self.starts.len()
                })
            } else {
                BULLETS
            };
            let mark = match it["done"].as_bool() {
                Some(true) => run("☑ ", ""),
                Some(false) => run("☐ ", ""),
                None => String::new(),
            };
            let props = format!(
                "{}<w:numPr><w:ilvl w:val=\"{depth}\"/><w:numId w:val=\"{num}\"/></w:numPr>",
                style("ListParagraph")
            );
            self.body += &para(&props, &(mark + &spans(&it["s"], false, false)));
        }
    }

    fn table(&mut self, b: &Value) {
        let head = cells(&b["head"]);
        let rows: Vec<&[Value]> = cells(&b["rows"]).iter().map(cells).collect();
        let cols = rows.iter().map(|r| r.len()).chain([head.len()]).max().unwrap_or(0);
        if cols == 0 {
            return;
        }
        let w = WIDTH / cols;
        let mut borders = String::new();
        for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
            let _ = write!(borders, "<w:{side} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A0A8A6\"/>");
        }
        let _ = write!(
            self.body,
            "<w:tbl><w:tblPr><w:tblW w:w=\"{}\" w:type=\"dxa\"/><w:tblBorders>{borders}</w:tblBorders>\
             <w:tblCellMar><w:left w:w=\"100\" w:type=\"dxa\"/><w:right w:w=\"100\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr>\
             <w:tblGrid>{}</w:tblGrid>",
            w * cols,
            format!("<w:gridCol w:w=\"{w}\"/>").repeat(cols)
        );
        self.body += &row(head, cols, w, true);
        for r in rows {
            self.body += &row(r, cols, w, false);
        }
        // Word wants a paragraph after a table
        self.body += "</w:tbl><w:p/>";
    }

    fn block(&mut self, b: &Value) {
        match b["type"].as_str().unwrap_or("") {
            "h" => {
                // under « Compte-rendu »
                let level = b["level"].as_u64().unwrap_or(1).clamp(1, 4) + 1;
                self.body += &para(&style(&format!("Heading{level}")), &spans(&b["s"], false, false));
            }
            "p" => {
                let lines: Vec<String> = cells(&b["lines"]).iter().map(|l| spans(l, false, false)).collect();
                self.body += &para("", &lines.join("<w:r><w:br/></w:r>"));
            }
            "quote" => self.body += &para(&style("Quote"), &spans(&b["s"], false, false)),
            "hr" => {
                let line = "<w:pBdr><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"1\" w:color=\"A0A8A6\"/></w:pBdr>";
                self.body += &para(line, "");
            }
            "table" => self.table(b),
            "ul" | "ol" => self.list(b),
            _ => {}
        }
    }
}

fn cells(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn row(r: &[Value], cols: usize, w: usize, head: bool) -> String {
    let mut out = String::from(if head { "<w:tr><w:trPr><w:tblHeader/></w:trPr>" } else { "<w:tr>" });
    let shade = if head { "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"E8EEEC\"/>" } else { "" };
    for i in 0..cols {
        let text = spans(r.get(i).unwrap_or(&Value::Null), head, false);
        let text = para("<w:spacing w:before=\"40\" w:after=\"40\"/>", &text);
        let _ = write!(out, "<w:tc><w:tcPr><w:tcW w:w=\"{w}\" w:type=\"dxa\"/>{shade}</w:tcPr>{text}</w:tc>");
    }
    out + "</w:tr>"
}

/// 05:07, or 1:05:07 after an hour (as on the page).
fn clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    match s / 3600 {
        0 => format!("{:02}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s % 3600 / 60, s % 60),
    }
}

fn styles() -> String {
    let lang = lang::w("fr-FR", "en-GB");
    let mut out = format!(
        "{HEAD}<w:styles xmlns:w=\"{NS}\"><w:docDefaults><w:rPrDefault><w:rPr>\
         <w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:eastAsia=\"Calibri\" w:cs=\"Calibri\"/>\
         <w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/><w:lang w:val=\"{lang}\"/></w:rPr></w:rPrDefault>\
         <w:pPrDefault><w:pPr><w:spacing w:after=\"120\" w:line=\"264\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault>\
         </w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style>"
    );
    let mut add = |id: &str, name: &str, ppr: &str, rpr: &str| {
        let _ = write!(
            out,
            "<w:style w:type=\"paragraph\" w:styleId=\"{id}\"><w:name w:val=\"{name}\"/><w:basedOn w:val=\"Normal\"/>\
             <w:qFormat/><w:pPr>{ppr}</w:pPr><w:rPr>{rpr}</w:rPr></w:style>"
        );
    };
    add("Title", "Title", "<w:spacing w:after=\"60\"/>", "<w:b/><w:sz w:val=\"40\"/><w:szCs w:val=\"40\"/>");
    add("Subtitle", "Subtitle", "<w:spacing w:after=\"240\"/>", "<w:color w:val=\"5F6B68\"/>");
    add("ListParagraph", "List Paragraph", "<w:spacing w:after=\"60\"/>", "");
    add("Quote", "Quote", "<w:ind w:left=\"567\"/>", "<w:i/><w:color w:val=\"5F6B68\"/>");
    for (level, size) in [(1, 32), (2, 28), (3, 24), (4, 22), (5, 22)] {
        let ppr = format!(
            "<w:keepNext/><w:spacing w:before=\"280\" w:after=\"100\"/><w:outlineLvl w:val=\"{}\"/>",
            level - 1
        );
        let rpr = format!("<w:b/><w:color w:val=\"1F6F5C\"/><w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/>");
        add(&format!("Heading{level}"), &format!("heading {level}"), &ppr, &rpr);
    }
    out + "</w:styles>"
}

/// Bullets, and one list for each numbered list so that each has its start.
fn numbering(starts: &[u64]) -> String {
    let mut out = format!("{HEAD}<w:numbering xmlns:w=\"{NS}\">");
    for (id, format) in [(0, "bullet"), (1, "decimal")] {
        let _ = write!(out, "<w:abstractNum w:abstractNumId=\"{id}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>");
        for l in 0..4 {
            let text = if id == 0 { ["•", "–", "•", "–"][l].to_string() } else { format!("%{}.", l + 1) };
            let _ = write!(
                out,
                "<w:lvl w:ilvl=\"{l}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{format}\"/><w:lvlText w:val=\"{text}\"/>\
                 <w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr></w:lvl>",
                (l + 1) * 480
            );
        }
        out += "</w:abstractNum>";
    }
    let _ = write!(out, "<w:num w:numId=\"{BULLETS}\"><w:abstractNumId w:val=\"0\"/></w:num>");
    for (i, first) in starts.iter().enumerate() {
        let _ = write!(out, "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"1\"/>", BULLETS + 1 + i);
        for l in 0..4 {
            let _ = write!(out, "<w:lvlOverride w:ilvl=\"{l}\"><w:startOverride w:val=\"{first}\"/></w:lvlOverride>");
        }
        out += "</w:num>";
    }
    out + "</w:numbering>"
}

/// The whole file.
pub fn docx(p: &Page) -> Result<Vec<u8>> {
    let mut d = Doc { body: para(&style("Title"), &run(p.title, "")), ..Doc::default() };
    if !p.about.is_empty() {
        d.body += &para(&style("Subtitle"), &run(p.about, ""));
    }
    if !p.minutes.is_empty() {
        d.body += &para(&style("Heading1"), &run(lang::w("Compte-rendu", "Minutes"), ""));
        p.minutes.iter().for_each(|b| d.block(b));
    }
    if !p.lines.is_empty() {
        d.body += &para(&style("Heading1"), &run(lang::w("Transcription", "Transcript"), ""));
        for l in p.lines {
            let at = run(&format!("{}  ", clock(l.start)), "<w:color w:val=\"5F6B68\"/>");
            let who = run(&format!("{} : ", l.speaker), "<w:b/>");
            d.body += &para("<w:spacing w:after=\"60\"/>", &(at + &who + &run(&l.text, "")));
        }
    }
    let document = format!(
        "{HEAD}<w:document xmlns:w=\"{NS}\"><w:body>{}<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/>\
         <w:pgMar w:top=\"1134\" w:right=\"1134\" w:bottom=\"1134\" w:left=\"1134\" w:header=\"567\" w:footer=\"567\" \
         w:gutter=\"0\"/></w:sectPr></w:body></w:document>",
        d.body
    );
    let kind = "application/vnd.openxmlformats-officedocument.wordprocessingml";
    let types = format!(
        "{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/word/document.xml\" ContentType=\"{kind}.document.main+xml\"/>\
         <Override PartName=\"/word/styles.xml\" ContentType=\"{kind}.styles+xml\"/>\
         <Override PartName=\"/word/numbering.xml\" ContentType=\"{kind}.numbering+xml\"/></Types>"
    );
    let rels = |list: &[(&str, &str)]| {
        let mut out =
            format!("{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
        for (i, (kind, target)) in list.iter().enumerate() {
            let _ = write!(
                out,
                "<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}\" \
                 Target=\"{target}\"/>",
                i + 1
            );
        }
        out + "</Relationships>"
    };
    let files = [
        ("[Content_Types].xml", types),
        ("_rels/.rels", rels(&[("officeDocument", "word/document.xml")])),
        ("word/_rels/document.xml.rels", rels(&[("styles", "styles.xml"), ("numbering", "numbering.xml")])),
        ("word/document.xml", document),
        ("word/styles.xml", styles()),
        ("word/numbering.xml", numbering(&d.starts)),
    ];
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in files {
        z.start_file(name, SimpleFileOptions::default())?;
        z.write_all(text.as_bytes())?;
    }
    Ok(z.finish()?.into_inner())
}

/// A file name for the dialog: what Windows forbids is replaced.
pub fn file_name(title: &str) -> String {
    let bad = |c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c);
    let t: String = title.chars().map(|c| if bad(c) { '-' } else { c }).take(100).collect();
    // never empty or a reserved name (CON…): the start is ours
    format!("{} - {}.docx", lang::w("Compte-rendu", "Minutes"), t.trim().trim_end_matches('.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Read;

    fn part(b: &[u8], name: &str) -> String {
        let mut z = zip::ZipArchive::new(Cursor::new(b)).unwrap();
        let mut s = String::new();
        z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
        s
    }

    fn body(minutes: Value) -> (String, String) {
        let b = docx(&Page { title: "T", about: "", minutes: cells(&minutes), lines: &[] }).unwrap();
        (part(&b, "word/document.xml"), part(&b, "word/numbering.xml"))
    }

    fn t(s: &str) -> Value {
        json!([{"t": "text", "s": s}])
    }

    #[test]
    fn title_date_and_transcript() {
        let line = |start, who: &str, text: &str| Segment { start, end: 0.0, speaker: who.into(), text: text.into() };
        let lines = [line(67.4, "Zoé", "a < b & \"c\"\u{0}"), line(3907.0, "Marc", "fin")];
        let b = docx(&Page { title: "Budget & <plan>", about: "mardi", minutes: &[], lines: &lines }).unwrap();
        let d = part(&b, "word/document.xml");
        assert!(d.contains("Budget &amp; &lt;plan&gt;") && d.contains(">mardi<"));
        assert!(d.contains(">01:07  <") && d.contains(">Zoé : <") && d.contains(">a &lt; b &amp; &quot;c&quot;<"));
        assert!(d.contains(">1:05:07  <"));
        assert!(d.contains(">Transcription<") && !d.contains(">Compte-rendu<"), "no empty part");
    }

    #[test]
    fn marks_headings_and_tables() {
        let (d, _) = body(json!([
            {"type": "h", "level": 1, "s": t("Décisions")},
            {"type": "p", "lines": [[{"t": "b", "s": [{"t": "text", "s": "gras "}, {"t": "i", "s": t("les deux")}]}], t("suite")]},
            {"type": "table", "head": [t("Qui"), t("Quoi")], "rows": [[t("Zoé")], [t("a"), t("b"), t("c")]]},
        ]));
        assert!(d.contains("<w:pStyle w:val=\"Heading2\"/></w:pPr><w:r><w:t xml:space=\"preserve\">Décisions<"));
        assert!(d.contains("<w:b/></w:rPr><w:t xml:space=\"preserve\">gras "));
        assert!(d.contains("<w:b/><w:i/></w:rPr><w:t xml:space=\"preserve\">les deux"));
        assert!(d.contains("<w:br/>"));
        // every row has the cells of the widest one
        assert_eq!((d.matches("<w:tr>").count(), d.matches("<w:tc>").count()), (3, 9));
        assert_eq!(d.matches("<w:gridCol").count(), 3);
        assert!(d.contains("</w:tbl><w:p/>"));
    }

    #[test]
    fn lists_keep_their_numbers_and_depth() {
        let it = |s: &str, depth: u64, kind: &str| json!({"s": t(s), "depth": depth, "kind": kind});
        let (d, n) = body(json!([
            {"type": "ol", "start": 3, "items": [it("a", 0, "ol"), it("x", 1, "ol"), it("b", 0, "ol"), it("y", 1, "ol")]},
            {"type": "ul", "items": [{"s": t("fait"), "depth": 0, "kind": "ul", "done": true}]},
            {"type": "ol", "items": [it("c", 0, "ol")]},
        ]));
        let nums: Vec<&str> =
            d.split("<w:ilvl w:val=\"").skip(1).map(|p| p.split("\"/></w:numPr>").next().unwrap()).collect();
        let want = |l: usize, n: usize| format!("{l}\"/><w:numId w:val=\"{n}");
        // each inner list starts again; the outer one goes on
        assert_eq!(nums, [want(0, 2), want(1, 3), want(0, 2), want(1, 4), want(0, 1), want(0, 5)]);
        assert!(d.contains("☑ "));
        let first = |n_: usize| {
            let from = n.split(&format!("<w:num w:numId=\"{n_}\">")).nth(1).unwrap();
            from.split("startOverride w:val=\"").nth(1).unwrap().split('"').next().unwrap().to_string()
        };
        assert_eq!([2, 3, 4, 5].map(first), ["3", "1", "1", "1"]);
    }

    #[test]
    fn anything_else_is_left_out() {
        let bad = json!([7, null, "x", {"type": "ul"}, {"type": "table"}, {"type": "p"}, {"type": "h", "s": 3}]);
        assert!(body(bad).0.contains("</w:document>"));
    }

    #[test]
    fn names_windows_accepts() {
        assert_eq!(file_name("Point 10:30 / budget?"), "Compte-rendu - Point 10-30 - budget-.docx");
        assert_eq!(file_name("a. "), "Compte-rendu - a.docx");
        assert!(file_name(&"é".repeat(300)).chars().count() < 130);
    }
}
