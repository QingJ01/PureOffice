//! Emits a fixture .docx exercising every mapped construct, for manual and
//! python-docx validation: `cargo run --release --example docx_fixture -- out.docx`

use pureoffice_core::docx::{export, Options};
use pureoffice_core::model::*;
use pureoffice_core::page::{HeaderFooter, PageSetup};

fn cell(s: &str) -> TableCell {
    TableCell { blocks: vec![Block::text(s)], ..TableCell::empty() }
}

fn main() {
    let out = std::env::args().nth(1).expect("usage: docx_fixture <out.docx>");
    // A 1x1 PNG staged in a temp library so the image embeds.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
        0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
        0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x62, 0x00, 0x01, 0x00, 0x00,
        0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
        0x42, 0x60, 0x82,
    ];
    let root = std::env::temp_dir().join("pureoffice-docx-example");
    std::fs::create_dir_all(root.join("assets")).unwrap();
    std::fs::write(root.join("assets/pixel.png"), PNG).unwrap();

    let mut rich = RichText::plain("普通文字，");
    rich.push("加粗强调", Marks { bold: true, ..Default::default() });
    rich.push("，斜体", Marks { italic: true, ..Default::default() });
    rich.push("，超链接", Marks { link: Some("https://example.com".into()), ..Default::default() });
    rich.push("，行内代码", Marks { code: true, ..Default::default() });
    rich.push("，红色文字", Marks { text_color: Some(ColorName("red".into())), ..Default::default() });
    let mut callout = Block::new(BlockKind::Callout { emoji: "💡".into(), bg: Some(ColorName("blue".into())), border: None, text_color: None }, RichText::plain("提示"));
    callout.children = vec![Block::text("这是一个高亮块（callout）。")];
    let doc = Document {
        title: RichText::plain("DOCX 导出测试"),
        blocks: vec![
            Block::new(BlockKind::Heading { level: 1, seq_auto: true }, RichText::plain("概述")),
            Block::new(BlockKind::Heading { level: 2, seq_auto: true }, RichText::plain("背景")),
            Block::new(BlockKind::Text, rich),
            Block::new(BlockKind::Bullet, RichText::plain("无序要点一")),
            Block::new(BlockKind::Ordered { seq: None }, RichText::plain("有序第一项")),
            Block::new(BlockKind::Ordered { seq: Some(5) }, RichText::plain("从五开始")),
            Block::new(BlockKind::Todo { done: true }, RichText::plain("已完成任务")),
            Block::new(BlockKind::Todo { done: false }, RichText::plain("未完成任务")),
            { let mut q = Block::new(BlockKind::Quote, RichText::default()); q.children = vec![Block::text("引用内容")]; q },
            Block::new(BlockKind::Code { lang: "rust".into(), caption: Some("示例代码".into()), wrap: false }, RichText::plain("fn main() {\n    println!(\"hi\");\n}")),
            Block::new(BlockKind::Divider, RichText::default()),
            Block::new(BlockKind::PageBreak, RichText::default()),
            Block::new(BlockKind::Image { src_kind: "path".into(), src: "assets/pixel.png".into(), width: Some(64.), height: Some(64.), caption: Some("一张图片".into()), crop: None, wrap: None }, RichText::default()),
            Block::new(BlockKind::Table(Table {
                column_grid: None, column_revisions: vec![None; 2],
                row_revisions: Vec::new(),
                col_widths: vec![100., 200.],
                col_aligns: vec![],
                header_rows: 1,
                header_col: false,
                rows: vec![
                    vec![cell("指标"), cell("说明")],
                    vec![cell("合并单元格"), cell("第二列")],
                    vec![TableCell { blocks: vec![Block::text("跨两行")], colspan: 2, ..TableCell::empty() }, TableCell::covered()],
                ],
            }), RichText::default()),
            callout,
            Block::new(BlockKind::SubPageList, RichText::default()),
        ],
        ..Default::default()
    };
    let subs = vec!["子页面甲".to_string(), "子页面乙".to_string()];
    let mut page = PageSetup::default();
    page.header = HeaderFooter { text: "页眉文字".into(), page_number: false, align: "center".into(), ..Default::default() };
    page.footer = HeaderFooter { text: "第 {page} 页".into(), page_number: true, align: "center".into(), ..Default::default() };
    page.title_page = true;
    let out_bytes = export(&doc, &Options { library_root: Some(&root), sub_pages: &subs, page: Some(&page), toc: true });
    assert_eq!(out_bytes.missing, 0, "{:?}", out_bytes.warnings);
    std::fs::write(&out, &out_bytes.bytes).unwrap();
    println!("{}: {} bytes", out, out_bytes.bytes.len());
    std::fs::remove_dir_all(&root).ok();
}
