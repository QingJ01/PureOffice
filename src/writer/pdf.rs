//! 导出 PDF: the paginated `layout::Pages` drawn straight into a Quartz
//! PDFContext (the reference implementation's route; binary forensics show
//! `/Producer "Quartz PDFContext"`, not a WebView print). All coordinates
//! here are the layout's CSS px (96 dpi); `pureoffice_core::pdf` scales to points.
//!
//! The Quartz engine lives in `pureoffice_core::pdf` so it stays UI-free and
//! testable; this file only turns `Pages` into paint ops and wires the
//! `导出 PDF` command.

use super::WriterView;
use super::{TocEntry, layout};
use super::layout::Placed;
use crate::editor::text::TextSpec;
use crate::editor_theme::{self, body_font, style};
use crate::editor_ui::{CJK_PUNCT_FONT, is_cjk_punct};
use crate::model::{Align, Block, BlockKind, Document, Marks, RichText};
use crate::theme::{self, Theme};
use pureoffice_core::palette::{self, Rgba};
use pureoffice_core::pdf::{self, Item, PdfAlign, PdfDoc, PagePaint, Span};
use gpui::{Context, Hsla, Window};

/// px at 96 dpi → PostScript points.
const SCALE: f32 = 72. / 96.;

/// `导出 PDF`: repaint with fresh pagination, ask for a path, write the file.
/// Wired in `DocView::command` (`docview.rs`) once the module is declared.
pub fn export_pdf(view: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
    if !pdf::SUPPORTED {
        eprintln!("export pdf: Quartz PDFContext is macOS only");
        return;
    }
    if view.pages_stale || view.pages.pages.is_empty() {
        view.repaginate(window);
    }
    let name = format!("{}.pdf", view.document_title().replace(['/', ':', '\\'], "_"));
    // `transfer::save_path` is the app's single save channel: devtools `pick`
    // answers it first, the system panel otherwise.
    let picked = crate::transfer::save_path(&name, cx);
    cx.spawn_in(window, async move |this, cx| {
        let Some(path) = picked.await else { return };
        this.update(cx, |view, _cx| {
            let doc = to_pdf_doc(view);
            if let Err(e) = pdf::write(&doc, &path) {
                eprintln!("export pdf: {e}");
            }
        })
        .ok();
    })
    .detach();
}

/// `打印`: same paint ops as export, drawn straight into NSPrintOperation's
/// context (no PDF intermediate; the panel runs on the calling thread).
/// Wired in `DocView::command` (`docview.rs`) as
/// `DocCommand::Print => super::pdf::print_doc(self, _window, cx)` — dead
/// code until that arm lands (office-plan scope owns docview.rs).
#[allow(dead_code)]
pub fn print_doc(view: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
    if !pdf::SUPPORTED {
        eprintln!("print: NSPrintOperation is macOS only");
        return;
    }
    if view.pages_stale || view.pages.pages.is_empty() {
        view.repaginate(window);
    }
    let doc = to_pdf_doc(view);
    let title = view.document_title();
    if let Err(e) = pureoffice_core::print::print(&doc, &title) {
        eprintln!("print: {e}");
    }
    let _ = cx;
}

/// The view's document as paint ops (how `docs/artifacts/m2-sample.pdf` is
/// produced: the test below builds `Pages` with `para_lines` and renders).
pub fn to_pdf_doc(view: &WriterView) -> PdfDoc {
    build(&view.core.doc, &view.setup, &view.pages, &view.toc)
}

/// `Pages` → paint ops; pure, so tests can drive it without a `WriterView`.
pub fn build(doc: &Document, setup: &crate::page::PageSetup, pages: &layout::Pages, toc: &[TocEntry]) -> PdfDoc {
    let (page_w, page_h) = setup.size_px();
    let m = setup.margins;
    let total = pages.pages.len();
    let mut out_pages = vec![];
    for (i, page) in pages.pages.iter().enumerate() {
        let number = i + 1;
        let mut out = PagePaint::default();
        let title_blank = setup.title_page && number == 1;
        if !title_blank {
            let header = setup.header.render(number, total);
            if !header.is_empty() {
                out.items.push(Item::Text { x: m.left, y: m.header, w: pages.content_w, align: PdfAlign::Left, line: 0., spans: vec![hf_span(&header)] });
            }
            let footer = setup.footer.render(number, total);
            if !footer.is_empty() {
                out.items.push(Item::Text { x: m.left, y: page_h - m.footer - 12., w: pages.content_w, align: PdfAlign::Center, line: 0., spans: vec![hf_span(&footer)] });
            }
        }
        for band in &page.bands {
            for placed in &band.placements {
                let Some(block) = super::render::find_block(doc, placed.id) else { continue };
                let x = m.left + placed.x;
                let y = m.top + placed.y;
                let w = (pages.content_w - placed.x).max(8.);
                if placed.atomic {
                    paint_atomic(&mut out, toc, block, placed, x, y, w);
                    continue;
                }
                let text_x = if placed.marker.is_some() { x + layout::MARKER_W } else { x };
                let text_w = w - if placed.marker.is_some() { layout::MARKER_W } else { 0. };
                if let Some(marker) = &placed.marker {
                    out.items.push(Item::Text {
                        x, y, w: layout::MARKER_W, align: PdfAlign::Left, line: placed.style.line,
                        spans: vec![Span { text: marker.clone(), font: doc_font(), size: placed.style.size, bold: false, italic: false, color: rgba(Theme::text()), bg: None, underline: false, strike: false }],
                    });
                }
                let spec = super::render::spec_for(&placed.style, 1.);
                let mut ly = y;
                for line in &placed.lines {
                    let mut end = line.end;
                    while end > line.start && block.text.text.as_bytes().get(end - 1) == Some(&b'\n') {
                        end -= 1;
                    }
                    let slice = super::render::slice_rich(&block.text, line.start..end);
                    out.items.push(Item::Text {
                        x: text_x, y: ly, w: text_w,
                        align: match placed.align {
                            Align::Center => PdfAlign::Center,
                            Align::Right => PdfAlign::Right,
                            Align::Justify => PdfAlign::Left,
                            Align::Left => PdfAlign::Left,
                        },
                        line: line.h_or(placed.style.line),
                        spans: spans_for(&slice, &spec),
                    });
                    ly += line.h_or(placed.style.line);
                }
            }
        }
        out_pages.push(out);
    }
    PdfDoc { w: page_w * SCALE, h: page_h * SCALE, scale: SCALE, pages: out_pages }
}

/// Header/footer: 10px caption text, the on-screen style.
fn hf_span(text: &str) -> Span {
    Span { text: text.to_string(), font: doc_font(), size: 10., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }
}

/// The document font (`page.font` style token), as a family name.
fn doc_font() -> String {
    body_font().to_string()
}

fn rgba(c: Hsla) -> Rgba {
    let g: gpui::Rgba = c.into();
    palette::rgba((g.r * 255.).round() as u8, (g.g * 255.).round() as u8, (g.b * 255.).round() as u8, g.a)
}

/// `strong { font-weight }` — the PDF only needs the bold bit.
fn bold() -> bool {
    crate::settings::feishu() || style().num("strong.weight") >= 600.
}

/// Mirror of `editor::text::span_color`, returning a flat `Rgba`.
fn span_color(spec: &TextSpec, m: &Marks) -> Rgba {
    if m.link.is_some() {
        return rgba(Theme::link());
    }
    let st = style();
    let own = if crate::settings::feishu() || spec.mono { None } else if m.code { st.color("code.color") } else if m.bold { st.color("strong.color") } else { None };
    let c = match m.text_color.as_ref().and_then(|c| editor_theme::text_color(&c.0)) {
        Some(c) => c,
        None => own.unwrap_or(spec.color),
    };
    // Strikethrough: colour blended 35% toward the background.
    if m.strike && !crate::settings::feishu() { rgba(c.opacity(c.a * 0.65)) } else { rgba(c) }
}

fn is_quote(ch: char) -> bool {
    matches!(ch, '\u{2018}' | '\u{2019}' | '\u{201C}' | '\u{201D}')
}

/// Mirror of `editor::text::build_runs`, producing styled `Span`s instead of
/// shaping runs — fonts/colors/underline rules identical, strikes included.
fn spans_for(rt: &RichText, spec: &TextSpec) -> Vec<Span> {
    let mut out = vec![];
    for (range, m) in rt.spans() {
        // Curly quotes render in a Latin-width face; CJK punctuation in the
        // punctuation face — same sub-span cuts as `build_runs`.
        let mut cuts = vec![range.start, range.end];
        for (i, ch) in rt.text[range.clone()].char_indices() {
            if is_quote(ch) || is_cjk_punct(ch) {
                cuts.push(range.start + i);
                cuts.push(range.start + i + ch.len_utf8());
            }
        }
        cuts.sort();
        cuts.dedup();
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a >= b {
                continue;
            }
            let link_line = m.link.is_some() && !m.underline && !crate::settings::feishu() && style().flag("a.underline");
            let mut color = span_color(spec, m);
            let bg = m.bg_color.as_ref().and_then(|c| editor_theme::bg_color(&c.0)).map(rgba);
            if bg.is_some() {
                color = rgba(theme::on_mark(Hsla::from(gpui::Rgba { r: color.r as f32 / 255., g: color.g as f32 / 255., b: color.b as f32 / 255., a: color.a })));
            }
            // `strong`, quotes and CJK punctuation pick other faces; `code`
            // and mono styles take the mono face.
            let mut family = if spec.mono || m.code { editor_theme::mono_font().to_string() } else { doc_font() };
            if !spec.mono && !m.code {
                if rt.text[a..b].chars().all(is_quote) {
                    family = "Helvetica Neue".to_string();
                } else if rt.text[a..b].chars().all(is_cjk_punct) {
                    family = CJK_PUNCT_FONT.to_string();
                }
            }
            out.push(Span {
                text: rt.text[a..b].to_string(),
                font: family,
                size: spec.size,
                bold: if m.code && !spec.mono { m.bold && bold() } else { m.bold || spec.weight.0 >= 600. },
                italic: m.italic || spec.italic,
                color,
                bg,
                underline: link_line || m.underline,
                strike: m.strike,
            });
        }
    }
    out
}

/// Atomic blocks, mirroring `render::paint_atomic`: divider rules, bordered
/// table grids with joined cell text, images (real bitmaps — unlike the
/// on-screen placeholder box), the 目录, and a grey box for the rest.
fn paint_atomic(out: &mut PagePaint, toc: &[TocEntry], block: &Block, placed: &Placed, x: f32, y: f32, w: f32) {
    let border = rgba(Theme::line_border());
    match &block.kind {
        BlockKind::Divider => {
            out.items.push(Item::Line { x0: x, y0: y + placed.h / 2., x1: x + w, y1: y + placed.h / 2., color: border, width: 1. });
        }
        BlockKind::Table(t) => {
            // Column widths normalized to the placed width, mirroring the
            // table's flex columns; equal heights per row.
            let total: f32 = t.col_widths.iter().sum();
            let n = t.ncols().max(1);
            let widths: Vec<f32> = if total > 0. { t.col_widths.iter().map(|c| c / total * w).collect() } else { vec![w / n as f32; n] };
            let rows = t.rows.len().max(1);
            let row_h = placed.h / rows as f32;
            out.items.push(Item::Rect { x, y, w, h: placed.h, fill: None, stroke: Some(border) });
            for r in 0..rows {
                let mut cx = x;
                let top = y + r as f32 * row_h;
                for (c, cell) in t.rows[r].iter().enumerate() {
                    let cw = widths.get(c).copied().unwrap_or(w / n as f32);
                    if !cell.is_covered() {
                        out.items.push(Item::Rect { x: cx, y: top, w: cw, h: row_h * cell.rowspan.max(1) as f32, fill: None, stroke: Some(border) });
                        let text = cell.blocks.iter().map(|b| b.text.plain_text()).collect::<Vec<_>>().join(" ");
                        if !text.is_empty() {
                            out.items.push(Item::Text {
                                x: cx + 6., y: top + 3., w: cw - 12., align: PdfAlign::Left, line: layout::BODY_LINE - 4.,
                                spans: vec![Span { text, font: doc_font(), size: layout::BODY_SIZE, bold: false, italic: false, color: rgba(Theme::text()), bg: None, underline: false, strike: false }],
                            });
                        }
                    }
                    cx += cw;
                }
            }
        }
        BlockKind::Image { src, caption, crop, .. } => {
            if let Some(bytes) = image_bytes(src) {
                let h = caption.as_ref().map_or(placed.h, |_| placed.h - 14.);
                out.items.push(Item::Image { bytes, x, y, w, h, crop: *crop });
                if let Some(cap) = caption {
                    out.items.push(Item::Text { x, y: y + placed.h - 14., w, align: PdfAlign::Center, line: 0., spans: vec![Span { text: cap.clone(), font: doc_font(), size: 11., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }] });
                }
            } else {
                // Same placeholder the screen draws: bordered box + 图片/caption.
                out.items.push(Item::Rect { x, y, w, h: placed.h, fill: None, stroke: Some(border) });
                let text = [Some(crate::settings::text("图片").to_string()), caption.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
                out.items.push(Item::Text { x, y: y + (placed.h - 11.) / 2., w, align: PdfAlign::Center, line: 0., spans: vec![Span { text, font: doc_font(), size: 11., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }] });
            }
        }
        BlockKind::Raw { tag, .. } if tag == "toc" => {
            // The on-screen 目录: indented entries with right page numbers.
            let mut ty = y + 4.;
            if toc.is_empty() {
                out.items.push(Item::Text { x, y: ty, w, align: PdfAlign::Left, line: 20., spans: vec![Span { text: crate::settings::text("目录（无标题）").to_string(), font: doc_font(), size: 11., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }] });
            }
            for entry in toc {
                let ex = x + (entry.level.saturating_sub(1)) as f32 * 16.;
                out.items.push(Item::Text { x: ex, y: ty, w, align: PdfAlign::Left, line: 22., spans: vec![Span { text: entry.text.clone(), font: doc_font(), size: if entry.level == 1 { 12. } else { 11. }, bold: false, italic: false, color: rgba(Theme::text()), bg: None, underline: false, strike: false }] });
                out.items.push(Item::Text { x, y: ty, w: w - 4., align: PdfAlign::Right, line: 22., spans: vec![Span { text: entry.page.to_string(), font: doc_font(), size: 11., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }] });
                ty += 22.;
            }
        }
        _ => {
            // Everything else is a grey box like the screen's "—" / 分页符.
            let text = if matches!(block.kind, BlockKind::PageBreak) { crate::settings::text("分页符").to_string() } else { "—".to_string() };
            out.items.push(Item::Rect { x, y, w, h: placed.h, fill: None, stroke: Some(border) });
            out.items.push(Item::Text { x, y: y + (placed.h - 11.) / 2., w, align: PdfAlign::Center, line: 0., spans: vec![Span { text, font: doc_font(), size: 11., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }] });
        }
    }
}

/// Image bytes for a source: `data:` payloads decode inline, remote URLs are
/// dropped (no network during export), library paths resolve via `export_path_in`.
fn image_bytes(src: &str) -> Option<Vec<u8>> {
    if let Some(data) = src.strip_prefix("data:") {
        let (_, b64) = data.split_once(",")?;
        return decode_base64(b64);
    }
    if src.starts_with("http://") || src.starts_with("https://") {
        return None;
    }
    let root = crate::store::Store::root_dir();
    let path = crate::store::export_path_in(&root, src)?;
    crate::store::read_bounded(&path, crate::store::EXPORT_FILE_LIMIT).ok()
}

/// Minimal base64 for `data:` payloads (alphabet only, '=' padding allowed).
fn decode_base64(s: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = vec![];
    let mut acc = 0u32;
    let mut bits = 0u32;
    for b in s.bytes() {
        if b == b'=' || b.is_ascii_whitespace() {
            continue;
        }
        acc = (acc << 6) | val(b)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Run;

    /// End-to-end without a window: a document → `para_lines` pagination →
    /// paint ops → Quartz. The artifact it writes is the M2 sample.
    #[test]
    #[ignore = "writes docs/artifacts/m2-sample.pdf; run explicitly"]
    fn export_sample() {
        if !pdf::SUPPORTED {
            return;
        }
        let mut doc = Document::default();
        doc.title.text = "M2 PDF 导出样例".to_string();
        let rich = |t: &str, m: Marks| RichText { text: t.to_string(), runs: vec![Run { len: t.len(), marks: m }] };
        let mark = |t: &str, m: Marks| Block::new(BlockKind::Text, rich(t, m));
        doc.blocks = vec![
            Block::new(BlockKind::Heading { level: 1, seq_auto: false }, rich("M2：PDF 导出", Marks::default())),
            mark("正文：粗体、斜体、下划线与删除线一起导出，中文与 English 混排。", Marks { bold: true, ..Default::default() }),
            mark("这一条是删除线。", Marks { strike: true, ..Default::default() }),
            Block::new(BlockKind::Bullet, rich("列表项一", Marks::default())),
            Block::new(BlockKind::Ordered { seq: None }, rich("列表项二", Marks::default())),
            Block::new(BlockKind::Divider, RichText::default()),
            Block::new(BlockKind::Table(crate::model::Table {
                col_widths: vec![100., 160.],
                header_rows: 1,
                header_col: false,
                rows: vec![
                    vec![crate::model::TableCell { blocks: vec![Block::text("名称")], ..crate::model::TableCell::empty() }, crate::model::TableCell { blocks: vec![Block::text("值")], ..crate::model::TableCell::empty() }],
                    vec![crate::model::TableCell { blocks: vec![Block::text("Producer")], ..crate::model::TableCell::empty() }, crate::model::TableCell { blocks: vec![Block::text("Quartz PDFContext")], ..crate::model::TableCell::empty() }],
                ],
            }), RichText::default()),
            Block::new(BlockKind::PageBreak, RichText::default()),
            mark("第二页的第一段。", Marks::default()),
        ];
        let pages = layout::paginate(&doc, &crate::page::PageSetup::default(), &mut |b, s, w| layout::para_lines(&b.text.text, s, w));
        assert!(pages.pages.len() >= 2);
        let pdf_doc = build(&doc, &crate::page::PageSetup::default(), &pages, &[]);
        let bytes = pdf::render(&pdf_doc).unwrap();
        assert!(bytes.windows(17).any(|w| w == b"Quartz PDFContext"));
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/artifacts/m2-sample.pdf");
        std::fs::write(&path, &bytes).unwrap();
        eprintln!("wrote {}", path.display());
    }
}
