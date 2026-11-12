//! 真实格式验证的生成器（task-43）。
//!
//! 不进产品源码树：构建时指向仓库快照的 `crates/*`，只调用各引擎的公开
//! 导出函数，产出一份有代表性的 .docx / .doc / .xlsx / .xls / .pptx / .ppt。
//! 用法：`verify-gen <输出目录>`。

use pureoffice_core::model::*;
use pureoffice_core::page::{HeaderFooter, PageSetup};
use pureoffice_core::{doc_write, docx};

/// 1×1 透明 PNG。
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00,
    0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00,
    0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x62, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01,
    0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

fn tracked(s: &str, kind: TrackKind) -> RichText {
    let mut r = RichText::default();
    r.push(
        s,
        Marks {
            tracked: Some(Tracked {
                kind,
                id: "1".into(),
                author: "验证".into(),
                date: "2026-11-09T00:00:00Z".into(),
            }),
            ..Default::default()
        },
    );
    r
}

fn writer_doc(root: &std::path::Path) -> Document {
    std::fs::create_dir_all(root.join("assets")).unwrap();
    std::fs::write(root.join("assets/pixel.png"), PNG).unwrap();

    let mut styled = RichText::plain("普通文字 ");
    styled.push(
        "加粗",
        Marks {
            bold: true,
            ..Default::default()
        },
    );
    styled.push(" ", Marks::default());
    styled.push(
        "斜体",
        Marks {
            italic: true,
            ..Default::default()
        },
    );
    styled.push(" ", Marks::default());
    styled.push(
        "下划线",
        Marks {
            underline: true,
            ..Default::default()
        },
    );
    styled.push(" ", Marks::default());
    styled.push(
        "删除线",
        Marks {
            strike: true,
            ..Default::default()
        },
    );
    styled.push(" ", Marks::default());
    styled.push(
        "红色",
        Marks {
            color_hex: Some(0xC00000),
            ..Default::default()
        },
    );
    styled.push(" x", Marks::default());
    styled.push(
        "2",
        Marks {
            vert: Some(Vert::Superscript),
            ..Default::default()
        },
    );

    let mut rev = RichText::plain("修订段落：");
    // 修订：插入 + 删除
    let mut ins = tracked("新增的话", TrackKind::Ins);
    rev.text.push_str(&ins.text);
    rev.runs.append(&mut ins.runs);
    rev.push(" 中间原有文字 ", Marks::default());
    let mut del = tracked("被删掉的话", TrackKind::Del);
    rev.text.push_str(&del.text);
    rev.runs.append(&mut del.runs);

    // 脚注 + 公式 + 批注锚点
    let mut rich = RichText::plain("脚注引用");
    rich.push(
        "\u{fffc}",
        Marks {
            inline: Some(pureoffice_core::docxml::to_inline(InlineKind::Note(
                NoteBody {
                    end: false,
                    body: RichText::plain("这是脚注正文，用于验证 footnotes.xml。"),
                },
            ))),
            ..Default::default()
        },
    );
    rich.push("，公式 ", Marks::default());
    rich.push(
        "\u{fffc}",
        Marks {
            inline: Some(pureoffice_core::docxml::to_inline(InlineKind::Equation(
                r"E = mc^2 + \sum_{i=1}^{n} x_i".into(),
            ))),
            ..Default::default()
        },
    );
    rich.push("，批注锚点文字", Marks {
        comment: Some("c1".into()),
        ..Default::default()
    });

    let cell = |s: &str, colspan: u32, rowspan: u32| TableCell {
        blocks: vec![Block::text(s)],
        bg: None,
        border: None,
        valign: None,
        colspan,
        rowspan,
    };
    let table = BlockKind::Table(Table {
        rows: vec![
            vec![cell("指标", 1, 1), cell("说明", 1, 1)],
            vec![cell("合并两列", 2, 1), TableCell::covered()],
            vec![cell("高", 1, 2), cell("x", 1, 1)],
            vec![TableCell::covered(), cell("y", 1, 1)],
        ],
        header_rows: 1,
        header_col: false,
        col_widths: vec![50., 50.],
        col_aligns: vec![],
    });

    let mut doc = Document {
        title: RichText::plain("真实格式验证·Writer"),
        blocks: vec![
            Block::new(
                BlockKind::Heading {
                    level: 1,
                    seq_auto: false,
                },
                RichText::plain("真实格式验证"),
            ),
            Block::new(BlockKind::Heading {
                level: 2,
                seq_auto: false,
            }, RichText::plain("一、文字与修订")),
            Block::new(BlockKind::Text, styled),
            Block::new(BlockKind::Text, rev),
            Block::new(BlockKind::Text, rich),
            Block::new(
                BlockKind::Image {
                    src_kind: "path".into(),
                    src: "assets/pixel.png".into(),
                    width: Some(40.),
                    height: Some(20.),
                    caption: Some("图 1 四周环绕".into()),
                    crop: None,
                    wrap: Some(ImageWrap::Square),
                },
                RichText::default(),
            ),
            Block::new(BlockKind::Text, RichText::plain("环绕图之后的正文，用于观察文字是否绕排。")),
            Block::new(table, RichText::default()),
            Block::new(BlockKind::PageBreak, RichText::default()),
            Block::new(BlockKind::Text, RichText::plain("第二页正文。")),
        ],
        ..Default::default()
    };
    doc.comments.push(Comment {
        id: "c1".into(),
        author: "验证".into(),
        date: "2026-11-09".into(),
        text: "核对数据".into(),
        resolved: false,
    });
    doc
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "/tmp/pureoffice-verify".into());
    let out = std::path::PathBuf::from(out);
    std::fs::create_dir_all(&out).unwrap();
    let root = out.join("lib");
    std::fs::create_dir_all(&root).unwrap();

    // ---- Writer ----
    let doc = writer_doc(&root);
    let mut page = PageSetup::default();
    page.header.text = "验证页眉".into();
    page.header.align = "center".into();
    page.footer = HeaderFooter::centered(true);
    let exp = docx::export(
        &doc,
        &docx::Options {
            library_root: Some(&root),
            sub_pages: &[],
            page: Some(&page),
            toc: true,
        },
    );
    std::fs::write(out.join("writer.docx"), &exp.bytes).unwrap();
    eprintln!(
        "writer.docx {} bytes warnings {:?}",
        exp.bytes.len(),
        exp.warnings
    );
    let docb = doc_write::export(&doc);
    std::fs::write(out.join("writer.doc"), &docb).unwrap();
    eprintln!("writer.doc {} bytes", docb.len());

    // ---- Sheet ----
    {
        use pureoffice_sheet::{calc, Edges, FilterCol, AutoFilter, Workbook};
        use pureoffice_opc::FileKind;
        let mut w = Workbook::new("验证");
        w.fill(
            0,
            &[
                vec!["城市".into(), "销量".into(), "备注".into()],
                vec!["北京".into(), "3".into(), "华北".into()],
                vec!["上海".into(), "5".into(), "华东".into()],
                vec!["北京".into(), "7".into(), "华北".into()],
                vec!["广州".into(), "9".into(), "华南".into()],
            ],
        )
        .unwrap();
        w.model.set_user_input(0, 6, 1, "=SUM(B2:B5)").unwrap();
        w.model.set_user_input(0, 6, 2, "合计").unwrap();
        w.model.evaluate();
        // 条件格式：>4 浅红
        w.select((2, 2), (5, 2));
        w.cf_add(calc::cf_types::CfRuleInput::CellIs {
            operator: calc::cf_types::ValueOperator::GreaterThan,
            formula: "4".into(),
            formula2: None,
            format: pureoffice_sheet::fill_style(Some("#FFC7CE"), Some("#9C0006")),
            stop_if_true: false,
        })
        .unwrap();
        w.model.evaluate();
        // 边框 + 字体
        w.select((1, 1), (5, 3));
        w.border(Edges::All, "thin", "#000000").unwrap();
        w.set_font_name("黑体").unwrap();
        // 自动筛选（自定义条件 >3）
        let sname = w.sheet_name(0).unwrap_or_else(|| "Sheet1".into());
        w.filters.insert(
            sname.clone(),
            AutoFilter {
                range: (1, 1, 5, 3),
                cols: vec![FilterCol::Custom {
                    col: 1,
                    op: pureoffice_sheet::Cmp::Gt,
                    val: "3".into(),
                }],
            },
        );
        // 填充柄：A6:A7 序列
        w.select((6, 4), (7, 4));
        w.model.set_user_input(0, 6, 4, "1").unwrap();
        w.model.set_user_input(0, 7, 4, "2").unwrap();
        w.select((6, 4), (7, 4));
        let _ = w.fill_to(9, 4);
        let xlsx = w.save(FileKind::Xlsx).unwrap();
        std::fs::write(out.join("sheet.xlsx"), &xlsx).unwrap();
        eprintln!("sheet.xlsx {} bytes", xlsx.len());
        let xls = w.save(FileKind::Xls).unwrap();
        std::fs::write(out.join("sheet.xls"), &xls).unwrap();
        eprintln!("sheet.xls {} bytes", xls.len());
    }

    // ---- Slides ----
    {
        use pureoffice_slides::*;
        let mut p = Presentation::new();
        let first = 0usize;
        let mut cover = Shape::new(
            p.next_shape_id(first),
            "封面标题",
            "rect",
            (1200000, 2200000, 9000000, 1400000),
        );
        cover.text = Some(TextBody {
            paras: vec![Para {
                runs: vec![Run {
                    text: "真实格式验证".into(),
                    size: Some(40.),
                    bold: true,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        });
        p.slides[first].shapes.push(cover);
        p.slides[first].dirty = true;
        let ix = p.add_slide(None, None);
        p.slides[ix].transition = Transition {
            kind: TransitionKind::Fade,
            speed: 0.45,
            dir: Direction::Left,
        };
        let mut title = Shape::new(
            p.next_shape_id(ix),
            "文本框",
            "rect",
            (914400, 400000, 6000000, 800000),
        );
        title.text = Some(TextBody {
            paras: vec![Para {
                runs: vec![Run {
                    text: "真实格式验证·演示".into(),
                    size: Some(28.),
                    bold: true,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        });
        p.slides[ix].shapes.push(title);

        let mut tbl = Shape::new(
            p.next_shape_id(ix),
            "表格",
            "rect",
            (914400, 1500000, 5000000, 1200000),
        );
        tbl.kind = Kind::Table;
        tbl.table = vec![
            vec![
                TextBody {
                    paras: vec![Para {
                        runs: vec![Run {
                            text: "项".into(),
                            bold: true,
                            ..Default::default()
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                TextBody {
                    paras: vec![Para {
                        runs: vec![Run {
                            text: "值".into(),
                            bold: true,
                            ..Default::default()
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ],
            vec![
                TextBody {
                    paras: vec![Para {
                        runs: vec![Run {
                            text: "行1".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                TextBody {
                    paras: vec![Para {
                        runs: vec![Run {
                            text: "42".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ],
        ];
        tbl.table_cols = vec![2000000, 3000000];
        p.slides[ix].shapes.push(tbl);

        let mut group = Shape::new(
            p.next_shape_id(ix),
            "组合",
            "rect",
            (6500000, 1500000, 2500000, 2000000),
        );
        group.kind = Kind::Group;
        let child_id = group.id + 1;
        let mut child = Shape::new(
            child_id,
            "组内圆",
            "ellipse",
            (6600000, 1600000, 1000000, 1000000),
        );
        child.fill = Some(0x4472C4);
        group.children.push(child);
        p.slides[ix].shapes.push(group);
        p.slides[ix].dirty = true;
        let pptx = p.save();
        std::fs::write(out.join("slides.pptx"), &pptx).unwrap();
        eprintln!("slides.pptx {} bytes", pptx.len());
        let ppt = pureoffice_slides::ppt::export(&p);
        std::fs::write(out.join("slides.ppt"), &ppt).unwrap();
        eprintln!("slides.ppt {} bytes", ppt.len());
    }

    // ---- PDF（核心渲染器，非 UI 布局；writer 的 to_pdf_doc 在 GPUI 侧）----
    {
        use pureoffice_core::palette::Rgba;
        use pureoffice_core::pdf::{Item, PagePaint, PdfAlign, PdfDoc, Span};
        let ink = Rgba { r: 0x20, g: 0x20, b: 0x20, a: 1. };
        let red = Rgba { r: 0xC0, g: 0x00, b: 0x00, a: 1. };
        let span = |t: &str, size: f32, bold: bool, color: Rgba| Span {
            text: t.into(), font: String::new(), size, bold, italic: false,
            color, bg: None, underline: false, strike: false,
        };
        let page = PagePaint {
            items: vec![
                Item::Text { x: 90., y: 90., w: 600., align: PdfAlign::Left, line: 0.,
                    spans: vec![span("真实格式验证 PDF", 28., true, ink)] },
                Item::Text { x: 90., y: 140., w: 600., align: PdfAlign::Left, line: 0.,
                    spans: vec![span("正文：中文与 ASCII 混排 ABC 123。", 12., false, ink)] },
                Item::Rect { x: 90., y: 180., w: 200., h: 40., fill: None, stroke: Some(red) },
                Item::Text { x: 90., y: 188., w: 200., align: PdfAlign::Center, line: 24.,
                    spans: vec![span("表格单元格", 12., false, red)] },
            ],
        };
        let doc = PdfDoc { w: 595.0, h: 842.0, scale: 1.0, pages: vec![page] };
        let bytes = pureoffice_core::pdf::render(&doc).expect("pdf render");
        std::fs::write(out.join("writer.pdf"), &bytes).unwrap();
        eprintln!("writer.pdf {} bytes", bytes.len());
    }

    println!("written to {}", out.display());
}
