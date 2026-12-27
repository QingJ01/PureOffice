//! Documents of a given size, the same bytes on every run.

use pureoffice_core::model::{Block, BlockKind, Document};
use pureoffice_core::pdf::{Item, PagePaint, PdfAlign, PdfDoc, Span};
use pureoffice_opc::FileKind;
use pureoffice_sheet::Workbook;
use pureoffice_slides::{Presentation, Shape};

const PROSE: &str = "从数据上看，团队重新评估了长文档的滚动性能，整体耗时下降了约百分之三十，并在周三的评审会上达成一致。Performance review notes for release 2026. ";

/// `n` paragraphs of 180 characters, every 40th a heading.
pub fn writer(n: usize) -> Document {
    let blocks = (0..n).map(|i| {
        if i % 40 > 0 { return Block::text(&PROSE.repeat(2)) }
        let mut b = Block::text(&format!("第 {} 节 标题", i / 40));
        b.kind = BlockKind::Heading { level: 1, seq_auto: false };
        b
    });
    Document { blocks: blocks.collect(), ..Default::default() }
}

/// Chapters with lists and bold words, about `chars` characters.
pub fn markdown(chars: usize) -> String {
    let (mut out, mut n) = (String::new(), 0);
    for chapter in 1.. {
        let part = format!("## 第 {chapter} 章\n\n{PROSE}{PROSE}\n\n- {PROSE}\n- **重点** {PROSE}\n\n");
        n += part.chars().count();
        if n > chars && chapter > 1 { return out }
        out += &part;
    }
    unreachable!()
}

/// A manuscript of about `chars` characters: chapters with paragraphs, lists,
/// tables and code.
pub fn book(chars: usize) -> Document {
    // Chapter by chapter: more than 1 MiB of Markdown is kept as plain text.
    let (mut blocks, mut n) = (vec![], 0);
    for c in 1.. {
        let mut part = format!("## 第 {c} 章 阶段复盘\n\n");
        for _ in 0..6 { part += &format!("{PROSE}**重点**：{PROSE}\n\n"); }
        part += &format!("- {PROSE}\n- {PROSE}\n- {PROSE}\n\n1. {PROSE}\n2. {PROSE}\n\n");
        if c % 3 == 0 { part += "| 模块 | 负责人 | 进度 |\n|---|---|---|\n| 编辑器 | 林晓 | 80% |\n| 数据层 | 周默 | 65% |\n| 导出 | 王可 | 完成 |\n\n"; }
        if c % 5 == 0 { part += "```rust\nfn main() {\n    let total: u32 = (1..=10).sum();\n    println!(\"{total}\");\n}\n```\n\n"; }
        n += part.chars().count();
        if n > chars && c > 1 { break }
        blocks.extend(pureoffice_core::markdown::from_markdown(&part));
    }
    Document { blocks, ..Default::default() }
}

fn workbook(rows: Vec<Vec<String>>) -> Workbook {
    let mut wb = Workbook::new("perf");
    // Not `fill`: like a CSV file it takes formulas for text.
    wb.evaluate_once(|wb| for (r, row) in rows.iter().enumerate() {
        for (c, v) in row.iter().enumerate() { wb.model.set_user_input(0, r as i32 + 1, c as i32 + 1, v).unwrap(); }
    });
    wb
}

/// Ten columns, four of them formulas. The SUM looks back at most 100 rows.
pub fn sheet(rows: usize) -> Workbook {
    workbook((1..=rows).map(|r| vec![
        r.to_string(), format!("项目{r}"), (r * 7 % 1000).to_string(), format!("{:.1}", (r % 90) as f64 * 1.1),
        format!("=C{r}*D{r}"), format!("=SUM(C{}:C{r})", r.saturating_sub(100).max(1)), format!("=IF(C{r}>500,\"高\",\"低\")"), format!("=E{r}+F{r}"),
        "备注".into(), (r % 12).to_string(),
    ]).collect())
}

/// Every row looks up another one.
pub fn lookups(rows: usize) -> Workbook {
    workbook((1..=rows).map(|r| vec![r.to_string(), format!("=VLOOKUP({},$A$1:$A${rows},1,FALSE)", rows + 1 - r), "1".into()]).collect())
}

/// A running total and a count of the rows with the same value.
pub fn running(rows: usize) -> Workbook {
    workbook((1..=rows).map(|r| vec![(r * 7 % 100).to_string(), format!("=SUM(A$1:A{r})"), format!("=COUNTIF(A$1:A${rows},A{r})")]).collect())
}

/// `n` slides with eight shapes each.
pub fn slides(n: usize) -> Presentation {
    let mut p = Presentation::new();
    while p.slides.len() < n { p.add_slide(None, None); }
    for (i, s) in p.slides.iter_mut().enumerate() {
        for k in 0..8 {
            let mut b = Shape::new(100 + k, &format!("s{k}"), "rect", (300_000 + (k as i64 % 4) * 2_500_000, 1_500_000 + (k as i64 / 4) * 1_500_000, 2_300_000, 1_300_000));
            b.fill = Some((i as u32 * 5 + k * 20) << 16 & 0xFF0000 | 0x7801);
            s.shapes.push(b);
        }
        s.dirty = true;
    }
    p
}

/// `n` pages of 45 lines.
pub fn pdf(n: usize) -> Vec<u8> {
    let page = |p: usize| PagePaint {
        items: (0..45).map(|l| {
            let span = Span { text: format!("Page {p} line {l}: performance review notes for the document engine, layout and paint."), font: "Arial".into(), size: 12., bold: false, italic: false, color: pureoffice_core::palette::hex(0), bg: None, underline: false, strike: false };
            Item::Text { x: 60., y: 60. + l as f32 * 16., w: 500., align: PdfAlign::Left, line: 0., spans: vec![span] }
        }).collect(),
        size: None,
    };
    pureoffice_core::pdf_portable::render(&PdfDoc { w: 794., h: 1123., scale: 0.75, pages: (0..n).map(page).collect() }).unwrap()
}

/// The files the window scripts in tools/perf open, by name.
pub fn files() -> Vec<(&'static str, Box<dyn Fn() -> Vec<u8>>)> {
    fn save(d: Document) -> Vec<u8> { pureoffice_core::docx::export(&d, &Default::default()).bytes }
    fn docx(n: usize) -> Vec<u8> { save(writer(n)) }
    fn xlsx(wb: Workbook) -> Vec<u8> { wb.save(FileKind::Xlsx).unwrap() }
    vec![
        ("w8.docx", Box::new(|| docx(8))), ("w1000.docx", Box::new(|| docx(1000))), ("w5000.docx", Box::new(|| docx(5000))), ("w20000.docx", Box::new(|| docx(20_000))), ("book.docx", Box::new(|| save(book(1_000_000)))),
        ("m10.md", Box::new(|| markdown(10_000).into())), ("m200.md", Box::new(|| markdown(200_000).into())), ("m1100.md", Box::new(|| markdown(1_100_000).into())),
        ("s1000.xlsx", Box::new(|| xlsx(sheet(1000)))), ("s50000.xlsx", Box::new(|| xlsx(sheet(50_000)))), ("lookup2000.xlsx", Box::new(|| xlsx(lookups(2000)))),
        ("p1.pptx", Box::new(|| slides(1).save_as(FileKind::Pptx).unwrap())), ("p500.pptx", Box::new(|| slides(500).save_as(FileKind::Pptx).unwrap())),
        ("f500.pdf", Box::new(|| pdf(500))), ("f2000.pdf", Box::new(|| pdf(2000))),
    ]
}
