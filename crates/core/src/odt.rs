//! OpenDocument Text (.odt, from LibreOffice and WPS): headings, paragraphs
//! with alignment, bulleted lists, tables, and bold / italic / underline /
//! strike from the automatic styles. Read only; saving goes to .docx.

use crate::model::*;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use std::collections::HashMap;

#[derive(Clone, Copy, Default)]
struct Sty {
    marks: (bool, bool, bool, bool),
    align: Option<Align>,
}

fn attr(e: &BytesStart, key: &[u8]) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.as_ref() == key).and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
}

pub fn import(bytes: &[u8]) -> Option<Document> {
    let pkg = pureoffice_opc::Package::read(bytes).ok()?;
    let xml = pkg.text("content.xml")?;
    let mut styles: HashMap<String, Sty> = HashMap::new();
    let mut cur_style: Option<String> = None;
    let mut blocks: Vec<Block> = vec![];
    let mut para: Option<(RichText, BlockKind, Align)> = None;
    let mut span: Vec<Sty> = vec![];
    let mut list_depth = 0usize;
    let mut cell: Option<String> = None;
    let mut row: Vec<String> = vec![];
    let mut rows: Vec<Vec<String>> = vec![];
    let mut in_body = false;
    let mut r = Reader::from_str(&xml);
    let marks_of = |span: &[Sty]| {
        let mut m = Marks::default();
        for s in span {
            let (b, i, u, st) = s.marks;
            m.bold |= b;
            m.italic |= i;
            m.underline |= u;
            m.strike |= st;
        }
        m
    };
    while let Ok(ev) = r.read_event() {
        match ev {
            Event::Start(e) | Event::Empty(e) if !in_body => match e.name().as_ref() {
                b"style:style" => cur_style = attr(&e, b"style:name"),
                b"style:text-properties" => {
                    if let Some(n) = &cur_style {
                        let s = styles.entry(n.clone()).or_default();
                        s.marks.0 |= attr(&e, b"fo:font-weight").is_some_and(|v| v == "bold");
                        s.marks.1 |= attr(&e, b"fo:font-style").is_some_and(|v| v == "italic");
                        s.marks.2 |= attr(&e, b"style:text-underline-style").is_some_and(|v| v != "none");
                        s.marks.3 |= attr(&e, b"style:text-line-through-style").is_some_and(|v| v != "none");
                    }
                }
                b"style:paragraph-properties" => {
                    if let Some(n) = &cur_style {
                        styles.entry(n.clone()).or_default().align = attr(&e, b"fo:text-align").map(|v| match v.as_str() {
                            "center" => Align::Center,
                            "end" | "right" => Align::Right,
                            "justify" => Align::Justify,
                            _ => Align::Left,
                        });
                    }
                }
                b"office:text" => in_body = true,
                _ => {}
            },
            Event::Start(e) => match e.name().as_ref() {
                b"text:h" | b"text:p" => {
                    let st = attr(&e, b"text:style-name").and_then(|n| styles.get(&n).copied()).unwrap_or_default();
                    let kind = if e.name().as_ref() == b"text:h" {
                        BlockKind::Heading { level: attr(&e, b"text:outline-level").and_then(|v| v.parse().ok()).unwrap_or(1u8).clamp(1, 6), seq_auto: false }
                    } else if list_depth > 0 {
                        BlockKind::Bullet
                    } else {
                        BlockKind::Text
                    };
                    span = vec![st];
                    para = Some((RichText::default(), kind, st.align.unwrap_or_default()));
                }
                b"text:span" => span.push(attr(&e, b"text:style-name").and_then(|n| styles.get(&n).copied()).unwrap_or_default()),
                b"text:list" => list_depth += 1,
                b"table:table-cell" => cell = Some(String::new()),
                b"table:table-row" => row.clear(),
                _ => {}
            },
            Event::Empty(e) => {
                if let Some((t, _, _)) = &mut para {
                    match e.name().as_ref() {
                        b"text:s" => t.push(&" ".repeat(attr(&e, b"text:c").and_then(|v| v.parse().ok()).unwrap_or(1)), marks_of(&span)),
                        b"text:tab" => t.push("\t", marks_of(&span)),
                        b"text:line-break" => t.push("\n", marks_of(&span)),
                        _ => {}
                    }
                }
            }
            Event::Text(t) => {
                if let Some((p, _, _)) = &mut para {
                    let s = t.unescape().map(|c| c.into_owned()).unwrap_or_default();
                    p.push(&s, marks_of(&span));
                }
            }
            Event::End(e) => match e.name().as_ref() {
                b"text:h" | b"text:p" => {
                    if let Some((text, kind, align)) = para.take() {
                        if let Some(c) = &mut cell {
                            if !c.is_empty() {
                                c.push('\n');
                            }
                            c.push_str(&text.text);
                        } else {
                            let mut b = Block::new(kind, text);
                            b.align = align;
                            blocks.push(b);
                        }
                    }
                }
                b"text:span" => {
                    span.pop();
                }
                b"text:list" => list_depth = list_depth.saturating_sub(1),
                b"table:table-cell" => row.push(cell.take().unwrap_or_default()),
                b"table:table-row" => rows.push(std::mem::take(&mut row)),
                b"table:table" => blocks.push(crate::legacy::table_block(std::mem::take(&mut rows))),
                b"office:text" => in_body = false,
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    if blocks.is_empty() {
        blocks.push(Block::text(""));
    }
    Some(Document { blocks, ..Default::default() })
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_textutil_odt() {
        let b = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/legacy.odt")).unwrap();
        let d = super::import(&b).unwrap();
        let body = d.blocks.iter().find(|b| b.text.text.contains("加粗")).unwrap();
        assert!(body.text.spans().any(|(r, m)| m.bold && body.text.text[r].contains("加粗")));
        assert!(d.blocks.iter().any(|b| b.text.text == "居中段落" && b.align == crate::model::Align::Center));
        assert!(d.blocks.iter().any(|b| matches!(&b.kind, crate::model::BlockKind::Table(t) if t.rows.len() == 2)));
    }
}
