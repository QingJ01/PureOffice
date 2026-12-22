//! 邮件合并: a data source (CSV text, or rows the caller read from a
//! workbook) and `MERGEFIELD` fields. The main document keeps its fields;
//! 预览结果 rewrites their results (`Core::update_fields`), 合并到新文档
//! builds one copy per record with the fields turned into plain text.

use crate::editor::fields::{field_parts, quote_arg};
use crate::model::*;

/// The records: the first row names the columns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MergeData {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl MergeData {
    /// From table rows (CSV, the first sheet of a workbook): blank rows and
    /// trailing blank columns dropped, unnamed columns called 列N.
    pub fn from_rows(rows: Vec<Vec<String>>) -> Option<MergeData> {
        let mut rows: Vec<Vec<String>> = rows.into_iter().filter(|r| r.iter().any(|c| !c.trim().is_empty())).collect();
        if rows.is_empty() { return None; }
        let width = rows.iter().map(|r| r.iter().rposition(|c| !c.trim().is_empty()).map_or(0, |i| i + 1)).max().unwrap_or(0);
        if width == 0 { return None; }
        let mut headers: Vec<String> = rows.remove(0).into_iter().map(|h| h.trim().to_string()).collect();
        headers.resize(width, String::new());
        for (i, h) in headers.iter_mut().enumerate() { if h.is_empty() { *h = format!("列{}", i + 1); } }
        for r in &mut rows { r.resize(width, String::new()); }
        Some(MergeData { headers, rows })
    }

    pub fn from_csv(text: &str) -> Option<MergeData> { MergeData::from_rows(parse_csv(text)) }

    /// CSV bytes: UTF-8 (or UTF-16 with a BOM), else GB18030 (what a
    /// Chinese-locale spreadsheet saves).
    pub fn from_csv_bytes(bytes: &[u8]) -> Option<MergeData> {
        let text = match encoding_rs::Encoding::for_bom(bytes) {
            Some((enc, n)) => enc.decode_without_bom_handling(&bytes[n..]).0.into_owned(),
            None => match std::str::from_utf8(bytes) { Ok(t) => t.to_string(), Err(_) => encoding_rs::GB18030.decode(bytes).0.into_owned() },
        };
        MergeData::from_csv(&text)
    }

    /// A record's value for a field name (case-insensitive, like Word). A
    /// column whose name differs only in its spaces is the last resort: files
    /// written before fields kept them have one space where the header has two.
    pub fn value(&self, record: usize, name: &str) -> Option<&str> {
        let col = self.headers.iter().position(|h| h == name).or_else(|| self.headers.iter().position(|h| h.eq_ignore_ascii_case(name)))
            .or_else(|| self.headers.iter().position(|h| h.split_whitespace().map(str::to_lowercase).eq(name.split_whitespace().map(str::to_lowercase))))?;
        self.rows.get(record)?.get(col).map(String::as_str)
    }
}

/// RFC 4180 CSV: quoted fields with `""`, CRLF or LF, a UTF-8 BOM skipped;
/// a tab-separated file when its first line has tabs and no commas.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let first = text.lines().next().unwrap_or("");
    let sep = if first.contains('\t') && !first.contains(',') { '\t' } else { ',' };
    let (mut rows, mut row, mut cell) = (vec![], vec![], String::new());
    let mut quoted = false;
    let mut it = text.chars().peekable();
    while let Some(ch) = it.next() {
        if quoted {
            if ch == '"' { if it.peek() == Some(&'"') { it.next(); cell.push('"'); } else { quoted = false; } } else { cell.push(ch); }
        } else if ch == '"' && cell.is_empty() { quoted = true; }
        else if ch == sep { row.push(std::mem::take(&mut cell)); }
        else if ch == '\n' || ch == '\r' {
            if ch == '\r' && it.peek() == Some(&'\n') { it.next(); }
            row.push(std::mem::take(&mut cell));
            rows.push(std::mem::take(&mut row));
        } else { cell.push(ch); }
    }
    if !cell.is_empty() || !row.is_empty() { row.push(cell); rows.push(row); }
    rows
}

/// The field code `插入合并域` writes for a column.
pub fn merge_code(name: &str) -> String {
    if name.contains(|c: char| c.is_whitespace() || matches!(c, '"' | '\\')) { format!("MERGEFIELD {} \\* MERGEFORMAT", quote_arg(name)) } else { format!("MERGEFIELD {name} \\* MERGEFORMAT") }
}

/// What a field shows when not previewing: «name».
pub fn placeholder(name: &str) -> String { format!("«{name}»") }

/// A `MERGEFIELD` code's column name.
pub fn merge_name(code: &str) -> Option<String> {
    let (kind, arg) = field_parts(code);
    (kind == "MERGEFIELD" && !arg.is_empty()).then_some(arg)
}

/// The field results for one record (`None` = the «name» placeholders).
pub fn field_value(data: &MergeData, record: Option<usize>, code: &str) -> Option<String> {
    let name = merge_name(code)?;
    Some(match record { Some(r) => data.value(r, &name).unwrap_or_default().to_string(), None => placeholder(&name) })
}

/// 合并到新文档: one copy of `doc` per record (fresh ids), a page break
/// between them; merge fields become their plain values. Comments and
/// bookmarks are left out (they would repeat).
pub fn merge(doc: &Document, data: &MergeData, records: std::ops::Range<usize>) -> Document {
    let mut out = Document { title: doc.title.clone(), styles: doc.styles.clone(), blocks: vec![], ..Default::default() };
    for r in records.filter(|r| *r < data.rows.len()) {
        if !out.blocks.is_empty() { out.blocks.push(Block::new(BlockKind::PageBreak, RichText::default())); }
        for b in &doc.blocks { let mut b = b.fresh_ids(); fill(&mut b, data, r); out.blocks.push(b); }
    }
    out
}

fn fill(b: &mut Block, data: &MergeData, record: usize) {
    if b.kind.has_text() {
        let old = std::mem::take(&mut b.text);
        let mut t = RichText::default();
        let spans: Vec<_> = old.spans().map(|(r, m)| (r, m.clone())).collect();
        let mut i = 0;
        while i < spans.len() {
            let (r, m) = &spans[i];
            let mut clean = m.clone();
            clean.comment = None;
            clean.ext_mut(|e| e.bookmark = None);
            match m.field().and_then(|f| merge_name(f.0).map(|n| (f, n))) {
                Some((field, name)) => {
                    // One value for the whole field, however many runs it spans.
                    while spans.get(i + 1).is_some_and(|(_, n)| n.field() == Some(field)) { i += 1; }
                    clean.clear_field();
                    clean.inline = None;
                    let v = data.value(record, &name).unwrap_or_default();
                    if !v.is_empty() { t.push(v, clean); }
                }
                None => t.push(&old.text[r.clone()], clean),
            }
            i += 1;
        }
        b.text = t;
    }
    for c in &mut b.children { fill(c, data, record); }
    if let BlockKind::Table(tb) = &mut b.kind { for row in &mut tb.rows { for cell in row { for c in &mut cell.blocks { fill(c, data, record); } } } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::core::{Core, Pos, Selection};

    #[test]
    fn csv_quotes_newlines_bom_and_tabs() {
        let rows = parse_csv("\u{feff}姓名,地址,金额\r\n张三,\"北京, 海淀\",100\n\"李\"\"四\",\"多\n行\",\n");
        assert_eq!(rows, vec![vec!["姓名", "地址", "金额"], vec!["张三", "北京, 海淀", "100"], vec!["李\"四", "多\n行", ""]]);
        assert_eq!(parse_csv("a\tb\n1\t2"), vec![vec!["a", "b"], vec!["1", "2"]]);
        let d = MergeData::from_csv("Name,,\nAnn,x\n,,\n").unwrap();
        assert_eq!(d.headers, ["Name", "列2"]);
        assert_eq!(d.rows, vec![vec!["Ann", "x"]]);
        assert_eq!(d.value(0, "name"), Some("Ann"));
        let (gbk, ..) = encoding_rs::GBK.encode("姓名\n王五\n");
        assert_eq!(MergeData::from_csv_bytes(&gbk).unwrap().rows, vec![vec!["王五"]]);
    }

    #[test]
    fn fields_preview_merge_and_round_trip_through_docx() {
        let data = MergeData::from_csv("客户 姓名,城市\n张三,北京\n李四,上海\n").unwrap();
        let mut c = Core::new(Document { blocks: vec![Block::text("尊敬的"), Block::text("城市：")], ..Default::default() });
        let (a, b) = (c.doc.blocks[0].id, c.doc.blocks[1].id);
        c.sel = Selection::caret(Pos::new(a, c.len_of(a)));
        assert!(c.insert_field(&merge_code("客户 姓名"), &placeholder("客户 姓名")));
        c.sel = Selection::caret(Pos::new(b, c.len_of(b)));
        assert!(c.insert_field(&merge_code("城市"), &placeholder("城市")));
        assert_eq!(c.doc.blocks[0].text.text, "尊敬的«客户 姓名»");
        // 预览结果: the second record, then back to the placeholders.
        assert_eq!(c.update_fields(|_, code| field_value(&data, Some(1), code)), 2);
        assert_eq!(c.doc.blocks[0].text.text, "尊敬的李四");
        assert_eq!(c.fields().len(), 2, "fields survive the preview");
        c.update_fields(|_, code| field_value(&data, None, code));
        assert_eq!(c.doc.blocks[1].text.text, "城市：«城市»");
        // 合并到新文档.
        let merged = merge(&c.doc, &data, 0..data.rows.len());
        let texts: Vec<_> = merged.blocks.iter().map(|b| b.text.text.clone()).collect();
        assert_eq!(texts, ["尊敬的张三", "城市：北京", "", "尊敬的李四", "城市：上海"]);
        assert_eq!(merged.blocks[2].kind, BlockKind::PageBreak);
        assert!(merged.blocks.iter().all(|b| b.text.spans().all(|(_, m)| m.ext.as_deref().is_none_or(|e| e.field.is_none()))));
        // The main document's fields round-trip through DOCX and DocxXML.
        let bytes = crate::docx::export(&c.doc, &Default::default()).bytes;
        let back = crate::docx::import(&bytes, &Default::default()).unwrap().doc;
        let codes: Vec<_> = Core::new(back.clone()).fields().into_iter().map(|(_, _, code)| merge_name(&code)).collect();
        assert_eq!(codes, [Some("客户 姓名".into()), Some("城市".into())]);
        assert_eq!(back.blocks[0].text.text, "尊敬的«客户 姓名»");
        let xml = crate::docxml::serialize(&c.doc);
        assert_eq!(Core::new(crate::docxml::parse(&xml).unwrap()).fields().len(), 2);
    }

    /// A column's exact name, inner spaces, quotes and backslashes included,
    /// finds its values: in the preview, the merge and after DOCX / DocxXML.
    #[test]
    fn column_names_with_repeated_spaces_and_quotes_keep_their_values() {
        let data = MergeData::from_csv("Customer  Name,Customer Name,\"代号 \"\"甲\"\"\",a\\b\nAnn  Lee,wrong,A1,x\n").unwrap();
        assert_eq!(data.headers, ["Customer  Name", "Customer Name", "代号 \"甲\"", "a\\b"]);
        let values = ["Ann  Lee", "wrong", "A1", "x"];
        let mut c = Core::new(Document { blocks: data.headers.iter().map(|_| Block::text("值：")).collect(), ..Default::default() });
        let ids: Vec<_> = c.doc.blocks.iter().map(|b| b.id).collect();
        for (id, h) in ids.iter().zip(&data.headers) {
            c.sel = Selection::caret(Pos::new(*id, c.len_of(*id)));
            assert!(c.insert_field(&merge_code(h), &placeholder(h)));
        }
        let texts = |d: &Document| d.blocks.iter().map(|b| b.text.text.trim_start_matches("值：").to_string()).collect::<Vec<_>>();
        let docx = crate::docx::import(&crate::docx::export(&c.doc, &Default::default()).bytes, &Default::default()).unwrap().doc;
        let xml = crate::docxml::parse(&crate::docxml::serialize(&c.doc)).unwrap();
        for d in [c.doc.clone(), docx, xml] {
            assert_eq!(texts(&merge(&d, &data, 0..1)), values);
            let mut c = Core::new(d);
            assert_eq!(c.fields().into_iter().map(|(_, _, code)| merge_name(&code).unwrap()).collect::<Vec<_>>(), data.headers);
            c.update_fields(|_, code| field_value(&data, Some(0), code));
            assert_eq!(texts(&c.doc), values);
        }
        // A field saved before its spaces were kept still finds the column.
        let one = MergeData::from_csv("Customer  Name\nAnn\n").unwrap();
        assert_eq!(field_value(&one, Some(0), "MERGEFIELD \"customer name\" \\* MERGEFORMAT").as_deref(), Some("Ann"));
    }
}
