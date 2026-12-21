//! Task-21 fidelity audit generator: parse the built-in templates with
//! `docxml::parse`, then export each to a real .docx under
//! `docs/artifacts/fidelity/` the way `DocCommand::ExportDocx` does
//! (`toc: true`, per-template `page_setup`). Ignored so the suite stays small;
//! run with `cargo test -p pureoffice_core --test fidelity_test -- --ignored`.

use pureoffice_core::{docx, docxml, page::PageSetup};

const TEMPLATES: &[&str] = &["blank", "report", "minutes", "notice", "resume", "paper"];

fn write_template_docx(stem: &str) {
    let xml = std::fs::read_to_string(format!("../../assets/templates/{stem}.xml")).unwrap();
    let doc = docxml::parse(&xml).unwrap();
    let json = std::fs::read_to_string(format!("../../assets/templates/{stem}.json")).unwrap();
    let meta: serde_json::Value = serde_json::from_str(&json).unwrap();
    let setup: PageSetup = meta.get("page_setup").map(|v| serde_json::from_value(v.clone()).unwrap()).unwrap_or_default();
    let out = docx::export(&doc, &docx::Options { library_root: None, sub_pages: &[], page: Some(&setup), toc: true });
    let dir = std::path::Path::new("../../../docs/artifacts/fidelity");
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(format!("{stem}.docx")), &out.bytes).unwrap();
    eprintln!("{stem}.docx: {} bytes, {} warnings {:?}", out.bytes.len(), out.warnings.len(), out.warnings);
}

#[test]
#[ignore]
fn export_all_templates_for_audit() {
    for s in TEMPLATES {
        write_template_docx(s);
    }
}

/// Twin of the original app's devtools-driven export (3 plain paragraphs,
/// no header, default margins) for the parity diff in docs/parity-diff.md.
#[test]
#[ignore]
fn export_simple_for_parity() {
    use pureoffice_core::model::*;
    let doc = Document {
        blocks: vec![
            Block::text("保真测试"),
            Block::text("第一章"),
            Block::text("正文内容 ABC 123。"),
        ],
        ..Default::default()
    };
    let mut page = PageSetup::default();
    page.footer = pureoffice_core::page::HeaderFooter::default(); // original exports no footer part
    let out = docx::export(&doc, &docx::Options { library_root: None, sub_pages: &[], page: Some(&page), toc: false });
    std::fs::write("/tmp/ours-export.docx", &out.bytes).unwrap();
    eprintln!("ours-export.docx {} bytes, warnings {:?}", out.bytes.len(), out.warnings);
}

/// The templates don't exercise comments/images/merged tables — synthesize
/// one document that does, so the audit can check every fidelity item.
#[test]
#[ignore]
fn export_features_for_audit() {
    use pureoffice_core::model::*;
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
        0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
        0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x62, 0x00, 0x01, 0x00, 0x00,
        0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
        0x42, 0x60, 0x82,
    ];
    let root = std::env::temp_dir().join("pureoffice-fidelity-assets");
    std::fs::create_dir_all(root.join("assets")).unwrap();
    std::fs::write(root.join("assets/pixel.png"), PNG).unwrap();

    let cell = |s: &str, colspan: u32, rowspan: u32| TableCell {
        blocks: vec![Block::text(s)],
        bg: None,
        border: None,
        valign: None,
        colspan,
        rowspan,
        vertical: false,
    };
    let table = BlockKind::Table(Table { column_grid: None, column_revisions: vec![],
        rows: vec![
            vec![cell("指标", 1, 1), cell("说明", 1, 1)],
            vec![cell("宽", 2, 1), TableCell::covered()],
            vec![cell("高", 1, 2), cell("x", 1, 1)],
            vec![TableCell::covered(), cell("y", 1, 1)],
        ],
        header_rows: 1,
        header_col: false,
        row_revisions: vec![None; 4],
        col_widths: vec![50., 50.],
        col_aligns: vec![],
    });

    let mut rich = RichText::plain("普通 锚点 公式 ");
    rich.push("锚点", Marks { comment: Some("c1".into()), ..Default::default() });
    rich.push("\u{fffc}", Marks {
        inline: Some(pureoffice_core::docxml::to_inline(InlineKind::Equation(r"E = mc^2 + \sum_{i=1}^{n} x_i".into()))),
        ..Default::default()
    });
    let mut doc = Document {
        title: RichText::plain("保真审计·要素"),
        blocks: vec![
            Block::new(BlockKind::Heading { level: 1, seq_auto: true }, RichText::plain("第一章")),
            Block::new(BlockKind::Heading { level: 2, seq_auto: true }, RichText::plain("小节")),
            Block::new(BlockKind::Text, rich),
            Block::new(
                BlockKind::Image {
                    src_kind: "path".into(),
                    src: "assets/pixel.png".into(),
                    width: Some(72.),
                    height: Some(36.),
                    caption: Some("图 1 裁剪示例".into()),
                    crop: Some([0.1, 0.2, 0.1, 0.2]),
                    wrap: None,
                },
                RichText::default(),
            ),
            Block::new(table, RichText::default()),
        ],
        ..Default::default()
    };
    doc.comments.push(Comment { id: "c1".into(), author: "情酱".into(), date: "2026-11-08".into(), text: "核对数据".into(), resolved: false });

    // Word-editable OMML sample for the manual checklist: sum, integral,
    // fraction, matrix — each a real `InlineKind::Equation`.
    let eq = |src: &str| {
        let mut r = RichText::plain("");
        r.push("\u{fffc}", Marks {
            inline: Some(pureoffice_core::docxml::to_inline(InlineKind::Equation(src.into()))),
            ..Default::default()
        });
        Block::new(BlockKind::Text, r)
    };
    let mut math = Document { title: RichText::plain("OMML 人工验证样例"), ..Default::default() };
    math.blocks = vec![
        Block::text("求和："),
        eq(r"S = \sum_{i=1}^{n} i^2"),
        Block::text("积分："),
        eq(r"\int_{0}^{1} x^2 \, dx = \frac{1}{3}"),
        Block::text("分式与根："),
        eq(r"x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}"),
        Block::text("矩阵："),
        eq(r"A = \begin{pmatrix} a & b \\ c & d \end{pmatrix}"),
    ];

    let mut page = PageSetup::default();
    page.header.text = "保真页眉".into();
    page.even_odd = true;
    page.header_even.text = "偶数页眉".into();
    let out = docx::export(&doc, &docx::Options { library_root: Some(&root), sub_pages: &[], page: Some(&page), toc: true });
    let dir = std::path::Path::new("../../../docs/artifacts/fidelity");
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("features.docx"), &out.bytes).unwrap();
    std::fs::write(dir.join("omml-sample.docx"), &docx::export(&math, &docx::Options::default()).bytes).unwrap();
    eprintln!("features.docx: {} bytes, warnings {:?}", out.bytes.len(), out.warnings);

    // Word-style full-feature sample from python-docx → import → export →
    // import again; the two imports must match (stability proof).
    let sample = std::fs::read("../../docs/artifacts/m3-full-sample.docx").unwrap_or_else(|_| {
        std::fs::read(dir.join("m3-full-sample.docx")).expect("generate m3-full-sample.docx first")
    });
    let a = docx::import(&sample, &docx::ImportOptions::default()).unwrap();
    let b_bytes = docx::export(&a.doc, &docx::Options { library_root: None, sub_pages: &[], page: Some(&a.page), toc: false }).bytes;
    std::fs::write(dir.join("m3-full-sample-reexport.docx"), &b_bytes).unwrap();
    let b = docx::import(&b_bytes, &docx::ImportOptions::default()).unwrap();
    assert_eq!(a.doc.plain_text(), b.doc.plain_text(), "reimport text drifted");
    assert_eq!(a.doc.comments.len(), b.doc.comments.len());
    eprintln!("full-sample: importA={} blocks {} warnings, reimport={} blocks {} warnings",
        a.doc.blocks.len(), a.warnings.len(), b.doc.blocks.len(), b.warnings.len());
    eprintln!("extra_sections={} footnote_inlines={}", a.extra_sections.len(),
        a.doc.blocks.iter().flat_map(|b| b.text.spans()).filter(|(_, m)| m.inline.as_ref().is_some_and(|i| matches!(&i.kind, InlineKind::Other{tag} if tag=="footnote"||tag=="endnote"))).count());
    std::fs::remove_dir_all(&root).ok();
}
