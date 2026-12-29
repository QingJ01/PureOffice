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
use super::render::Seen;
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
    view.all_pages(window, cx);
    let name = format!("{}.pdf", view.document_title().replace(['/', ':', '\\'], "_"));
    // `transfer::save_path` is the app's single save channel: devtools `pick`
    // answers it first, the system panel otherwise.
    let picked = crate::transfer::save_path(&name, cx);
    cx.spawn_in(window, async move |this, cx| {
        let Some(path) = picked.await else { return };
        this.update_in(cx, |view, window, cx| {
            if crate::export_pdf::replaces(view.path.as_deref(), &path) {view.toast(crate::export_pdf::KEEPS_SOURCE); cx.notify(); return;}
            if let Err(e)=validate_word_art(&view.core.doc) {view.toast(&e); cx.notify(); return;}
            let (doc,warnings) = match to_pdf_doc_with_warnings(view, window) {Ok(doc)=>doc,Err(e)=>{view.toast(&format!("PDF 导出失败 / Export failed: {e}"));cx.notify();return;}};
            if let Err(e) = pdf::write(&doc, &path) {
                eprintln!("export pdf: {e}");
                view.toast(&format!("PDF 导出失败 / Export failed: {e}")); cx.notify();
            } else if let Some(warning)=warnings.first() {
                view.toast(warning);cx.notify();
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
    if let Err(e)=validate_word_art(&view.core.doc) {view.toast(&e); cx.notify(); return;}
    if !pdf::SUPPORTED {
        eprintln!("print: NSPrintOperation is macOS only");
        return;
    }
    view.all_pages(window, cx);
    let (doc,warnings) = match to_pdf_doc_with_warnings(view, window) {Ok(doc)=>doc,Err(e)=>{view.toast(&format!("PDF 打印失败 / Print failed: {e}"));cx.notify();return;}};
    if let Some(warning)=warnings.first() {view.toast(warning);cx.notify();}
    let title = view.document_title();
    if let Err(e) = pureoffice_core::print::print(&doc, &title) {
        eprintln!("print: {e}");
    }
    let _ = cx;
}

/// The view's document as paint ops (how `docs/artifacts/m2-sample.pdf` is
/// produced: the test below builds `Pages` with `para_lines` and renders).
#[cfg(test)]
pub fn to_pdf_doc(view: &WriterView) -> Result<PdfDoc, String> {
    build(&view.core.doc, view.page_setup(), &view.pages, &view.toc)
}

/// Export, print and 打印预览: equations laid out with the window's text
/// system, as on screen.
pub fn to_pdf_doc_with_warnings(view:&WriterView,window:&mut Window)->Result<(PdfDoc,Vec<&'static str>),String> {
    build_with_warnings(&view.core.doc,view.page_setup(),&view.pages,&view.toc,&mut |src,row_w,no,color|Some(super::equations::eq_geom(0,src,crate::editor::math::FONT_PX,row_w,color,no,window)))
}

/// Lays an inline equation out for the PDF: (LaTeX source, row width, its
/// first `katexEqnNo`, ink) → its box. `None` (no window) leaves the room
/// blank.
pub type EqLayout<'a> = &'a mut dyn FnMut(&str,f32,u32,Hsla)->Option<super::equations::EqGeom>;

pub fn validate_word_art(doc:&Document) -> Result<Vec<&'static str>,String> {
    let mut error=None;
    let mut warnings=Vec::new();
    doc.for_each_block(|b| {
        if error.is_none()
            && let BlockKind::TextBox(t)=&b.kind
            && let Some(art)=t.word_art.as_ref()
        {match pureoffice_core::wordart::prepare_pdf(art,&b.text.plain_text(),t.w.unwrap_or(200.),t.h.unwrap_or(80.),&word_art_colors(art),&doc_font()) {
            Ok((_,Some(warning)))=>{if !warnings.contains(&warning) {warnings.push(warning);}},
            Ok((_,None))=>(),Err(e)=>error=Some(format!("艺术字无法导出 / WordArt export unavailable: {e}")),
        }}
    });
    error.map_or(Ok(warnings),Err)
}

/// `Pages` → paint ops; pure, so tests can drive it without a `WriterView`.
#[cfg(test)]
pub fn build(doc: &Document, setup: &crate::page::PageSetup, pages: &layout::Pages, toc: &[TocEntry]) -> Result<PdfDoc,String> {
    build_with_warnings(doc,setup,pages,toc,&mut |_,_,_,_|None).map(|(doc,_)|doc)
}

/// Paper is light: `Theme::*` ink is the light palette whatever the window
/// shows (dark mode printed near-white text).
pub fn build_with_warnings(doc:&Document,setup:&crate::page::PageSetup,pages:&layout::Pages,toc:&[TocEntry],eq:EqLayout)->Result<(PdfDoc,Vec<&'static str>),String> {
    theme::light(||build_light(doc,setup,pages,toc,eq))
}

fn build_light(doc:&Document,setup:&crate::page::PageSetup,pages:&layout::Pages,toc:&[TocEntry],eq:EqLayout)->Result<(PdfDoc,Vec<&'static str>),String> {
    let mut warnings=Vec::new();
    let total = pages.pages.len();
    let note_nos=super::notes::note_numbers(doc);
    let index=super::index_ui::index_lines(pages);
    let blocks=crate::editor::core::block_index(doc);
    let eq_first=super::equations::eq_numbers(doc);
    let (doc_w, doc_h) = setup.size_px();
    let paper = setup.page_color.map(|c| palette::hex(c & 0xFF_FFFF));
    let watermark = setup.watermark.clone();
    let mut out_pages = vec![];
    for (i, page) in pages.pages.iter().enumerate() {
        let setup = &page.setup;
        let (page_w, page_h) = setup.size_px();
        let m = setup.margins;
        let number = i + 1;
        let mut out = PagePaint::default();
        out.size = Some((page_w * SCALE, page_h * SCALE));
        if paper.is_some() {
            out.items.push(Item::Rect { x: 0., y: 0., w: page_w, h: page_h, fill: paper, stroke: None });
        }
        let hf = super::hf::page_layout(setup, number, total, page.section_first, false, false);
        paint_header_footer(&mut out, &hf.header);
        paint_header_footer(&mut out, &hf.footer);
        if page.note_title.is_none() && let Some(mark) = &watermark { paint_watermark(&mut out, mark, page); }
        paint_page_lines(&mut out, page);
        let print = Print { blocks: &blocks, toc, index: &index, note_nos: &note_nos, pages };
        for f in page.frames() { paint_frame(&mut out, print, &f, (m.left, m.top)); }
        for band in &page.bands {
            for placed in &band.placements {
                let Some(&block) = blocks.get(&placed.id) else { continue };
                let x = m.left + placed.x;
                let y = m.top + placed.y;
                // In a column the rest of the text area is right indent.
                let w = (page.content_w - placed.x - placed.indent_right.max(0.)).max(8.);
                if layout::revised(block) { out.items.push(Item::Rect { x: m.left - layout::CHANGE_BAR, y, w: 1.5, h: placed.height(), fill: Some(rgba(theme::c(theme::craft::N500))), stroke: None }); }
                if placed.atomic {
                    for warning in paint_atomic(&mut out,block,placed,(x,y,w),print)? {if !warnings.contains(&warning) {warnings.push(warning);}}
                    continue;
                }
                if let Some(bg) = block.bg.as_ref().filter(|_| block.kind.has_text()).and_then(|n| theme::bg_swatch(&n.0)) {
                    out.items.push(Item::Rect { x, y, w, h: placed.height(), fill: Some(rgba(bg)), stroke: None });
                }
                // 段落边框.
                if let Some(bd) = block.ext.as_ref().and_then(|e| e.borders.as_ref()) {
                    for s in super::page_deco::para_border_strokes(bd, (x, y, w, placed.height())) {
                        out.items.push(Item::Poly { pts: s.pts, closed: false, fill: None, stroke: Some(palette::hex(bd.line.color & 0xFF_FFFF)), width: s.width });
                    }
                }
                let marker_w = placed.style.marker;
                let text_x = x + marker_w;
                let text_w = w - marker_w;
                if let Some(marker) = &placed.marker { paint_marker(&mut out, marker, &placed.style, (x, y, w)); }
                let spec = super::render::spec_for(&placed.style, 1.);
                let mut ly = y;
                let (o0, o1) = layout::tab_origins(block, &placed.style);
                let cap = layout::drop_cap(block, &placed.style).filter(|_| !placed.continued);
                if let Some(g) = cap {
                    let m = block.text.marks_at(0);
                    let font = block.ext.as_ref().and_then(|e| e.drop_cap.as_ref()).and_then(|d| d.font.clone()).or(m.font.clone()).unwrap_or_else(doc_font);
                    let color = m.color_hex.map(palette::hex).or_else(|| m.text_color.as_ref().and_then(|n| palette::text_color(&n.0))).unwrap_or_else(|| rgba(Theme::text()));
                    let cx = text_x + if g.margin { -(g.size * 0.8 + 4.) } else { placed.indent_first.max(0.) };
                    out.items.push(Item::Text { x: cx, y: y - g.size * 0.08, w: g.size * 1.2, align: PdfAlign::Left, line: g.size * 1.15, spans: vec![Span { text: block.text.text[..g.len].to_string(), font, size: g.size, bold: m.bold, italic: m.italic, color, bg: None, underline: false, strike: false }] });
                }
                for (li, line) in placed.lines.iter().enumerate() {
                    let mut end = line.end;
                    while end > line.start && block.text.text.as_bytes().get(end - 1) == Some(&b'\n') {
                        end -= 1;
                    }
                    let slice = super::render::slice_rich(&block.text, line.start..end);
                    let foot=note_nos.get(&block.id).copied().unwrap_or(1)+super::notes::note_spans(&block.text).iter().filter(|(off,end,_)|!*end&&*off<line.start).count() as u32;
                    let slice=super::notes::display_text(&slice,foot);
                    // 首行缩进 moves the first line, as on screen; 首字下沉 the first rows.
                    let extra = if li == 0 { placed.indent_first } else { 0. } + cap.filter(|g| li < g.lines).map_or(0., |g| g.w);
                    if slice.text.contains('\t') {
                        paint_tabbed(&mut out, block, &slice, &spec, (text_x + extra, ly, (text_w - extra).max(8.)), if li == 0 { o0 } else { o1 }, line.h_or(placed.style.line));
                        ly += line.h_or(placed.style.line);
                        continue;
                    }
                    let align=match placed.align {
                            Align::Center => PdfAlign::Center,
                            Align::Right => PdfAlign::Right,
                            Align::Justify => PdfAlign::Left,
                            Align::Left => PdfAlign::Left,
                        };
                    let row=(text_x + extra,ly,(text_w - extra).max(8.));
                    let eqs=super::equations::eq_spans(&slice);
                    if eqs.is_empty() {paint_rich(&mut out,&slice,&spec,row,align,line.h_or(placed.style.line));}
                    else {
                        // `katexEqnNo`: the block's first plus those of earlier lines.
                        let mut no=eq_first.get(&block.id).copied().unwrap_or(0)+super::equations::eq_spans(&block.text).iter().filter(|(ix,_)|*ix<line.start).map(|(_,src)|crate::editor::math::numbers_in(src)).sum::<u32>();
                        let geoms=eqs.iter().map(|(ix,src)|{let g=eq(src,row.2,no,spec.color);no+=crate::editor::math::numbers_in(src);(*ix,g)}).collect::<Vec<_>>();
                        paint_with_equations(&mut out,&slice,&spec,row,align,line.h_or(placed.style.line),&geoms);
                    }
                    ly += line.h_or(placed.style.line);
                }
            }
        }
        let spec=super::render::spec_for(&super::notes::style(),1.);
        if let Some(title)=page.note_title {
            paint_rich(&mut out,&RichText::plain(crate::fd::bi(title)),&spec,(m.left,m.top,page.content_w),PdfAlign::Left,20.);
        } else if let Some(first)=page.notes.first() {
            out.items.push(Item::Line {x0:m.left,y0:m.top+first.y-6.,x1:m.left+120.,y1:m.top+first.y-6.,color:rgba(Theme::line_border()),width:1.});
        }
        for note in &page.notes {
            paint_rich(&mut out,&note.text,&spec,(m.left,m.top+note.y,page.content_w),PdfAlign::Left,note.h);
        }
        out_pages.push(out);
    }
    Ok((PdfDoc { w: doc_w * SCALE, h: doc_h * SCALE, scale: SCALE, pages: out_pages },warnings))
}

/// What stands before a list item's text (`w` is the item's, so that a number never folds).
fn paint_marker(out: &mut PagePaint, marker: &str, style: &layout::RunStyle, (x, y, w): (f32, f32, f32)) {
    let color = rgba(super::render::spec_for(style, 1.).color);
    out.items.push(Item::Text { x, y, w, align: PdfAlign::Left, line: style.line, spans: vec![Span { text: marker.to_string(), font: doc_font(), size: style.size, bold: style.bold, italic: false, color, bg: None, underline: false, strike: false }] });
}

/// 水印: the text turned about the text area's centre at its opacity, or the
/// faded picture; drawn before the content so it stays behind it.
fn paint_watermark(out: &mut PagePaint, mark: &crate::page::Watermark, page: &layout::Page) {
    let m = page.setup.margins;
    let (cw, ch) = (page.content_w, page.content_h);
    match mark {
        crate::page::Watermark::Text { text, font, .. } => {
            let Some(g) = pureoffice_core::watermark::text_mark(mark, cw, ch) else { return };
            let [a, b, c, d, tx, ty] = g.matrix();
            let span = Span { text: text.clone(), font: if font.is_empty() { doc_font() } else { font.clone() }, size: g.size, bold: false, italic: false, color: palette::hex(g.color), bg: None, underline: false, strike: false };
            let text = Item::Text { x: 0., y: 0., w: g.w, align: PdfAlign::Center, line: g.h, spans: vec![span] };
            out.items.push(Item::Transform { matrix: [a, b, c, d, m.left + tx, m.top + ty], items: vec![Item::Opacity { alpha: g.alpha, items: vec![text] }] });
        }
        crate::page::Watermark::Image { src, scale, washout } => {
            let Some(bytes) = image_bytes(src) else { return };
            let natural = image::load_from_memory(&bytes).ok().map(|i| (i.width() as f32, i.height() as f32)).unwrap_or((cw, ch));
            let (x, y, w, h) = pureoffice_core::watermark::image_box(*scale, natural, cw, ch);
            out.items.push(Item::Opacity { alpha: pureoffice_core::watermark::image_alpha(*washout), items: vec![Item::Image { bytes, x: m.left + x, y: m.top + y, w, h, crop: None }] });
        }
    }
}

/// 页面边框 and 分隔线 strokes.
fn paint_page_lines(out: &mut PagePaint, page: &layout::Page) {
    let ink = page.setup.borders.as_ref().map(|b| palette::hex(b.line.color & 0xFF_FFFF));
    let borders = page.setup.borders.as_ref().map(|b| super::page_deco::border_strokes(b, &page.setup, page.section_first)).unwrap_or_default();
    for s in borders {
        out.items.push(Item::Poly { pts: s.pts, closed: false, fill: None, stroke: ink, width: s.width });
    }
    for (x, y0, y1) in super::page_deco::column_rules(page) {
        out.items.push(Item::Line { x0: x, y0, x1: x, y1, color: rgba(Theme::text()), width: 0.75 });
    }
}

/// Header/footer: 10px caption text, the on-screen style.
fn hf_span(text: &str) -> Span {
    Span { text: text.to_string(), font: doc_font(), size: 10., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }
}

fn paint_header_footer(out: &mut PagePaint, story: &super::hf::Story) {
    if !story.visible { return; }
    for row in &story.rows {
        for placement in &row.parts {
            let (x, y) = (story.x + placement.x, story.y + row.y + placement.y);
            match &placement.content {
                super::hf::Content::Text { text, .. } => out.items.push(Item::Text {
                    x, y, w: placement.width, align: PdfAlign::Left, line: placement.height, spans: vec![hf_span(text)],
                }),
                super::hf::Content::Image(image) => if let Some(bytes) = image_bytes(&image.src) {
                    out.items.push(Item::Image { bytes, x, y, w: placement.width, h: placement.height, crop: image.crop });
                },
            }
        }
    }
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
    if let Some(hex)=m.color_hex {return palette::hex(hex);}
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
            let tracked_ins = m.tracked.as_ref().is_some_and(|t| t.kind == crate::model::TrackKind::Ins);
            let tracked_del = m.tracked.as_ref().is_some_and(|t| t.kind == crate::model::TrackKind::Del);
            if tracked_ins { color = rgba(theme::c(theme::craft::B500)); }
            if tracked_del { color = rgba(theme::c(theme::craft::R500)); }
            // `strong`, quotes and CJK punctuation pick other faces; `code`
            // and mono styles take the mono face.
            let mut family = if spec.mono || m.code { editor_theme::mono_font().to_string() } else { m.font.clone().unwrap_or_else(||spec.font.map(str::to_string).unwrap_or_else(doc_font)) };
            if !spec.mono && !m.code {
                if rt.text[a..b].chars().all(is_quote) {
                    family = theme::NUMERAL_FONT.to_string();
                } else if rt.text[a..b].chars().all(is_cjk_punct) {
                    family = CJK_PUNCT_FONT.to_string();
                }
            }
            out.push(Span {
                text: rt.text[a..b].to_string(),
                font: family,
                size: m.size.map(|pt|pt*crate::page::PX_PER_PT).unwrap_or(spec.size),
                bold: if m.code && !spec.mono { m.bold && bold() } else { m.bold || spec.weight.0 >= 600. && !m.regular() },
                italic: m.italic || spec.italic,
                color,
                bg,
                underline: link_line || m.underline || tracked_ins,
                strike: m.strike || tracked_del || spec.strike_all,
            });
        }
    }
    out
}

/// A line with tabs: each piece at its 制表位, leaders as repeated text.
fn paint_tabbed(out:&mut PagePaint,block:&Block,rt:&RichText,spec:&TextSpec,(x,y,w):(f32,f32,f32),origin:f32,line:f32) {
    let stops=block.ext.as_ref().map(|e|e.tabs.clone()).unwrap_or_default();
    let mut parts:Vec<Option<RichText>>=vec![];let mut cur=0;
    for (i,_) in rt.text.match_indices('\t') {if i>cur {parts.push(Some(super::render::slice_rich(rt,cur..i)));}parts.push(None);cur=i+1;}
    if cur<rt.text.len() {parts.push(Some(super::render::slice_rich(rt,cur..rt.text.len())));}
    let pieces:Vec<layout::TabPiece>=parts.iter().map(|p|match p {None=>layout::TabPiece {tab:true,w:0.,dec:None},Some(r)=>layout::TabPiece {tab:false,w:pdf::text_width(&spans_for(r,spec)),dec:r.text.find('.').map(|i|pdf::text_width(&spans_for(&super::render::slice_rich(r,0..i),spec)))}}).collect();
    for (part,(px0,pw,leader)) in parts.iter().zip(layout::tab_positions(origin,&stops,&pieces,w)) {
        match part {
            Some(r)=>paint_rich(out,r,spec,(x+px0,y,(w-px0).max(pw+1.)),PdfAlign::Left,line),
            None=>if let Some(ch)=leader.fill() {
                let unit=Span {text:ch.to_string(),font:doc_font(),size:spec.size,bold:false,italic:false,color:rgba(Theme::text()),bg:None,underline:false,strike:false};
                let n=((pw-4.)/pdf::text_width(std::slice::from_ref(&unit)).max(1.)).floor();
                if n>=1. {out.items.push(Item::Text {x:x+px0+2.,y,w:pw,align:PdfAlign::Left,line,spans:vec![Span {text:ch.to_string().repeat(n as usize),..unit}]});}
            },
        }
    }
}

fn paint_rich(out:&mut PagePaint,rt:&RichText,spec:&TextSpec,(x,y,w):(f32,f32,f32),align:PdfAlign,line:f32) {
    if rt.spans().any(|(_,m)|super::render::letter_gap(m)!=0.||m.ext.as_deref().is_some_and(|e|e.combine||e.ruby.is_some())) {paint_spaced(out,rt,spec,(x,y,w),align,line);return;}
    let spans=spans_for(rt,spec);
    if !rt.spans().any(|(_,m)|m.vert.is_some()) {out.items.push(Item::Text {x,y,w,align,line,spans});return;}
    let groups=rt.spans().map(|(range,m)| {let rich=super::render::slice_rich(rt,range);let spans=spans_for(&rich,spec);let dy=layout::vert_offset(m.vert,m.size.map(|v|v*crate::page::PX_PER_PT).unwrap_or(spec.size));(spans,dy)}).collect();out.items.push(Item::TextRow {x,y,w,align,line,groups});
}

/// A line holding inline equations: its text pieces as text, each U+FFFC as
/// the formula's vectors in its advance (on screen it is shaped as an
/// invisible stand-in; the text renderers would print it as "–"). The box's
/// middle sits on the line's middle, as `equations::measure` sizes the row.
fn paint_with_equations(out:&mut PagePaint,rt:&RichText,spec:&TextSpec,(x,y,w):(f32,f32,f32),align:PdfAlign,line:f32,eqs:&[(usize,Option<super::equations::EqGeom>)]) {
    type Piece<'a>=(Option<RichText>,Option<&'a super::equations::EqGeom>,f32);
    let text=|pieces:&mut Vec<Piece>,r:std::ops::Range<usize>| if r.start<r.end {let rich=super::render::slice_rich(rt,r);let pw=pdf::text_width(&spans_for(&rich,spec));pieces.push((Some(rich),None,pw));};
    let mut pieces:Vec<Piece>=vec![];let mut cur=0;
    for (ix,g) in eqs {text(&mut pieces,cur..*ix);pieces.push((None,g.as_ref(),g.as_ref().map_or(0.,|g|g.adv)));cur=ix+'\u{fffc}'.len_utf8();}
    text(&mut pieces,cur..rt.text.len());
    let total:f32=pieces.iter().map(|p|p.2).sum();
    let mut cx=x+match align {PdfAlign::Center=>((w-total)/2.).max(0.),PdfAlign::Right=>(w-total).max(0.),_=>0.};
    for (rich,geom,pw) in pieces {
        if let Some(rich)=rich {paint_rich(out,&rich,spec,(cx,y,pw+1.),PdfAlign::Left,line);}
        if let Some(g)=geom {out.items.extend(g.pdf_items((cx,y+line/2.)));}
        cx+=pw;
    }
}

/// 竖排: one character per item with its run's formatting, as
/// `vertical::place` lays them out.
fn paint_vertical(out:&mut PagePaint,paras:&[super::vertical::Para],(x,y,w,h):(f32,f32,f32,f32)) {
    for g in super::vertical::place(paras,w,h-4.).0 {
        let Some((text,style))=paras.get(g.para) else {continue};
        let spec=super::render::spec_for(style,1.);
        // Twice the square: a 带圈字符 is wider than its own.
        paint_rich(out,&g.rich(text),&spec,(x+g.x-g.step/2.,y+g.y,g.step*2.),PdfAlign::Center,g.step);
    }
}

/// 字符间距 (spaced runs one character at a time, the gap after each) and
/// 中文版式: 拼音指南 readings above, 带圈字符 rings, 双行合一 in two rows.
fn paint_spaced(out:&mut PagePaint,rt:&RichText,spec:&TextSpec,(x,y,w):(f32,f32,f32),align:PdfAlign,line:f32) {
    use unicode_segmentation::UnicodeSegmentation;
    enum Kind { Plain, Ruby(String), Ring(&'static str), Combine(Vec<Span>) }
    let half=|mut spans:Vec<Span>|{for s in &mut spans {s.size*=0.5;}spans};
    let mut pieces:Vec<(Vec<Span>,f32,f32,Kind)>=vec![];
    for (range,m) in rt.spans() {
        let gap=super::render::letter_gap(m);let ext=m.ext.as_deref();
        if let Some(e)=ext.and_then(|e|e.enclose) {
            for (i,g) in rt.text[range.clone()].grapheme_indices(true) {let spans=spans_for(&super::render::slice_rich(rt,range.start+i..range.start+i+g.len()),spec);let pw=pdf::text_width(&spans);pieces.push((spans,pw,gap,Kind::Ring(super::render::ring(e))));}
            continue;
        }
        if ext.is_some_and(|e|e.combine) {
            let text=&rt.text[range.clone()];let mid=super::render::combine_split(text);
            let top=half(spans_for(&super::render::slice_rich(rt,range.start..range.start+mid),spec));let bottom=half(spans_for(&super::render::slice_rich(rt,range.start+mid..range.end),spec));
            let pw=pdf::text_width(&top).max(pdf::text_width(&bottom));pieces.push((top,pw,gap,Kind::Combine(bottom)));continue;
        }
        let kind=ext.and_then(|e|e.ruby.clone()).filter(|r|!r.is_empty()).map_or(Kind::Plain,Kind::Ruby);
        if gap==0. {let spans=spans_for(&super::render::slice_rich(rt,range),spec);let pw=pdf::text_width(&spans);pieces.push((spans,pw,0.,kind));continue;}
        for (i,g) in rt.text[range.clone()].grapheme_indices(true) {let spans=spans_for(&super::render::slice_rich(rt,range.start+i..range.start+i+g.len()),spec);let pw=pdf::text_width(&spans);pieces.push((spans,pw,gap,Kind::Plain));}
    }
    // 拼音指南 keeps its room at the top of the line.
    let room=if pieces.iter().any(|p|matches!(p.3,Kind::Ruby(_))) {spec.size*layout::RUBY_ROOM} else {0.};
    let (ty,tline)=(y+room,(line-room).max(1.));
    let total:f32=pieces.iter().map(|(_,pw,gap,_)|pw+gap).sum();
    let mut cx=x+match align {PdfAlign::Center=>((w-total)/2.).max(0.),PdfAlign::Right=>(w-total).max(0.),_=>0.};
    for (spans,pw,gap,kind) in pieces {
        let pre=if matches!(kind,Kind::Ring(_)) {gap/2.} else {0.};
        let size=spans.first().map_or(spec.size,|s|s.size);
        match kind {
            Kind::Combine(bottom)=>{let rowh=size*1.2;let mid=ty+tline/2.;out.items.push(Item::Text {x:cx,y:mid-rowh,w:pw+1.,align:PdfAlign::Center,line:rowh,spans});out.items.push(Item::Text {x:cx,y:mid,w:pw+1.,align:PdfAlign::Center,line:rowh,spans:bottom});}
            Kind::Ruby(r)=>{let rs=vec![Span {text:r,size:size*0.5,..spans[0].clone()}];let rw=pdf::text_width(&rs);out.items.push(Item::Text {x:cx+(pw-rw)/2.,y,w:rw+1.,align:PdfAlign::Left,line:room.max(size*0.6),spans:rs});out.items.push(Item::Text {x:cx,y:ty,w:pw+1.,align:PdfAlign::Left,line:tline,spans});}
            Kind::Ring(g)=>{let rs=vec![Span {text:g.to_string(),size:size*1.35,bold:false,..spans[0].clone()}];let rw=pdf::text_width(&rs);out.items.push(Item::Text {x:cx+pre+(pw-rw)/2.,y:ty,w:rw+1.,align:PdfAlign::Left,line:tline,spans:rs});out.items.push(Item::Text {x:cx+pre,y:ty,w:pw+1.,align:PdfAlign::Left,line:tline,spans});}
            Kind::Plain=>out.items.push(Item::Text {x:cx,y:ty,w:pw+1.,align:PdfAlign::Left,line:tline,spans}),
        }
        cx+=pw+gap;
    }
}

/// Atomic blocks, mirroring `render::paint_atomic`: divider rules, bordered
/// table grids with joined cell text, images (real bitmaps — unlike the
/// on-screen placeholder box), the 目录, and a grey box for the rest.
fn word_art_colors(art:&crate::model::WordArt)->pureoffice_core::wordart::Colors {
    let color=|c:&crate::model::ColorName|pureoffice_core::wordart::ink(&c.0);
    pureoffice_core::wordart::Colors {fill:color(&art.fill),gradient:art.gradient.as_ref().map(color),outline:art.outline.as_ref().map(color),glow:art.glow.as_ref().map(color),shadow:palette::Rgba {r:0,g:0,b:0,a:0.4}}
}

/// What is printed besides the block itself.
#[derive(Clone, Copy)]
struct Print<'a> { blocks: &'a rustc_hash::FxHashMap<crate::model::BlockId, &'a Block>, toc: &'a [TocEntry], index: &'a [pureoffice_core::index::IndexLine], note_nos: &'a rustc_hash::FxHashMap<crate::model::BlockId, u32>, pages: &'a layout::Pages }

/// A 引用's bar or a 高亮块's field and icon, `at` this place on the page.
fn paint_frame(out: &mut PagePaint, print: Print, f: &layout::Drawn, (x, y): (f32, f32)) {
    let Some(block) = print.blocks.get(&f.id) else { return };
    let (x, y0) = (x + f.x, y + f.y);
    let BlockKind::Callout { emoji, bg, border, .. } = &block.kind else { out.items.push(Item::Rect { x, y: y0, w: layout::QUOTE_BAR, h: f.h, fill: Some(rgba(Theme::quote_bar())), stroke: None }); return };
    let (bg, border) = super::render::callout_colors(bg.as_ref(), border.as_ref());
    out.items.push(Item::Rect { x, y: y0, w: f.w, h: f.h, fill: Some(rgba(bg)), stroke: Some(rgba(border)) });
    if let Some(icon) = f.icon { out.items.push(Item::Text { x: x + layout::ICON.0, y: y + icon, w: layout::ICON.1 * 2., align: PdfAlign::Left, line: layout::BODY_LINE, spans: vec![Span { text: emoji.clone(), font: doc_font(), size: layout::ICON.1, bold: false, italic: false, color: rgba(Theme::text()), bg: None, underline: false, strike: false }] }); }
}

/// A table in a box, or what of it is seen on the page, and the ones in its cells.
fn paint_table(out: &mut PagePaint, block: &Block, t: &crate::model::Table, placed: &Placed, (x, y, w): (f32, f32, f32), seen: Seen, print: Print) -> Result<Vec<&'static str>, String> {
    let border = rgba(Theme::line_border());
    let mut warnings = vec![];
    // Column widths normalized to the placed width, mirroring the table's columns.
    let total: f32 = t.col_widths.iter().sum();
    let n = t.ncols().max(1);
    let widths: Vec<f32> = if total > 0. { t.col_widths.iter().map(|c| c / total * w).collect() } else { vec![w / n as f32; n] };
    let heights = print.pages.table_rows.get(&block.id).cloned().unwrap_or_else(|| vec![placed.h / t.rows.len().max(1) as f32; t.rows.len()]);
    // 表格样式: fills, border colour, bold / coloured header text.
    let look = block.ext.as_ref().and_then(|e| e.table.as_ref());
    let table_line = look.and_then(|l| pureoffice_core::table_style::table_style(&l.style)).map_or(border, |d| palette::hex(d.border));
    let table_line = (!pureoffice_core::table_style::is_plain(look)).then_some(table_line);
    let (from, to) = (seen.from.max(0.), seen.to.min(heights.iter().sum()));
    out.items.push(Item::Rect { x, y: y + from + seen.shift, w, h: to - from, fill: None, stroke: table_line });
    let mut bottom = 0f32;
    for (r, row) in t.rows.iter().enumerate() {
        let (mut cx, top) = (x, bottom);
        bottom += heights.get(r).copied().unwrap_or(0.);
        for (c, cell) in row.iter().enumerate() {
            let cw = widths.get(c).copied().unwrap_or(w / n as f32);
            let left = cx;
            cx += cw;
            let ch: f32 = heights.iter().skip(r).take(cell.rowspan.max(1) as usize).sum();
            if cell.is_covered() || !seen.has(top, ch) { continue }
            // A merged cell is as wide as its columns.
            let mw: f32 = widths.iter().skip(c).take(cell.colspan.max(1) as usize).sum();
            let styled = look.map(|l| pureoffice_core::table_style::cell_look(t, l, r, c));
            let fill = layout::row_tint(t, r).or_else(|| cell.bg.as_ref().and_then(|n| theme::block_bg(&n.0))).map(rgba).or_else(|| styled.and_then(|s| s.fill).map(palette::hex));
            let (from, to) = (top.max(seen.from), (top + ch).min(seen.to));
            out.items.push(Item::Rect { x: left, y: y + from + seen.shift, w: mw, h: to - from, fill, stroke: table_line });
            let down = y + top + seen.shift;
            if layout::goes_down(cell) {
                let paras = super::vertical::cell_paras(cell, print.note_nos, styled.is_some_and(|s| s.bold), styled.and_then(|s| s.text));
                let k = out.items.len();
                paint_vertical(out, &paras, (left + 5., down + 2., (mw - 10.).max(8.), (ch - 4.).max(8.)));
                if to - from < ch - 0.01 { let items = out.items.split_off(k); out.items.push(Item::Clip { x: left, y: y + from + seen.shift, w: mw, h: to - from, items }); }
                continue;
            }
            let seen = seen.below(top);
            let parts = layout::cell_parts(cell, ch, &print.pages.inlines, &print.pages.table_rows);
            for f in layout::cell_frames(&parts, mw - layout::CELL_PAD) {
                // Of one that goes on on the next page only what is here.
                let (y0, y1) = (f.y.max(seen.from), (f.y + f.h).min(seen.to));
                if y1 > y0 { paint_frame(out, print, &layout::Drawn { y: y0, h: y1 - y0, icon: f.icon.filter(|y| seen.has(*y, layout::BODY_LINE)), ..f }, (left + 6., down + 1.)); }
            }
            for part in parts {
                let boxes: Vec<(f32, f32)> = part.boxes().collect();
                let layout::CellPara { block: b, mut style, marker, right, .. } = part.para;
                if let Some(s) = styled { style.bold |= s.bold; style.ink = s.text.or(style.ink); }
                let (spec, room) = (super::render::spec_for(&style, 1.), style.indent + style.marker);
                let (px, pw) = (left + 6. + room, (mw - layout::CELL_PAD - room - right).max(8.));
                if let Some(marker) = marker && boxes.first().is_some_and(|(at, h)| seen.has(*at, *h)) { paint_marker(out, &marker, &style, (left + 6. + style.indent, down + 1. + part.y, mw - layout::CELL_PAD - style.indent)); }
                if let BlockKind::Table(t) = &b.kind {
                    warnings.extend(paint_table(out, b, t, placed, (px, down + 1. + part.y, pw), seen.below(part.y), print)?);
                } else if layout::is_box(&b.kind) {
                    let p = Placed { id: b.id, style, h: part.h, part: None, ..placed.clone() };
                    if seen.has(part.y, part.h) { warnings.extend(paint_atomic(out, b, &p, (px, down + 1. + part.y, pw), print)?); }
                } else if let Some(lines) = print.pages.inlines.get(&b.id) {
                    let line = b.para.line_height(style.line);
                    let mut at = part.y;
                    for (i, l) in lines.iter().enumerate() {
                        let (ly, h) = part.lines.and(boxes.get(i).copied()).unwrap_or((at, l.h_or(line)));
                        at = ly + h;
                        if !seen.has(ly, h) { continue }
                        let text = super::render::slice_rich(&b.text, l.start..l.end);
                        let text = super::notes::display_text(&text, print.note_nos.get(&b.id).copied().unwrap_or(1));
                        paint_rich(out, &text, &spec, (px, down + 1. + ly, pw), PdfAlign::Left, h);
                    }
                }
            }
        }
    }
    Ok(warnings)
}

fn paint_atomic(out: &mut PagePaint, block: &Block, placed: &Placed, (x, y, w): (f32, f32, f32), print: Print) -> Result<Vec<&'static str>, String> {
    let Print { toc, index, note_nos, pages, .. } = print;
    let border = rgba(Theme::line_border());
    let display=super::notes::display_text(&block.text,note_nos.get(&block.id).copied().unwrap_or(1));
    match &block.kind {
        BlockKind::TextBox(t) => {
            let bw=t.w.unwrap_or(200.).min(w); let h=placed.h;
            let col=|name:&crate::model::ColorName| super::render::box_color(&name.0).map(rgba);
            let fill=t.fill.as_ref().and_then(col); let edge=t.stroke.as_ref().and_then(col).unwrap_or(border);
            if let Some(art)=&t.word_art {
                let text=display.plain_text();let colors=word_art_colors(art);
                let (items,warning)=pureoffice_core::pdf::wordart_items_with_warning(art,&text,bw,h,&colors,&doc_font(),art.font_size.clamp(8.,144.)).map_err(|e|format!("WordArt PDF assembly failed / 艺术字 PDF 组装失败: {e}"))?;
                out.items.push(Item::Transform {matrix:[1.,0.,0.,1.,x,y],items});
                return Ok(warning.into_iter().collect());
            } else {
                use crate::model::BoxShape;
                match t.shape {
                    BoxShape::Line=>out.items.push(Item::Line { x0:x,y0:y+h/2.,x1:x+bw,y1:y+h/2.,color:edge,width:t.stroke_w.max(1.) }),
                    BoxShape::Rect=>out.items.push(Item::Rect { x,y,w:bw,h,fill,stroke:(t.stroke_w>0.).then_some(edge) }),
                    shape=>out.items.push(Item::Poly { pts:shape.outline(bw,h).into_iter().map(|(px,py)|(x+px,y+py)).collect(),closed:true,fill,stroke:(t.stroke_w>0.).then_some(edge),width:t.stroke_w }),
                }
                if t.vertical && t.shape!=BoxShape::Line {
                    let (l,tp,r,bt)=t.shape.text_inset();
                    paint_vertical(out,&super::vertical::box_paras(block,note_nos,placed.style),(x+bw*l+8.,y+h*tp+4.,(bw*(1.-l-r)-16.).max(8.),(h*(1.-tp-bt)-8.).max(8.)));
                    return Ok(vec![]);
                }
                if !matches!(t.shape,BoxShape::Rect|BoxShape::Ellipse|BoxShape::Line) {
                    // Gallery shapes: the body centred inside the shape's text inset.
                    let (l,tp,r,bt)=t.shape.text_inset();let (ix,iy,iw,ih)=(x+bw*l+6.,y+h*tp,(bw*(1.-l-r)-12.).max(1.),h*(1.-tp-bt));
                    let spec=super::render::spec_for(&layout::RunStyle {size:11.,line:14.,..placed.style},1.);
                    let lines:Vec<_>=pages.inlines.get(&block.id).cloned().unwrap_or_default();let total:f32=lines.iter().map(|l|l.h_or(14.)).sum();let mut cy=iy+((ih-total)/2.).max(0.);
                    for l in &lines {let rich=super::render::slice_rich(&block.text,l.start..l.end);let rich=super::notes::display_text(&rich,note_nos.get(&block.id).copied().unwrap_or(1));paint_rich(out,&rich,&spec,(ix,cy,iw),PdfAlign::Center,l.h_or(14.));cy+=l.h_or(14.);}
                    return Ok(vec![]);
                }
                if t.shape!=BoxShape::Line {
                    if let Some(lines)=pages.inlines.get(&block.id) {let spec=super::render::spec_for(&layout::RunStyle {size:11.,line:14.,..placed.style},1.);let mut cy=y+4.;for l in lines {let rich=super::render::slice_rich(&block.text,l.start..l.end);let rich=super::notes::display_text(&rich,note_nos.get(&block.id).copied().unwrap_or(1));paint_rich(out,&rich,&spec,(x+8.,cy,(bw-16.).max(1.)),PdfAlign::Left,l.h_or(14.));cy+=l.h_or(14.);}return Ok(vec![]);}
                    let spec=super::render::spec_for(&layout::RunStyle {size:11.,line:14.,..placed.style},1.);let mut start=0;
                    for (i,line) in display.text.split('\n').enumerate() {
                        let mut rich=RichText::default();let part=super::render::slice_rich(&display,start..start+line.len());rich.text.push_str(&part.text);rich.runs.extend(part.runs);start+=line.len()+1;
                        paint_rich(out,&rich,&spec,(x+8.,y+4.+i as f32*14.,(bw-16.).max(1.)),PdfAlign::Left,14.);
                    }
                }
            }
        }
        BlockKind::Chart(c) => out.items.extend(crate::charts::pdf_items(&c.chart,x,y,c.w.min(w),placed.h)),
        BlockKind::Divider => {
            if let Some(tint) = layout::block_tint(block) { out.items.push(Item::Rect { x, y, w, h: placed.h, fill: Some(rgba(tint)), stroke: None }); }
            out.items.push(Item::Line { x0: x, y0: y + placed.h / 2., x1: x + w, y1: y + placed.h / 2., color: border, width: 1. });
        }
        BlockKind::Table(t) => {
            let Some(part) = placed.part else { return paint_table(out, block, t, placed, (x, y, w), Seen::ALL, print) };
            let mut warnings = paint_table(out, block, t, placed, (x, y, w), Seen { from: part.from, to: part.to, shift: part.head - part.from }, print)?;
            if part.head > 0. { warnings.extend(paint_table(out, block, t, placed, (x, y, w), Seen { from: 0., to: part.head, shift: 0. }, print)?); }
            return Ok(warnings);
        }
        BlockKind::Image { src, caption, crop, .. } => {
            if let Some(bytes) = image_bytes(src) {
                let cap = caption.as_ref().filter(|c| !c.is_empty());
                let (dx, dw, dh) = super::images::frame(block, w, placed.h - if cap.is_some() { super::images::CAPTION_H } else { 0. });
                out.items.push(Item::Picture { bytes, x: x + dx, y, w: dw, h: dh, crop: super::images::pdf_crop_insets(*crop) });
                if let Some(tint) = layout::block_tint(block) { out.items.push(Item::Rect { x: x + dx, y, w: dw, h: dh, fill: None, stroke: Some(rgba(tint)) }); }
                if let Some(cap) = cap {
                    // Under the picture's middle, with the room the column leaves there.
                    let mid = dx + dw / 2.;
                    let half = mid.min(w - mid);
                    out.items.push(Item::Text { x: x + mid - half, y: y + placed.h - 14., w: half * 2., align: PdfAlign::Center, line: 0., spans: vec![Span { text: cap.clone(), font: doc_font(), size: 11., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }] });
                }
            } else {
                // Same placeholder the screen draws: bordered box + 图片/caption.
                out.items.push(Item::Rect { x, y, w, h: placed.h, fill: None, stroke: Some(border) });
                let text = [Some(crate::settings::text("图片").to_string()), caption.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
                out.items.push(Item::Text { x, y: y + (placed.h - 11.) / 2., w, align: PdfAlign::Center, line: 0., spans: vec![Span { text, font: doc_font(), size: 11., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }] });
            }
        }
        BlockKind::Raw { tag, xml } if tag == pureoffice_core::index::TAG => {
            // 索引: the same columns as the screen.
            let lines = index;
            if lines.is_empty() {
                out.items.push(Item::Text { x, y: y + 4., w, align: PdfAlign::Left, line: layout::INDEX_LINE, spans: vec![Span { text: crate::settings::text("未找到索引项。").to_string(), font: doc_font(), size: 11., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }] });
            }
            let cols = super::index_ui::columns_of(lines, xml);
            let cw = (w - 16. * (cols.len().max(1) - 1) as f32) / cols.len().max(1) as f32;
            for (ci, col) in cols.iter().enumerate() {
                for (ri, l) in col.iter().enumerate() {
                    let ix = (l.level as f32 - 1.) * 16.;
                    out.items.push(Item::Text { x: x + ci as f32 * (cw + 16.) + ix, y: y + 4. + ri as f32 * layout::INDEX_LINE, w: cw - ix, align: PdfAlign::Left, line: layout::INDEX_LINE, spans: vec![Span { text: pureoffice_core::index::line_text(l), font: doc_font(), size: 12., bold: false, italic: false, color: rgba(Theme::text()), bg: None, underline: false, strike: false }] });
                }
            }
        }
        BlockKind::Raw { tag, xml } if tag == pureoffice_core::toc::TAG => {
            // The on-screen 目录: indented entries with right page numbers.
            let mut ty = y + 4.;
            let entries = super::toc_entries(toc, pureoffice_core::toc::levels(xml));
            if entries.is_empty() {
                out.items.push(Item::Text { x, y: ty, w, align: PdfAlign::Left, line: 20., spans: vec![Span { text: crate::settings::text("目录（无标题）").to_string(), font: doc_font(), size: 11., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }] });
            }
            for entry in placed.lines.iter().filter_map(|l| entries.get(l.start)) {
                let ex = x + (entry.level.saturating_sub(1)) as f32 * 16.;
                out.items.push(Item::Text { x: ex, y: ty, w, align: PdfAlign::Left, line: 22., spans: vec![Span { text: entry.text.clone(), font: doc_font(), size: if entry.level == 1 { 12. } else { 11. }, bold: false, italic: false, color: rgba(Theme::text()), bg: None, underline: false, strike: false }] });
                out.items.push(Item::Text { x, y: ty, w: w - 4., align: PdfAlign::Right, line: 22., spans: vec![Span { text: entry.page.to_string(), font: doc_font(), size: 11., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }] });
                ty += 22.;
            }
        }
        // An empty one, of which only the frame is to be seen.
        BlockKind::Callout { .. } => {}
        _ => {
            // Everything else is a grey box like the screen's "—" / 分页符.
            let text = if matches!(block.kind, BlockKind::PageBreak) { crate::settings::text("分页符").to_string() } else { "—".to_string() };
            out.items.push(Item::Rect { x, y, w, h: placed.h, fill: layout::block_tint(block).map(rgba), stroke: Some(border) });
            out.items.push(Item::Text { x, y: y + (placed.h - 11.) / 2., w, align: PdfAlign::Center, line: 0., spans: vec![Span { text, font: doc_font(), size: 11., bold: false, italic: false, color: rgba(Theme::text_caption()), bg: None, underline: false, strike: false }] });
        }
    }
    Ok(vec![])
}

/// Image bytes for a source: `data:` payloads decode inline, remote URLs are
/// dropped (no network during export), library paths resolve via `own_file`.
fn image_bytes(src: &str) -> Option<Vec<u8>> {
    if let Some(data) = src.strip_prefix("data:") {
        let (_, b64) = data.split_once(",")?;
        return decode_base64(b64);
    }
    if src.starts_with("http://") || src.starts_with("https://") {
        return None;
    }
    let root = super::docview::media_root();
    let path = crate::store::own_file(&root, src)?;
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
    fn item_spans(item:&super::Item)->Vec<&super::Span> {match item {super::Item::Text {spans,..}=>spans.iter().collect(),super::Item::TextRow {groups,..}=>groups.iter().flat_map(|(s,_)|s).collect(),_=>vec![]}}
    fn suppress_decoration(spans:&mut [super::Span], suffix:&str, underline:bool, strike:bool) {for span in spans {if span.text.ends_with(suffix) {span.underline &= !underline;span.strike &= !strike;}}}
    fn suppress_decoration_in(items:&mut [super::Item], suffix:&str, underline:bool, strike:bool) {for item in items {match item {super::Item::Text {spans,..}=>suppress_decoration(spans,suffix,underline,strike),super::Item::TextRow {groups,..}=>for (spans,_) in groups {suppress_decoration(spans,suffix,underline,strike)},super::Item::Clip {items,..}|super::Item::Transform {items,..}|super::Item::Opacity {items,..}=>suppress_decoration_in(items,suffix,underline,strike),_=>{}}}}
    fn count_item(items:&[super::Item], predicate:&impl Fn(&super::Item)->bool)->usize {items.iter().map(|item|(if predicate(item){1}else{0})+match item {super::Item::Clip {items,..}|super::Item::Transform {items,..}|super::Item::Opacity {items,..}=>count_item(items,predicate),_=>0}).sum()}
    fn text_count(items:&[super::Item], needle:&str)->usize {items.iter().map(|item|match item {super::Item::Text {spans,..}=>spans.iter().map(|s|s.text.matches(needle).count()).sum(),super::Item::TextRow {groups,..}=>groups.iter().flat_map(|(spans,_)|spans).map(|s|s.text.matches(needle).count()).sum(),super::Item::Clip {items,..}|super::Item::Transform {items,..}|super::Item::Opacity {items,..}=>text_count(items,needle),_=>0}).sum()}
    fn strip_transparent_text(items:&mut Vec<super::Item>) {items.retain(|item|!matches!(item,super::Item::Text {spans,..} if !spans.is_empty()&&spans.iter().all(|s|s.color.a==0.)));for item in items {match item {super::Item::Clip {items,..}|super::Item::Transform {items,..}|super::Item::Opacity {items,..}=>strip_transparent_text(items),_=>{}}}}
    fn differing_pixels(a:&[u8],b:&[u8])->usize {a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0.iter()).filter(|(x,y)|x[..3]!=y[..3]).count()}

    /// A heading's runs are bold in the PDF unless they say 不加粗.
    #[test]
    fn a_heading_that_is_not_bold_prints_so() {
        use crate::model::{Block, BlockKind, Marks, RichText};
        let mut regular = Marks::default();
        regular.set_regular(true);
        let mut t = RichText::plain("甲");
        t.push("乙", regular.clone());
        t.push("丙", Marks { bold: true, ..regular });
        let doc = crate::model::Document { blocks: vec![Block::new(BlockKind::Heading { level: 1, seq_auto: false }, t)], ..Default::default() };
        let setup = crate::page::PageSetup::default();
        let pages = super::layout::paginate(&doc, &setup, &mut |b, s, w| super::layout::para_lines(&b.text.text, s, w));
        let out = super::build(&doc, &setup, &pages, &[]).unwrap();
        let bold: Vec<_> = out.pages[0].items.iter().flat_map(item_spans).filter(|s| "甲乙丙".contains(&s.text)).map(|s| (s.text.clone(), s.bold)).collect();
        assert_eq!(bold, [("甲".into(), true), ("乙".into(), false), ("丙".into(), true)]);
    }

    /// 水印 / 页面边框 / 分栏 reach the PDF: the turned, faded watermark text
    /// stays searchable, borders stroke in their color, columns keep each
    /// text row inside its column and draw the 分隔线; a picture watermark
    /// is a faded image.
    #[test]
    fn watermark_borders_and_columns_paint_into_pdf() {
        use crate::page::{BorderApply, BorderLine, Columns, LineStyle, PageBorders, Watermark};
        use base64::Engine as _;
        let mut setup = crate::page::PageSetup::default();
        setup.watermark = Some(Watermark::text("内部资料"));
        setup.borders = Some(PageBorders { line: BorderLine { style: LineStyle::Single, color: 0xC00000, width: 1.5, space: 24. }, sides: [true; 4], from_page: true, apply: BorderApply::All });
        setup.columns = Some(Columns { count: 2, space: 30., widths: vec![], separator: true });
        let doc = crate::model::Document { blocks: (0..80).map(|i| crate::model::Block::text(&format!("段落{i} {}", "分栏内容".repeat(8)))).collect(), ..Default::default() };
        let pages = super::layout::paginate(&doc, &setup, &mut |b, s, w| super::layout::para_lines(&b.text.text, s, w));
        let out = super::build(&doc, &setup, &pages, &[]).unwrap();
        let items = &out.pages[0].items;
        let mark = items.iter().find_map(|i| match i { super::Item::Transform { matrix, items } => Some((matrix, items)), _ => None }).expect("watermark transform");
        assert!(mark.0[1] < -0.5, "rises to the right: {:?}", mark.0);
        assert!(matches!(&mark.1[0], super::Item::Opacity { alpha, .. } if (*alpha - 0.5).abs() < 0.01));
        assert_eq!(text_count(items, "内部资料"), 1);
        let borders = items.iter().filter(|i| matches!(i, super::Item::Poly { stroke: Some(c), .. } if (c.r, c.g, c.b) == (0xC0, 0, 0))).count();
        assert_eq!(borders, 4);
        let rules: Vec<_> = items.iter().filter_map(|i| match i { super::Item::Line { x0, x1, .. } if x0 == x1 => Some(*x0), _ => None }).collect();
        let m = setup.margins;
        assert_eq!(rules.len(), 1);
        assert!((rules[0] - (m.left + setup.content_w() / 2.)).abs() < 0.6, "{rules:?}");
        // Body rows (top level: the watermark is inside its transform) sit in a column.
        let col_w = (setup.content_w() - 30.) / 2.;
        let rows: Vec<_> = items.iter().filter_map(|i| match i { super::Item::Text { x, w, .. } | super::Item::TextRow { x, w, .. } => Some((*x, *w)), _ => None }).collect();
        assert!(rows.iter().any(|(x, _)| *x > m.left + col_w), "second column used");
        assert!(rows.iter().all(|(x, w)| *x + *w <= m.left + setup.content_w() + 0.6 && *w <= col_w + 0.6), "{rows:?}");
        // Picture watermark: an Opacity group around the image.
        let mut png = vec![];
        image::DynamicImage::new_rgb8(8, 4).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        setup.watermark = Some(Watermark::Image { src: format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&png)), scale: 0., washout: true });
        setup.borders = None;
        let out = super::build(&doc, &setup, &pages, &[]).unwrap();
        assert!(out.pages[0].items.iter().any(|i| matches!(i, super::Item::Opacity { alpha, items } if (*alpha - 0.3).abs() < 0.01 && matches!(&items[0], super::Item::Image { w, .. } if (*w - setup.content_w()).abs() < 0.6))));
        pureoffice_core::pdf_portable::render(&out).unwrap();
    }

    #[test]
    fn mixed_paper_docx_fixture_uses_three_page_sizes_in_layout_and_pdf() {
        let imported = pureoffice_core::docx::import(
            include_bytes!("../../crates/core/tests/fixtures/mixed-paper-input.docx"),
            &Default::default(),
        ).unwrap();
        let pages = layout::paginate(&imported.doc, &imported.page, &mut |block, style, width| {
            layout::para_lines(&block.text.text, style, width)
        });
        assert_eq!(pages.len(), 3);
        assert_eq!(pages.pages.iter().map(|page| (page.setup.paper, page.setup.portrait)).collect::<Vec<_>>(), vec![
            (crate::page::Paper::A4, true),
            (crate::page::Paper::Letter, false),
            (crate::page::Paper::A5, true),
        ]);

        let output = build(&imported.doc, &imported.page, &pages, &[]).unwrap();
        let parsed = pureoffice_pdf::Pdf::open(pureoffice_core::pdf_portable::render(&output).unwrap()).unwrap();
        assert_eq!(parsed.pages.len(), 3);
        for (actual, page) in parsed.pages.iter().zip(&pages.pages) {
            let (width, height) = page.setup.size_px();
            assert!((actual.0 - width * 0.75).abs() < 0.1);
            assert!((actual.1 - height * 0.75).abs() < 0.1);
        }
    }

    #[test]
    fn explicit_title_page_false_keeps_first_page_header_in_writer_and_pdf() {
        let source = pureoffice_opc::Package::read(include_bytes!("../../crates/core/tests/fixtures/NEW-continuous-odd-even.docx")).unwrap();
        for value in ["0", "false", "off"] {
            let mut package = source.clone();
            let xml = package.text("word/document.xml").unwrap().replace("<w:titlePg w:val=\"0\"/>", &format!("<w:titlePg w:val=\"{value}\"/>"));
            package.put("word/document.xml", xml, None);
            let imported = pureoffice_core::docx::import(&package.write(), &Default::default()).unwrap();
            let mut pages = layout::paginate(&imported.doc, &imported.page, &mut |block, style, width| layout::para_lines(&block.text.text, style, width));
            let total = pages.len();
            let (header, footer) = super::super::render::header_footer_lines_for_page(&pages.pages[0].setup, 1, total, pages.pages[0].section_first).unwrap();
            assert_eq!(header, vec!["OPEN ODD HEADER"]);
            assert_eq!(footer, vec!["OPEN ODD FOOTER"]);
            let output = build(&imported.doc, &imported.page, &pages, &[]).unwrap();
            for renderer in [pdf::render, pureoffice_core::pdf_portable::render] {
                let parsed = pureoffice_pdf::Pdf::open(renderer(&output).unwrap()).unwrap();
                assert!(parsed.text(0).contains("OPEN ODD HEADER"), "titlePg={value}");
                assert!(parsed.text(0).contains("OPEN ODD FOOTER"), "titlePg={value}");
            }
            std::sync::Arc::make_mut(&mut pages.pages[0].setup).title_page = true;
            let (first_header, first_footer) = super::super::render::header_footer_lines_for_page(&pages.pages[0].setup, 1, total, pages.pages[0].section_first).unwrap();
            assert_eq!(first_header, vec!["OPEN FIRST HEADER NOT EXPECTED"]);
            assert!(first_footer.iter().all(String::is_empty));
            let output = build(&imported.doc, &imported.page, &pages, &[]).unwrap();
            assert_eq!(text_count(&output.pages[0].items, "OPEN FIRST HEADER NOT EXPECTED"), 1);
            assert_eq!(text_count(&output.pages[0].items, "OPEN ODD HEADER"), 0);
            assert_eq!(text_count(&output.pages[0].items, "OPEN ODD FOOTER"), 0);
            for renderer in [pdf::render, pureoffice_core::pdf_portable::render] {
                let parsed = pureoffice_pdf::Pdf::open(renderer(&output).unwrap()).unwrap();
                assert!(parsed.text(0).contains("OPEN FIRST HEADER NOT EXPECTED"), "titlePg={value}");
                assert!(!parsed.text(0).contains("OPEN ODD FOOTER"), "titlePg={value}");
            }
        }
    }

    #[test]
    fn qa_title_page_true_renders_explicit_first_header_and_footer_in_writer_and_pdf() {
        let mut imported = pureoffice_core::docx::import(
            include_bytes!("../../crates/core/tests/fixtures/qa3354134-inherited-image-titlepg.docx"),
            &Default::default(),
        ).unwrap();
        let pages = layout::paginate(&imported.doc, &imported.page, &mut |block, style, width| {
            layout::para_lines(&block.text.text, style, width)
        });
        let page = &pages.pages[0];
        assert!(page.setup.title_page);
        assert!(page.section_first);
        let (header, footer) = super::super::render::header_footer_lines_for_page(&page.setup, 1, pages.len(), page.section_first).unwrap();
        assert_eq!(header, vec!["INHERITED FIRST HEADER "]);
        assert_eq!(footer, vec!["INHERITED FIRST FOOTER "]);
        let output = build(&imported.doc, &imported.page, &pages, &[]).unwrap();
        for renderer in [pdf::render, pureoffice_core::pdf_portable::render] {
            let parsed = pureoffice_pdf::Pdf::open(renderer(&output).unwrap()).unwrap();
            assert!(parsed.text(0).contains("INHERITED FIRST HEADER"));
            assert!(parsed.text(0).contains("INHERITED FIRST FOOTER"));
        }
        for block in &mut imported.doc.blocks {
            if let pureoffice_core::model::BlockKind::Section { setup, raw, .. } = &mut block.kind { setup.title_page = false; raw.clear(); }
        }
        imported.page.title_page = false;
        let saved = pureoffice_core::docx::export(&imported.doc, &pureoffice_core::docx::Options { page: Some(&imported.page), ..Default::default() });
        imported = pureoffice_core::docx::import(&saved.bytes, &Default::default()).unwrap();
        let first = imported.doc.blocks.iter().find_map(|block| match &block.kind {
            pureoffice_core::model::BlockKind::Section { setup, .. } => Some(setup), _ => None,
        }).unwrap();
        assert!(!first.title_page);
        assert!(first.header_first.as_ref().is_some_and(|story| story.text.contains("INHERITED FIRST HEADER")));
        assert!(first.footer_first.as_ref().is_some_and(|story| story.text.contains("INHERITED FIRST FOOTER")));
        for pass in 0..2 {
            for block in &mut imported.doc.blocks {
                if let pureoffice_core::model::BlockKind::Section { setup, raw, .. } = &mut block.kind { setup.title_page = true; raw.clear(); }
            }
            imported.page.title_page = true;
            let saved = pureoffice_core::docx::export(&imported.doc, &pureoffice_core::docx::Options { page: Some(&imported.page), ..Default::default() });
            imported = pureoffice_core::docx::import(&saved.bytes, &Default::default()).unwrap_or_else(|error| panic!("first story save/reimport pass {pass}: {error}"));
            let pages = layout::paginate(&imported.doc, &imported.page, &mut |block, style, width| layout::para_lines(&block.text.text, style, width));
            let page = &pages.pages[0];
            assert!(page.setup.title_page && page.section_first);
            let (header, footer) = super::super::render::header_footer_lines_for_page(&page.setup, 1, pages.len(), page.section_first).unwrap();
            assert!(header.join("\n").contains("INHERITED FIRST HEADER"));
            assert!(footer.join("\n").contains("INHERITED FIRST FOOTER"));
        }
    }

    #[test]
    fn qa_inherited_header_footer_images_are_painted_in_writer_and_pdf() {
        let imported = pureoffice_core::docx::import(
            include_bytes!("../../crates/core/tests/fixtures/qa3354134-inherited-image-titlepg.docx"),
            &Default::default(),
        ).unwrap();
        let pages = layout::paginate(&imported.doc, &imported.page, &mut |block, style, width| {
            layout::para_lines(&block.text.text, style, width)
        });
        let output = build(&imported.doc, &imported.page, &pages, &[]).unwrap();
        let first = &pages.pages[0];
        let hf = super::super::hf::page_layout(&first.setup, 1, pages.len(), first.section_first, false, false);
        let placed_hf_images = hf.header.rows.iter().chain(&hf.footer.rows).flat_map(|row| &row.parts)
            .filter(|part| matches!(&part.content, super::super::hf::Content::Image(_))).count();
        assert!(placed_hf_images >= 2, "Writer shared layout omitted inherited H/F image placements: {hf:?}");
        let pdf_items = count_item(&output.pages[0].items, &|item| matches!(item, super::Item::Image { .. }));
        assert!(pdf_items >= placed_hf_images, "PDF page items omitted H/F image placements: {pdf_items} < {placed_hf_images}");
        let bytes = pureoffice_core::pdf_portable::render(&output).unwrap();
        let rendered = pureoffice_pdf::Pdf::open(bytes).unwrap().render(0, 1.).unwrap();
        let mut without_hf_images = output.clone();
        let mut remaining = placed_hf_images;
        without_hf_images.pages[0].items.retain(|item| {
            if remaining > 0 && matches!(item, super::Item::Image { .. }) { remaining -= 1; false } else { true }
        });
        assert_eq!(remaining, 0, "expected H/F placements are top-level PDF image items");
        let without = pureoffice_pdf::Pdf::open(pureoffice_core::pdf_portable::render(&without_hf_images).unwrap()).unwrap().render(0, 1.).unwrap();
        assert!(differing_pixels(&rendered.rgba, &without.rgba) > 100, "PDF raster is unchanged after removing H/F image items");
    }

    /// A picture is exported where the page shows it: its alignment, its own
    /// size (enlarged ones too) and the caption under it.
    #[test]
    fn pictures_keep_their_alignment_and_size_in_the_pdf() {
        use base64::Engine as _;
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbImage::from_pixel(40, 20, image::Rgb([200, 0, 0])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let src = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png.into_inner()));
        let picture = |align, width: Option<f32>, caption: Option<&str>| {
            let mut b = Block::new(BlockKind::Image { src_kind: "src".into(), src: src.clone(), width, height: width.map(|w| w / 2.), caption: caption.map(Into::into), crop: None, wrap: None }, RichText::default());
            b.align = align;
            b
        };
        let setup = crate::page::PageSetup::default();
        let (left, w) = (setup.margins.left, setup.content_w());
        for (align, width, want) in [(Align::Left, None, (0., 40.)), (Align::Center, Some(200.), ((w - 200.) / 2., 200.)), (Align::Right, Some(200.), (w - 200., 200.)), (Align::Right, None, (w - 40., 40.))] {
            for caption in [None, Some("图 1")] {
                let doc = Document { blocks: vec![picture(align, width, caption)], ..Default::default() };
                let pages = layout::paginate(&doc, &setup, &mut |b, s, w| layout::para_lines(&b.text.text, s, w));
                let out = build(&doc, &setup, &pages, &[]).unwrap();
                let items = &out.pages[0].items;
                let Some(super::Item::Picture { x, w: dw, h, .. }) = items.iter().find(|i| matches!(i, super::Item::Picture { .. })) else { panic!("{items:?}") };
                assert!((x - left - want.0).abs() < 0.1 && (dw - want.1).abs() < 0.1 && (h - want.1 / 2.).abs() < 0.1, "{align:?} {x} {dw} {h}");
                if caption.is_some() {
                    let Some(super::Item::Text { x: tx, w: tw, .. }) = items.iter().find(|i| matches!(i, super::Item::Text { spans, .. } if spans.iter().any(|s| s.text == "图 1"))) else { panic!() };
                    assert!((tx + tw / 2. - x - dw / 2.).abs() < 0.1);
                }
            }
        }
    }

    #[test]
    fn body_writer_pdf_crop_uses_screen_endpoints_and_keeps_header_insets() {
        use base64::Engine as _;
        let grid=[
            [[0,0,255],[255,0,0],[0,255,0],[255,255,0],[255,0,255]],
            [[0,255,255],[255,128,0],[255,255,255],[0,0,0],[0,128,128]],
            [[128,0,128],[128,128,0],[0,128,255],[255,0,128],[128,128,128]],
            [[64,0,128],[128,255,0],[128,64,0],[90,90,90],[0,0,128]],
            [[192,192,192],[64,64,64],[0,255,128],[255,128,128],[255,255,255]],
        ];
        let data_image=|invert:bool| {
            let image=image::RgbaImage::from_fn(100,100,|x,y| {
                let mut color=grid[(y/20) as usize][(x/20) as usize];
                if invert { color=color.map(|channel|255-channel); }
                image::Rgba([color[0],color[1],color[2],255])
            });
            let mut png=std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(image).write_to(&mut png,image::ImageFormat::Png).unwrap();
            let bytes=png.into_inner();
            (format!("data:image/png;base64,{}",base64::engine::general_purpose::STANDARD.encode(&bytes)),bytes)
        };
        let (body_src,body_bytes)=data_image(false);
        let (header_src,header_bytes)=data_image(true);
        let build_for_crop=|crop:Option<[f32;4]>,include_header:bool| {
            let mut doc=super::Document::default();
            doc.blocks=vec![super::Block::new(super::BlockKind::Image {
                src_kind:"src".into(),src:body_src.clone(),width:Some(180.),height:Some(180.),caption:None,crop,wrap:None,
            },super::RichText::default())];
            let mut setup=crate::page::PageSetup::default();
            if include_header {
                setup.header.images.push(crate::page::HeaderFooterImage {
                    offset:0,src:header_src.clone(),width:Some(100.),height:Some(100.),crop:Some([0.2,0.1,0.2,0.3]),
                });
            }
            let pages=super::layout::paginate(&doc,&setup,&mut |block,style,width|super::layout::para_lines(&block.text.text,style,width));
            super::build(&doc,&setup,&pages,&[]).unwrap()
        };
        fn raster(doc:&super::PdfDoc)->pureoffice_pdf::Bitmap {
            pureoffice_pdf::Pdf::open(pureoffice_core::pdf_portable::render(doc).unwrap()).unwrap().render(0,1.).unwrap()
        }
        fn item_for<'a>(items:&'a [super::Item],source:&[u8])->&'a super::Item {
            items.iter().find(|item|matches!(item,super::Item::Image {bytes,..}|super::Item::Picture {bytes,..} if bytes.as_slice()==source)).unwrap()
        }
        fn pixel(bitmap:&pureoffice_pdf::Bitmap,item:&super::Item,u:f32,v:f32)->[u8;3] {
            let (super::Item::Image {x,y,w,h,..}|super::Item::Picture {x,y,w,h,..})=item else {unreachable!()};
            let px=((*x+*w*u)*0.75).floor().max(0.) as usize;
            let py=((*y+*h*v)*0.75).floor().max(0.) as usize;
            let at=(py*bitmap.width as usize+px)*4;
            [bitmap.rgba[at],bitmap.rgba[at+1],bitmap.rgba[at+2]]
        }

        let endpoint_crop=Some([0.2,0.1,0.8,0.7]);
        let inset_crop=[0.2,0.1,1.-0.8,1.-0.7];
        let header_crop=[0.2,0.1,0.2,0.3];
        let output=build_for_crop(endpoint_crop,true);
        let bitmap=raster(&output);
        let body=item_for(&output.pages[0].items,&body_bytes);
        assert_eq!(pixel(&bitmap,body,0.1,0.1),grid[0][1]);
        assert_eq!(pixel(&bitmap,body,0.9,0.9),grid[3][3]);
        assert!(matches!(body,super::Item::Picture {crop:Some(crop),..} if *crop==inset_crop));
        let header=item_for(&output.pages[0].items,&header_bytes);
        assert!(matches!(header,super::Item::Image {crop:Some(crop),..} if *crop==header_crop));
        assert_eq!(pixel(&bitmap,header,0.1,0.1),grid[0][1].map(|channel|255-channel));

        let full=raster(&build_for_crop(Some([0.,0.,1.,1.]),false));
        let uncropped=raster(&build_for_crop(None,false));
        let invalid=raster(&build_for_crop(Some([0.8,0.1,0.2,0.7]),false));
        let degenerate=raster(&build_for_crop(Some([0.2,0.1,0.2,0.7]),false));
        assert_eq!(full.rgba,uncropped.rgba);
        assert_eq!(invalid.rgba,uncropped.rgba);
        assert_eq!(degenerate.rgba,uncropped.rgba);
    }

    #[test]
    fn qa_hf_pdf_evidence_files_from_docx_recovery_and_pdf_inputs() {
        let Some(directory) = std::env::var_os("PURE_OFFICE_HF_EVIDENCE_DIR").map(std::path::PathBuf::from) else { return; };
        std::fs::create_dir_all(&directory).unwrap();
        let save_pdf = |name: &str, bytes: Vec<u8>| {
            std::fs::write(directory.join(format!("{name}.pdf")), &bytes).unwrap();
            let parsed = pureoffice_pdf::Pdf::open(bytes).unwrap();
            let bitmap = parsed.render(0, 1.).unwrap();
            image::save_buffer(directory.join(format!("{name}-page-1.png")), &bitmap.rgba, bitmap.width, bitmap.height, image::ColorType::Rgba8).unwrap();
        };
        let imported = pureoffice_core::docx::import(
            include_bytes!("../../crates/core/tests/fixtures/qa3354134-inherited-image-titlepg.docx"), &Default::default(),
        ).unwrap();
        let pages = layout::paginate(&imported.doc, &imported.page, &mut |block, style, width| layout::para_lines(&block.text.text, style, width));
        save_pdf("qa-b1-inherited-image-titlepg-output", pureoffice_core::pdf_portable::render(&build(&imported.doc, &imported.page, &pages, &[]).unwrap()).unwrap());

        let recovery_id = "bf1762a4-041b-484d-ad01-c93a4980496a";
        let recovery_dir = std::env::temp_dir().join(format!("pureoffice-hf-evidence-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&recovery_dir).unwrap();
        std::fs::write(recovery_dir.join(format!("{recovery_id}.recovery")), include_bytes!("../../crates/core/tests/fixtures/qa3354134-format3-empty-raw.recovery")).unwrap();
        let snapshot = pureoffice_core::recovery::read(&recovery_dir, recovery_id).unwrap();
        let recovered = pureoffice_core::recovery::read_writer(&snapshot).unwrap();
        let _ = std::fs::remove_dir_all(recovery_dir);
        let pages = layout::paginate(&recovered.doc, &recovered.page, &mut |block, style, width| layout::para_lines(&block.text.text, style, width));
        save_pdf("qa-d-format3-empty-raw-recovery-output", pureoffice_core::pdf_portable::render(&build(&recovered.doc, &recovered.page, &pages, &[]).unwrap()).unwrap());

        if let Some(path) = std::env::var_os("PURE_OFFICE_HF_SOURCE_PDF") {
            let bytes = std::fs::read(path).unwrap();
            std::fs::write(directory.join("qa-inherited-saved-input.pdf"), &bytes).unwrap();
            let parsed = pureoffice_pdf::Pdf::open(bytes).unwrap();
            let bitmap = parsed.render(0, 1.).unwrap();
            image::save_buffer(directory.join("qa-inherited-saved-input-page-1.png"), &bitmap.rgba, bitmap.width, bitmap.height, image::ColorType::Rgba8).unwrap();
        }
    }

    #[test]
    fn qa_first_section_footnote_continuation_uses_even_header_in_writer_and_pdf() {
        let imported = pureoffice_core::docx::import(include_bytes!("../../crates/core/tests/fixtures/NEW-footnote-first-section.docx"), &Default::default()).unwrap();
        let mut bytes = pureoffice_core::docx::export(&imported.doc, &pureoffice_core::docx::Options { page: Some(&imported.page), ..Default::default() }).bytes;
        for imported in [imported, pureoffice_core::docx::import(&bytes, &Default::default()).unwrap()] {
            let pages = layout::paginate(&imported.doc, &imported.page, &mut |block, style, width| layout::para_lines(&block.text.text, style, width));
            assert!(pages.len() >= 3);
            for (index, expected) in [(1, "OPEN EVEN"), (2, "OPEN ODD")] {
                let page = &pages.pages[index];
                assert_eq!(page.section_id, pages.pages[0].section_id);
                assert!(page.section_id.is_some());
                assert!(page.bands.iter().all(|band| band.placements.is_empty()));
                assert!(!page.section_first, "footnote-only continuation is not a new section first page");
                assert!(!page.notes.is_empty());
                let (header, footer) = super::super::render::header_footer_lines_for_page(&page.setup, index + 1, pages.len(), page.section_first).unwrap();
                assert_eq!(header, vec![format!("{expected} HEADER")]);
                assert_eq!(footer, vec![format!("{expected} FOOTER")]);
            }
            let output = build(&imported.doc, &imported.page, &pages, &[]).unwrap();
            for renderer in [pdf::render, pureoffice_core::pdf_portable::render] {
                let parsed = pureoffice_pdf::Pdf::open(renderer(&output).unwrap()).unwrap();
                for (index, expected, absent) in [(1, "OPEN EVEN", "OPEN ODD"), (2, "OPEN ODD", "OPEN EVEN")] {
                    let text = parsed.text(index);
                    assert!(text.contains(&format!("{expected} HEADER")), "page {}: {text}", index + 1);
                    assert!(text.contains(&format!("{expected} FOOTER")), "page {}: {text}", index + 1);
                    assert!(!text.contains(absent));
                }
            }
            bytes = pureoffice_core::docx::export(&imported.doc, &pureoffice_core::docx::Options { page: Some(&imported.page), ..Default::default() }).bytes;
            let reopened = pureoffice_core::docx::import(&bytes, &Default::default()).unwrap();
            for block in &reopened.doc.blocks {
                if let crate::model::BlockKind::Section { setup, .. } = &block.kind { assert!(setup.even_odd); }
            }
        }
    }

    #[test]
    fn mixed_section_page_sizes_reach_pdf_media_boxes() {
        let mut landscape = crate::page::PageSetup::default();
        landscape.custom_paper_mm = Some((210.01, 297.02));
        landscape.portrait = false;
        let mut global = crate::page::PageSetup::default();
        global.custom_paper_mm = Some((150.12, 220.34));
        let doc = crate::model::Document {
            blocks: vec![
                crate::model::Block::text("Landscape page"),
                crate::model::Block::new(crate::model::BlockKind::Section { setup: Box::new(landscape), raw: String::new(), source_hf_refs: None }, Default::default()),
                crate::model::Block::text("Portrait page"),
            ],
            ..Default::default()
        };
        let pages = layout::paginate(&doc, &global, &mut |block, style, width| layout::para_lines(&block.text.text, style, width));
        let output = build(&doc, &global, &pages, &[]).unwrap();
        assert!(output.pages[0].size.unwrap().0 > output.pages[0].size.unwrap().1);
        assert!(output.pages.last().unwrap().size.unwrap().0 < output.pages.last().unwrap().size.unwrap().1);
        let parsed = pureoffice_pdf::Pdf::open(pureoffice_core::pdf_portable::render(&output).unwrap()).unwrap();
        assert!(parsed.pages[0].0 > parsed.pages[0].1);
        assert!(parsed.pages.last().unwrap().0 < parsed.pages.last().unwrap().1);
        assert_ne!(parsed.pages[0], *parsed.pages.last().unwrap());
    }

    #[test]
    fn continuous_shared_page_pdf_uses_opening_then_later_header() {
        let mut opening_setup = crate::page::PageSetup::default();
        opening_setup.header.text = "Opening section header".into();
        let opening = crate::model::Block::new(
            crate::model::BlockKind::Section { setup: Box::new(opening_setup), raw: String::new(), source_hf_refs: None },
            Default::default(),
        );
        let mut later_setup = crate::page::PageSetup::default();
        later_setup.section_start = crate::model::SectionBreak::Continuous;
        later_setup.header.text = "Later section header".into();
        let mut blocks = vec![crate::model::Block::text("Opening content"), opening];
        blocks.extend((0..100).map(|_| crate::model::Block::text("Later content")));
        let doc = crate::model::Document { blocks, ..Default::default() };
        let pages = layout::paginate(&doc, &later_setup, &mut |block, style, width| layout::para_lines(&block.text.text, style, width));
        assert!(pages.len() >= 2);
        assert_eq!(pages.pages[0].setup.header.text, "Opening section header");
        assert_eq!(pages.pages[1].setup.header.text, "Later section header");

        let output = build(&doc, &later_setup, &pages, &[]).unwrap();
        let parsed = pureoffice_pdf::Pdf::open(pureoffice_core::pdf_portable::render(&output).unwrap()).unwrap();
        assert!(parsed.text(0).contains("Opening section header"));
        assert!(!parsed.text(0).contains("Later section header"));
        assert!(parsed.text(1).contains("Later section header"));
    }

    #[test]
    fn pdf_selects_effective_odd_even_header_footer_for_custom_geometry() {
        let mut opening_setup = crate::page::PageSetup::default();
        opening_setup.header.text = "Opening header".into();
        opening_setup.footer.page_number = false;
        let opening = crate::model::Block::new(
            crate::model::BlockKind::Section { setup: Box::new(opening_setup), raw: String::new(), source_hf_refs: None },
            Default::default(),
        );
        let mut custom_setup = crate::page::PageSetup::default();
        custom_setup.custom_paper_mm = Some((160., 200.));
        custom_setup.portrait = false;
        custom_setup.even_odd = true;
        custom_setup.header.text = "ODD HEADER".into();
        custom_setup.header_even.text = "EVEN HEADER".into();
        custom_setup.footer = crate::page::HeaderFooter { text: "ODD FOOTER".into(), page_number: true, align: "center".into(), ..Default::default() };
        custom_setup.footer_even = crate::page::HeaderFooter { text: "EVEN FOOTER".into(), page_number: true, align: "center".into(), ..Default::default() };
        let custom = crate::model::Block::new(
            crate::model::BlockKind::Section { setup: Box::new(custom_setup), raw: String::new(), source_hf_refs: None },
            Default::default(),
        );
        let mut blocks = vec![crate::model::Block::text("Opening body"), opening];
        blocks.extend((0..50).map(|_| crate::model::Block::text("Custom section body")));
        blocks.push(custom);
        blocks.push(crate::model::Block::text("Global body"));
        let doc = crate::model::Document { blocks, ..Default::default() };
        let global = crate::page::PageSetup::default();
        let pages = layout::paginate(&doc, &global, &mut |block, style, width| layout::para_lines(&block.text.text, style, width));
        assert!(pages.len() >= 3);
        assert_eq!(pages.pages[1].setup.custom_paper_mm, Some((160., 200.)));
        assert!(!pages.pages[1].setup.portrait);

        let output = build(&doc, &global, &pages, &[]).unwrap();
        let parsed = pureoffice_pdf::Pdf::open(pureoffice_core::pdf_portable::render(&output).unwrap()).unwrap();
        assert_eq!(parsed.pages.len(), pages.len());
        let even = parsed.text(1);
        let odd = parsed.text(2);
        assert!(even.contains("EVEN HEADER") && even.contains("EVEN FOOTER"), "{even}");
        assert!(!even.contains("ODD HEADER") && !even.contains("ODD FOOTER"), "{even}");
        assert!(odd.contains("ODD HEADER") && odd.contains("ODD FOOTER"), "{odd}");
        assert!(!odd.contains("EVEN HEADER") && !odd.contains("EVEN FOOTER"), "{odd}");
        let (width, height) = pages.pages[1].setup.size_px();
        assert!((parsed.pages[1].0 - width * 0.75).abs() < 0.1);
        assert!((parsed.pages[1].1 - height * 0.75).abs() < 0.1);
    }

    #[test]
    fn times_bold_italic_highlight_superscript_advances_after_x_in_both_exporters() {
        use super::*;let marks=Marks {size:Some(14.),font:Some("Times New Roman".into()),bold:true,italic:true,underline:true,bg_color:Some(crate::model::ColorName("light-yellow".into())),..Default::default()};let mut text=RichText::default();text.push("Serif Style X",marks.clone());text.push("2",Marks {vert:Some(crate::model::Vert::Superscript),..marks});let spec=super::super::render::spec_for(&layout::run_style(&BlockKind::Text,0),1.);
        for scale in [0.75,1.,2.] {for align in [PdfAlign::Left,PdfAlign::Center,PdfAlign::Right] {let mut page=PagePaint::default();paint_rich(&mut page,&text,&spec,(40.,30.,300.),align,30.);let doc=PdfDoc {w:800.,h:250.,scale,pages:vec![page]};for (backend,render) in [pdf::render,pureoffice_core::pdf_portable::render].into_iter().enumerate() {let q=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();let chars=q.chars(0);let x=chars.iter().find(|c|c.text=="X").unwrap();let two=chars.iter().find(|c|c.text=="2").unwrap();assert!(two.x>x.x+x.w-0.05,"backend {backend} scale {scale}: X={}..{} 2={}",x.x,x.x+x.w,two.x);assert!(two.y<x.y,"backend {backend}");assert!((two.h-x.h).abs()<0.1);let bmp=q.render(0,2.).unwrap();let black=|p:&[u8]|p[0]<80&&p[1]<80&&p[2]<80;let ink=|c:&pureoffice_pdf::Char| {let (l,r)=((c.x*2.).floor() as usize,((c.x+c.w)*2.).ceil() as usize);let (t,b)=((c.y*2.).floor() as usize,((c.y+c.h)*2.).ceil() as usize);(t..b.min(bmp.height as usize)).flat_map(|row|(l..r.min(bmp.width as usize)).map(move|col|(row*bmp.width as usize+col)*4)).filter(|i|black(&bmp.rgba[*i..*i+4])).count()};assert!(ink(x)>5&&ink(two)>5);}}}
    }

    #[test]
    fn light_yellow_highlight_in_body_table_and_textbox_reaches_both_rasters() {
        use super::*;let mut source=RichText::default();source.push("LARGE ",Marks {size:Some(40.),..Default::default()});source.push("SMALL",Marks {size:Some(14.),font:Some("Times New Roman".into()),bg_color:Some(crate::model::ColorName("light-yellow".into())),bold:true,italic:true,underline:true,..Default::default()});let mut script=RichText::default();script.push("UP",Marks {size:Some(14.),bg_color:Some(crate::model::ColorName("light-yellow".into())),vert:Some(crate::model::Vert::Superscript),..Default::default()});let body=Block::new(BlockKind::Text,source);let mut table=pureoffice_core::legacy::table_block(vec![vec!["CELL".into()]]);if let BlockKind::Table(t)=&mut table.kind {t.rows[0][0].blocks[0].text=script.clone();}let textbox=Block::new(BlockKind::TextBox(Default::default()),script);let doc=Document {blocks:vec![body,table,textbox],..Default::default()};let mut setup=crate::page::PageSetup::default();setup.footer.page_number=false;let pages=layout::paginate(&doc,&setup,&mut |b,s,w|layout::rich_lines(&b.text,s,w,&mut |text,_,size|(text.len() as f32*size*0.55,size*0.9,size*0.3)));let output=build(&doc,&setup,&pages,&[]).unwrap();let expected=rgba(theme::bg_color("light-yellow").unwrap());let marked:Vec<_>=output.pages.iter().flat_map(|p|&p.items).flat_map(item_spans).filter(|s|s.bg.is_some()).collect();assert_eq!(marked.len(),3);assert!(marked.iter().all(|s|s.bg==Some(expected)));
        for (backend,renderer) in [pdf::render,pureoffice_core::pdf_portable::render].into_iter().enumerate() {let q=pureoffice_pdf::Pdf::open(renderer(&output).unwrap()).unwrap();let bm=q.render(0,2.).unwrap();let chars=q.chars(0);let start=chars.iter().position(|c|c.text=="S").unwrap();let left=(chars[start].x*2.).floor() as usize;let right=((chars[start+4].x+chars[start+4].w)*2.).ceil() as usize;let yellow=|p:&[u8]|p[0]>200&&p[1]>180&&p[2]<p[1].saturating_sub(15);let rows:Vec<_>=(0..bm.height as usize).filter(|y|bm.rgba[(y*bm.width as usize+left)*4..(y*bm.width as usize+right)*4].as_chunks::<4>().0.iter().any(|p|yellow(p))).collect();assert!(!rows.is_empty(),"backend {backend}");assert!(rows.len()<60,"backend {backend} small highlight height {}",rows.len());assert!(bm.rgba.as_chunks::<4>().0.iter().filter(|p|yellow(*p)).count()>100);}
    }

    #[test]
    fn dialog_enter_sequence_has_separate_line_boxes_and_pdf_glyphs() {
        use super::*;use crate::editor::core::{Core,Selection,Pos};use crate::writer::dialogs::FontStyleResult;
        let mut c=Core::new(Document::default());c.sel=Selection::caret(Pos::new(c.doc.blocks[0].id,0));c.insert_text("WRITER-RED-544");c.select_all();super::super::docview::apply_font_style_to_core(&mut c,&FontStyleResult {size_pt:Some(40.),color:Some("#FF0000".into()),..Default::default()});let id=c.sel.head.block;c.sel=Selection::caret(Pos::new(id,c.len_of(id)));c.enter();c.insert_text("Serif Style X2");assert_eq!(c.doc.blocks[1].text.marks_at(1).size,Some(40.));
        let mut setup=crate::page::PageSetup::default();setup.footer.page_number=false;let pages=layout::paginate(&c.doc,&setup,&mut |b,s,w|layout::rich_lines(&b.text,s,w,&mut |text,m,size| {let mut t=RichText::default();t.push(text,m.clone());let spec=super::super::render::spec_for(&layout::RunStyle {size,..*s},1.);(pdf::text_width(&spans_for(&t,&spec)),size*0.95,size*0.3)}));let p:Vec<_>=pages.pages[0].bands.iter().flat_map(|b|&b.placements).collect();assert!(p[1].y>=p[0].y+p[0].height());
        for renderer in [pdf::render,pureoffice_core::pdf_portable::render] {let q=pureoffice_pdf::Pdf::open(renderer(&build(&c.doc,&setup,&pages,&[]).unwrap()).unwrap()).unwrap();assert!(q.text(0).contains("WRITER-RED-544")&&q.text(0).contains("Serif Style X2"));let chars=q.chars(0);let first_bottom=chars.iter().take(14).map(|c|c.y+c.h).fold(0.,f32::max);let next=chars.iter().skip(14).find(|c|c.text=="S").unwrap();assert!(next.y>first_bottom,"{} <= {first_bottom}",next.y);assert!(!q.render(0,1.).unwrap().rgba.is_empty());}
    }

    #[test]
    fn font_dialog_unsaved_marks_reach_pdf_text_and_both_rasters() {
        use super::*;
        use crate::editor::core::Core;
        use crate::writer::dialogs::FontStyleResult;
        let mut core=Core::new(Document::default());core.sel=crate::editor::core::Selection::caret(crate::editor::core::Pos::new(core.doc.blocks[0].id,0));core.insert_text("WRITER-RED-544");core.select_all();
        super::super::docview::apply_font_style_to_core(&mut core,&FontStyleResult {size_pt:Some(40.),font:Some("Arial".into()),color:Some("#FF0000".into()),..Default::default()});
        let before=core.doc.clone();let mut setup=crate::page::PageSetup::default();setup.footer.page_number=false;
        let pages=layout::paginate(&core.doc,&setup,&mut |b,s,w|layout::para_lines(&b.text.text,s,w));let painted=build(&core.doc,&setup,&pages,&[]).unwrap();
        let span=painted.pages[0].items.iter().find_map(|i|if let Item::Text {spans,..}=i {spans.iter().find(|s|s.text=="WRITER-RED-544")} else {None}).unwrap();assert_eq!(span.color,palette::hex(0xFF0000));assert_eq!(span.size,40.*crate::page::PX_PER_PT);assert_eq!(span.font,"Arial");assert_eq!(core.doc,before);
        for renderer in [pdf::render,pureoffice_core::pdf_portable::render] {let p=pureoffice_pdf::Pdf::open(renderer(&painted).unwrap()).unwrap();assert_eq!(p.text(0).trim(),"WRITER-RED-544");let bm=p.render(0,2.).unwrap();let red=bm.rgba.as_chunks::<4>().0.iter().filter(|p|p[..3]==[255,0,0]).count();assert!(red>1000,"red pixels {red}");let red_rows=(0..bm.height as usize).filter(|y|bm.rgba[y*bm.width as usize*4..(y+1)*bm.width as usize*4].as_chunks::<4>().0.iter().any(|p|p[..3]==[255,0,0])).count();assert!(red_rows>45,"40pt glyph height {red_rows}");}
    }

    #[test]
    fn dialog_effects_palette_highlight_scripts_and_empty_invalid_fields() {
        use super::*;use crate::editor::core::Core;use crate::writer::dialogs::FontStyleResult;
        let mut core=Core::new(Document::default());core.sel=crate::editor::core::Selection::caret(crate::editor::core::Pos::new(core.doc.blocks[0].id,0));core.insert_text("STYLE");core.select_all();let fs=FontStyleResult {font:Some("Courier New".into()),size_pt:Some(24.),color:Some("#008000".into()),bold:Some(true),italic:Some(true),underline:Some(true),strike:Some(true),superscript:Some(true),..Default::default()};super::super::docview::apply_font_style_to_core(&mut core,&fs);
        core.apply_marks(|m|m.bg_color=Some(crate::model::ColorName("yellow".into())));let b=core.doc.blocks.iter().find(|b|b.text.text=="STYLE").unwrap();let spec=super::super::render::spec_for(&layout::run_style(&BlockKind::Text,0),1.);let spans=spans_for(&b.text,&spec);let s=&spans[0];assert_eq!(s.font,"Courier New");assert_eq!(s.size,32.);assert!(s.bold&&s.italic&&s.underline&&s.strike&&s.bg.is_some());
        let mut rich=RichText::default();rich.push("BASE",Marks::default());rich.push("UP",Marks {vert:Some(crate::model::Vert::Superscript),..Default::default()});rich.push("DOWN",Marks {vert:Some(crate::model::Vert::Subscript),..Default::default()});let mut page=PagePaint::default();paint_rich(&mut page,&rich,&spec,(20.,60.,300.),PdfAlign::Center,40.);let ys:Vec<_>=page.items.iter().flat_map(|i|match i {Item::TextRow {y,groups,..}=>groups.iter().map(|(_,dy)|y+dy).collect::<Vec<_>>(),_=>vec![]}).collect();assert_eq!(ys,vec![60.,60.+layout::vert_offset(Some(crate::model::Vert::Superscript),spec.size),60.+layout::vert_offset(Some(crate::model::Vert::Subscript),spec.size)]);paint_rich(&mut page,&b.text,&spec,(20.,120.,300.),PdfAlign::Left,40.);
        for renderer in [pdf::render,pureoffice_core::pdf_portable::render] {let p=pureoffice_pdf::Pdf::open(renderer(&PdfDoc {w:400.,h:220.,scale:1.,pages:vec![page.clone()]}).unwrap()).unwrap();let t=p.text(0);for text in ["BASE","UP","DOWN","STYLE"] {assert!(t.contains(text),"{t}");}let chars=p.chars(0);let y=|s:&str|chars.iter().find(|c|c.text==s).unwrap().y;assert!(y("U")<y("B")&&y("D")>y("B"));assert!(!p.render(0,1.).unwrap().rgba.is_empty());}
        let prior=b.text.clone();super::super::docview::apply_font_style_to_core(&mut core,&FontStyleResult {color:Some("not a color".into()),..Default::default()});assert_eq!(core.doc.blocks.iter().find(|b|b.text.text=="STYLE").unwrap().text,prior);assert!(spans_for(&RichText::default(),&spec).is_empty());let palette=spans_for(&{let mut t=RichText::default();t.push("palette",Marks {text_color:Some(crate::model::ColorName("red".into())),..Default::default()});t},&spec);assert_ne!(palette[0].color,rgba(spec.color));
    }

    #[test]
    fn table_and_textbox_pdf_keep_inline_formatting() {
        use super::*;
        let marks=Marks {size:Some(20.),font:Some("Arial".into()),color_hex:Some(0xFF0000),bold:true,italic:true,underline:true,strike:true,..Default::default()};
        let rich=|text:&str| {let mut r=RichText::default();r.push(text,marks.clone());r};let mut table=pureoffice_core::legacy::table_block(vec![vec!["CELL".into()]]);if let BlockKind::Table(t)=&mut table.kind {t.rows[0][0].blocks[0].text=rich("CELL");}let textbox=Block::new(BlockKind::TextBox(Default::default()),rich("BOX"));
        let doc=Document {blocks:vec![table,textbox],..Default::default()};let setup=crate::page::PageSetup::default();let pages=layout::paginate(&doc,&setup,&mut |b,s,w|layout::para_lines(&b.text.text,s,w));let painted=build(&doc,&setup,&pages,&[]).unwrap();
        for token in ["CELL","BOX"] {let s=painted.pages.iter().flat_map(|p|p.items.iter()).find_map(|i|if let Item::Text {spans,..}=i {spans.iter().find(|s|s.text==token)} else {None}).unwrap();assert_eq!(s.size,20.*crate::page::PX_PER_PT);assert_eq!(s.font,"Arial");assert_eq!(s.color,palette::hex(0xFF0000));assert!(s.bold&&s.italic&&s.underline&&s.strike);}
        for renderer in [pdf::render,pureoffice_core::pdf_portable::render] {let p=pureoffice_pdf::Pdf::open(renderer(&painted).unwrap()).unwrap();assert!(p.text(0).contains("CELL")&&p.text(0).contains("BOX"));let bm=p.render(0,1.).unwrap();assert!(bm.rgba.as_chunks::<4>().0.iter().filter(|p|p[..3]==[255,0,0]).count()>100);}
    }

    #[test]
    fn writer_pdf_preserves_tracked_review_styles_in_body_and_cells() {
        use super::*;
        use crate::model::{TrackKind, TrackSettings, Tracked};
        let ins = Tracked { kind: TrackKind::Ins, id: "1".into(), author: "Reviewer".into(), date: "2026-01-02T03:04:05Z".into() };
        let del = Tracked { kind: TrackKind::Del, id: "2".into(), author: "Reviewer".into(), date: "2026-01-02T03:04:06Z".into() };
        let reviewed = |prefix: &str| {
            let mut text = RichText::default();
            text.push(&format!("{prefix}-I1"), Marks { color_hex: Some(0xFF00FF), tracked: Some(ins.clone()), ..Default::default() });
            text.push(&format!("{prefix}-I2"), Marks { bold: true, tracked: Some(ins.clone()), ..Default::default() });
            text.push(&format!("{prefix}-D1"), Marks { color_hex: Some(0x00FFFF), underline: true, tracked: Some(del.clone()), ..Default::default() });
            text.push(&format!("{prefix}-D2"), Marks { italic: true, tracked: Some(del.clone()), ..Default::default() });
            text.push(&format!("{prefix}-N"), Marks { color_hex: Some(0x13804A), underline: true, strike: true, ..Default::default() });
            text
        };
        let body = Block::new(BlockKind::Text, reviewed("BODY"));
        let mut table = pureoffice_core::legacy::table_block(vec![vec!["CELL".into()]]);
        if let BlockKind::Table(t) = &mut table.kind { t.rows[0][0].blocks[0].text = reviewed("CELL"); }
        let doc = Document { blocks: vec![body, table], tracking: TrackSettings { enabled: true, author: "Reviewer".into() }, ..Default::default() };
        let source = doc.clone();
        let mut setup = crate::page::PageSetup::default(); setup.footer.page_number = false;
        let pages = layout::paginate(&doc, &setup, &mut |b, s, w| layout::para_lines(&b.text.text, s, w));
        let output = build(&doc, &setup, &pages, &[]).unwrap();
        let mut without_insert_lines = output.clone(); let mut without_delete_lines = output.clone();
        for page in &mut without_insert_lines.pages { for suffix in ["-I1", "-I2"] { suppress_decoration_in(&mut page.items, suffix, true, false); } }
        for page in &mut without_delete_lines.pages { for suffix in ["-D1", "-D2"] { suppress_decoration_in(&mut page.items, suffix, false, true); } }
        assert_eq!(doc, source);
        let spans: Vec<_> = output.pages.iter().flat_map(|p| &p.items).flat_map(item_spans).collect();
        let blue = rgba(theme::c(theme::craft::B500));
        let red = rgba(theme::c(theme::craft::R500));
        for label in ["BODY-I1", "BODY-I2", "CELL-I1", "CELL-I2"] {
            let s = spans.iter().find(|s| s.text == label).unwrap();
            assert_eq!(s.color, blue, "{label}"); assert!(s.underline, "{label}"); assert!(!s.strike, "{label}");
        }
        for label in ["BODY-D1", "BODY-D2", "CELL-D1", "CELL-D2"] {
            let s = spans.iter().find(|s| s.text == label).unwrap();
            assert_eq!(s.color, red, "{label}"); assert!(s.strike, "{label}");
        }
        for label in ["BODY-N", "CELL-N"] {
            let s = spans.iter().find(|s| s.text == label).unwrap();
            assert_eq!(s.color, palette::hex(0x13804A), "{label}"); assert!(s.underline && s.strike, "{label}");
        }
        assert!(spans.iter().find(|s| s.text == "BODY-I2").unwrap().bold);
        assert!(spans.iter().find(|s| s.text == "BODY-D2").unwrap().italic);
        for (backend, renderer) in [pdf::render, pureoffice_core::pdf_portable::render].into_iter().enumerate() {
            let rendered = pureoffice_pdf::Pdf::open(renderer(&output).unwrap()).unwrap();
            let no_insert_lines = pureoffice_pdf::Pdf::open(renderer(&without_insert_lines).unwrap()).unwrap();
            let no_delete_lines = pureoffice_pdf::Pdf::open(renderer(&without_delete_lines).unwrap()).unwrap();
            let content = (0..rendered.len()).map(|i| rendered.text(i)).collect::<Vec<_>>().join("\n");
            for label in ["BODY-I1", "BODY-I2", "BODY-D1", "BODY-D2", "BODY-N", "CELL-I1", "CELL-I2", "CELL-D1", "CELL-D2", "CELL-N"] {
                assert!(content.contains(label), "backend {backend} dropped {label}: {content}");
            }
            let mut blue_pixels = 0; let mut red_pixels = 0; let mut underline_diff = 0; let mut strike_diff = 0;
            for i in 0..rendered.len() {
                let bitmap = rendered.render(i, 2.).unwrap();
                underline_diff += differing_pixels(&bitmap.rgba, &no_insert_lines.render(i, 2.).unwrap().rgba);
                strike_diff += differing_pixels(&bitmap.rgba, &no_delete_lines.render(i, 2.).unwrap().rgba);
                for p in bitmap.rgba.as_chunks::<4>().0 {
                    blue_pixels += (p[0].abs_diff(blue.r) < 12 && p[1].abs_diff(blue.g) < 12 && p[2].abs_diff(blue.b) < 12) as usize;
                    red_pixels += (p[0].abs_diff(red.r) < 12 && p[1].abs_diff(red.g) < 12 && p[2].abs_diff(red.b) < 12) as usize;
                }
            }
            assert!(blue_pixels > 4, "backend {backend} has no insertion review ink");
            assert!(red_pixels > 4, "backend {backend} has no deletion review ink");
            assert!(underline_diff > 0, "backend {backend} draws no insertion underline");
            assert!(strike_diff > 0, "backend {backend} draws no deletion strike");
        }
    }

    /// Numbers of two and three digits, and roman ones, stay on the line of their item and off its text.
    #[test]
    fn wide_list_numbers_print_on_one_line() {
        let item = |seq, text: &str| Block::new(BlockKind::Ordered { seq }, RichText::plain(text));
        let deep = item(None, "A").with_children(vec![item(None, "B").with_children((0..8).map(|_| item(None, "Z")).collect())]);
        let blocks: Vec<Block> = [9, 14, 98, 107, 9999].into_iter().flat_map(|n| [item(Some(n), "Z"), item(None, "Z"), Block::text("Y")]).chain([deep]).collect();
        let doc = Document { blocks, ..Default::default() };
        let mut setup = crate::page::PageSetup::default();
        setup.footer.page_number = false;
        let pages = layout::paginate(&doc, &setup, &mut |b, s, w| layout::para_lines(&b.text.text, s, w));
        let painted = build(&doc, &setup, &pages, &[]).unwrap();
        for bytes in [pdf::render(&painted).unwrap(), pureoffice_core::pdf_portable::render(&painted).unwrap()] {
            let pdf = pureoffice_pdf::Pdf::open(bytes).unwrap();
            let chars: Vec<_> = pdf.chars(0).into_iter().filter(|c| !c.text.trim().is_empty()).collect();
            let mut shown = vec![];
            for (i, z) in chars.iter().enumerate().filter(|(_, c)| c.text == "Z") {
                let from = chars[..i].iter().rposition(|c| c.text.chars().all(char::is_uppercase)).map_or(0, |i| i + 1);
                let marker = &chars[from..i];
                assert!(marker.iter().all(|c| (c.y + c.h - z.y - z.h).abs() < 8.), "{:?}", marker.iter().map(|c| (&c.text, c.y)).collect::<Vec<_>>());
                let end = marker.last().map(|c| c.x + c.w).unwrap();
                assert!(end < z.x, "{end} runs into the text at {}", z.x);
                shown.push(marker.iter().map(|c| c.text.as_str()).collect::<String>());
            }
            assert_eq!(shown, ["9.", "10.", "14.", "15.", "98.", "99.", "107.", "108.", "9999.", "10000.", "i.", "ii.", "iii.", "iv.", "v.", "vi.", "vii.", "viii."]);
        }
    }

    /// The lines of an item that runs on to the next page stand below each other there too.
    #[test]
    fn an_item_keeps_its_indent_on_the_next_page() {
        for kind in [BlockKind::Bullet, BlockKind::Todo { done: false }, BlockKind::Ordered { seq: Some(120) }] {
            let doc = Document { blocks: vec![Block::text("Y"), Block::new(BlockKind::Bullet, RichText::plain("Y")).with_children(vec![Block::new(kind.clone(), RichText::plain("Z".repeat(6000)))])], ..Default::default() };
            let setup = crate::page::PageSetup::default();
            let pages = layout::paginate(&doc, &setup, &mut |b, s, w| layout::para_lines(&b.text.text, s, w));
            let painted = build(&doc, &setup, &pages, &[]).unwrap();
            let lines = |page: &PagePaint| page.items.iter().filter_map(|i| match i { Item::Text { x, w, spans, .. } if spans[0].text.starts_with('Z') => Some((*x, *w)), _ => None }).collect::<Vec<_>>();
            let first = lines(&painted.pages[0])[0];
            assert!(painted.pages.len() > 1 && painted.pages.iter().all(|p| { let l = lines(p); !l.is_empty() && l.iter().all(|l| *l == first) }), "{kind:?}");
            // One level in, where the 120th is "dp.".
            assert_eq!(first.0, setup.margins.left + 18. + if matches!(kind, BlockKind::Ordered { .. }) { 27. } else { 18. });
        }
    }

    /// Lists in a table cell have their markers, room for them and what is nested in them.
    #[test]
    fn lists_in_a_cell_print_their_markers() {
        let item = |text: &str| Block::new(BlockKind::Ordered { seq: None }, RichText::plain(text));
        let mut list: Vec<Block> = (0..10).map(|i| item(&format!("Z{i}"))).collect();
        list[1].children = vec![item("ZA"), Block::new(BlockKind::Bullet, RichText::plain("ZB"))];
        list.push(Block::text("ZT"));
        let mut table = pureoffice_core::legacy::table_block(vec![vec!["".into(), "ZN".into()]]);
        let BlockKind::Table(t) = &mut table.kind else { unreachable!() };
        t.rows[0][0].blocks = list;
        let doc = Document { blocks: vec![table], ..Default::default() };
        let mut setup = crate::page::PageSetup::default();
        setup.footer.page_number = false;
        let pages = layout::paginate(&doc, &setup, &mut |b, s, w| layout::para_lines(&b.text.text, s, w));
        assert_eq!(pages.table_rows[&doc.blocks[0].id], [4. + 13. * layout::BODY_LINE + 12. * layout::CELL_RICH_GAP]);
        let painted = build(&doc, &setup, &pages, &[]).unwrap();
        let texts: Vec<(f32, f32, &str)> = painted.pages[0].items.iter().filter_map(|i| match i { Item::Text { x, y, spans, .. } => Some((*x - setup.margins.left - 6., *y, spans[0].text.as_str())), _ => None }).collect();
        let shown: Vec<(&str, f32, f32)> = texts.windows(2).filter(|w| w[1].2.starts_with('Z') && !w[0].2.starts_with('Z')).map(|w| { assert_eq!(w[0].1, w[1].1); (w[0].2, w[0].0, w[1].0) }).collect();
        assert_eq!(shown[..5], [("1.", 0., 27.), ("2.", 0., 27.), ("a.", 27., 45.), ("•", 27., 45.), ("3.", 0., 27.)]);
        assert_eq!((shown.len(), shown[11]), (12, ("10.", 0., 27.)));
        assert!(texts.iter().any(|t| (t.0, t.2) == (0., "ZT")));
        // The same table without lines has them nowhere.
        let lines = |doc: &Document| build(doc, &setup, &pages, &[]).unwrap().pages[0].items.iter().filter(|i| matches!(i, Item::Rect { stroke: Some(_), .. })).count();
        let mut plain = doc.clone();
        plain.blocks[0].ext_mut(|e| e.table = Some(crate::model::TableLook { style: pureoffice_core::table_style::PLAIN.into(), ..Default::default() }));
        assert_eq!((lines(&doc), lines(&plain)), (3, 0));
    }

    /// A table in a cell takes its room there and is printed in it, with what is around it.
    #[test]
    fn a_table_in_a_cell_is_printed_in_it() {
        let table = |cells: Vec<Vec<Block>>| {
            let mut b = pureoffice_core::legacy::table_block(vec![vec!["".into(); cells.len()]; 2]);
            let BlockKind::Table(t) = &mut b.kind else { unreachable!() };
            for (c, blocks) in t.rows[0].iter_mut().zip(cells) { c.blocks = blocks; }
            b
        };
        let inmost = table(vec![vec![Block::text("Zinmost")]]);
        let inner = table(vec![vec![Block::text("Za")], vec![Block::text("Zb"), inmost]]);
        let item = Block::new(BlockKind::Ordered { seq: None }, RichText::plain("Zitem"));
        let outer = table(vec![vec![Block::text("Zleft")], vec![Block::text("Zbefore"), inner, item, Block::text("Zafter")]]);
        let ids = { let t = |b: &Block| if let BlockKind::Table(t) = &b.kind { t.rows[0][1 % t.rows[0].len()].blocks.clone() } else { unreachable!() }; let inner = t(&outer)[1].clone(); [outer.id, inner.id, t(&inner)[1].id] };
        let doc = Document { blocks: vec![outer], ..Default::default() };
        let mut setup = crate::page::PageSetup::default();
        setup.footer.page_number = false;
        let pages = layout::paginate(&doc, &setup, &mut |b, s, w| layout::para_lines(&b.text.text, s, w));
        let (line, gap) = (layout::BODY_LINE, layout::CELL_RICH_GAP);
        let heights = ids.map(|id| pages.table_rows[&id].clone());
        let (inmost_h, inner_h) = (26f32.max(4. + line) + 26., 4. + line + gap + 26f32.max(4. + line) + 26. + 4. + 26.);
        assert_eq!(heights[2].iter().sum::<f32>(), inmost_h);
        assert_eq!(heights[1].iter().sum::<f32>(), inner_h);
        assert_eq!(heights[0], [4. + 3. * line + inner_h + 4. + 3. * gap, 26.]);
        let painted = build(&doc, &setup, &pages, &[]).unwrap();
        let items = &painted.pages[0].items;
        let at = |text: &str| { let mut all = items.iter().filter_map(|i| match i { Item::Text { x, y, spans, .. } if spans.first().is_some_and(|s| s.text == text) => Some((*x, *y)), _ => None }); let at = all.next().unwrap_or_else(|| panic!("{text}")); assert!(all.next().is_none(), "{text}"); at };
        let (left, top, w) = (setup.margins.left, setup.margins.top, setup.content_w());
        // Half the page, then half of what is left there, each time past the cell's edge.
        let x = [left + 6., left + w / 2. + 6., left + w / 2. + 12., left + w / 2. + 6. + (w / 2. - 12.) / 2. + 6., left + w / 2. + 6. + (w / 2. - 12.) / 2. + 12.];
        for (text, x) in [("Zleft", x[0]), ("Zbefore", x[1]), ("Za", x[2]), ("Zb", x[3]), ("Zinmost", x[4]), ("Zitem", x[1] + 18.), ("Zafter", x[1])] { assert!((at(text).0 - x).abs() < 0.01, "{text} {} {x}", at(text).0); }
        assert_eq!(at("Zleft").1, at("Zbefore").1);
        assert!((at("Zitem").1 - at("Zbefore").1 - line - gap - inner_h - 4. - gap).abs() < 0.01);
        // Every box is inside the one around it.
        let boxes: Vec<_> = items.iter().filter_map(|i| match i { Item::Rect { x, y, w, h, stroke: Some(_), .. } => Some((*x, *y, x + w, y + h)), _ => None }).collect();
        assert_eq!(boxes.len(), 3 + 4 + 4 + 2);
        assert!(boxes.iter().all(|b| b.0 >= left - 0.01 && b.1 >= top - 0.01 && b.2 <= left + w + 0.01 && b.3 <= boxes[0].3 + 0.01), "{boxes:?}");
    }

    /// A 引用 has its bar and a 高亮块 its field, edge and icon, on every page they are on, and no
    /// line of their own; the text in them is clear of the bar, the icon and the edges.
    #[test]
    fn quotes_and_callouts_are_printed_with_their_bar_and_field() {
        let texts = |tag: &str, n: usize| (0..n).map(|i| Block::text(&format!("{tag}{i};"))).collect::<Vec<_>>();
        let quote = |tag: &str, n| Block::new(BlockKind::Quote, RichText::default()).with_children(texts(tag, n));
        let callout = |tag: &str, n| Block::new(BlockKind::Callout { emoji: "Zicon".into(), bg: Some(crate::model::ColorName("light-blue".into())), border: None, text_color: Some(crate::model::ColorName("red".into())) }, RichText::default()).with_children(texts(tag, n));
        let mut nested = callout("Zc", 60);
        nested.children.insert(1, quote("Zq", 2));
        let mut table = pureoffice_core::legacy::table_block(vec![vec!["".into(), "".into()]]);
        let BlockKind::Table(t) = &mut table.kind else { unreachable!() };
        t.rows[0][1].blocks = vec![callout("Zt", 1), Block::text("Zunder")];
        let doc = Document { blocks: vec![Block::text("Zfirst"), quote("Zo", 1), Block::text("Zbetween"), nested, table], ..Default::default() };
        let setup = crate::page::PageSetup::default();
        let pages = layout::paginate(&doc, &setup, &mut |b, s, w| layout::para_lines(&b.text.text, s, w));
        let painted = build(&doc, &setup, &pages, &[]).unwrap();
        type Rect = (f32, f32, f32, f32);
        let (bar, field) = (rgba(Theme::quote_bar()), rgba(super::super::render::callout_colors(Some(&crate::model::ColorName("light-blue".into())), None).0));
        let filled = |page: usize, color: pureoffice_core::palette::Rgba| painted.pages[page].items.iter().filter_map(|i| match i { Item::Rect { x, y, w, h, fill: Some(f), .. } if *f == color => Some((*x, *y, *w, *h)), _ => None }).collect::<Vec<Rect>>();
        let text = |page: usize, text: &str| painted.pages[page].items.iter().find_map(|i| match i { Item::Text { x, y, spans, .. } if spans.first().is_some_and(|s| s.text.starts_with(text)) => Some((*x, *y, spans[0].color)), _ => None });
        let (left, w) = (setup.margins.left, setup.content_w());
        assert_eq!(painted.pages.len(), 3);

        // The first 引用: one paragraph below the other, with a bar at its side.
        let ys = ["Zfirst", "Zo0;", "Zbetween"].map(|t| text(0, t).unwrap().1);
        let bars = filled(0, bar);
        assert_eq!((bars.len(), bars[0].0, bars[0].2), (2, left, layout::QUOTE_BAR));
        assert!(bars[0].1 <= ys[1] && bars[0].1 > ys[0] + 10. && bars[0].1 + bars[0].3 < ys[2] && ys[2] - ys[0] < 80., "{ys:?} {bars:?}");
        assert_eq!(text(0, "Zo0;").unwrap().0, left + 18.);
        // The 高亮块 goes over the page's end, with one icon, and the 引用 in it further in.
        let fields = [0, 1, 2].map(|i| filled(i, field));
        assert_eq!(fields.each_ref().map(Vec::len), [1, 1, 2]);
        assert_eq!((fields[0][0].0, fields[0][0].2, fields[1][0].0, fields[1][0].2), (left, w, left, w));
        assert_eq!([0, 1].map(|i| text(i, "Zicon").is_some()), [true, false]);
        let (first, icon) = (text(0, "Zc0;").unwrap(), text(0, "Zicon").unwrap());
        assert_eq!((first.0, icon.0, icon.1), (left + 36., left + layout::ICON.0, first.1));
        assert_ne!(first.2, text(0, "Zfirst").unwrap().2, "in the colour of the 高亮块");
        assert_eq!((bars[1].0, text(0, "Zq0;").unwrap().0), (left + 36., left + 54.));
        for (page, f) in [0, 1, 2].map(|i| (i, fields[i][0])) {
            for i in 0..60 { if let Some((x, y, _)) = text(page, &format!("Zc{i};")) { assert!(x > f.0 && y >= f.1 && y + layout::BODY_LINE <= f.1 + f.3 + 0.01, "{i} on {page}: {y} in {f:?}"); } }
        }
        // In a cell, clear of what follows.
        let (f, inner, under) = (fields[2][1], text(2, "Zt0;").unwrap(), text(2, "Zunder").unwrap());
        assert!(f.0 >= left + w / 2. && f.0 + f.2 <= left + w && inner.1 >= f.1 + 7.9 && inner.1 + layout::BODY_LINE <= f.1 + f.3 && f.1 + f.3 <= under.1, "{f:?} {inner:?} {under:?}");
    }

    /// A table longer than a page goes on on the next ones: every row once, the
    /// heading row on each, a row taller than a page line by line, a merged cell
    /// where its text is, and a footnote on the page that refers to it.
    #[test]
    fn a_long_table_is_printed_on_several_pages() {
        let mut table = pureoffice_core::legacy::table_block((0..120).map(|r| vec![if r == 0 { "Zhead".into() } else { format!("Z{r};") }, "x".into()]).collect());
        let id = table.id;
        let BlockKind::Table(t) = &mut table.kind else { unreachable!() };
        t.header_rows = 1;
        t.rows[60][1].blocks = (0..70).map(|i| Block::text(&format!("Zline{i};"))).collect();
        (t.rows[30][1].rowspan, t.rows[30][1].blocks) = (3, vec![Block::text("Zmerged")]);
        for row in &mut t.rows[31..33] { row[1] = crate::model::TableCell::covered(); }
        t.rows[100][0].blocks[0].text.push("\u{fffc}", Marks { inline: Some(crate::docxml::to_inline(crate::model::InlineKind::Note(crate::model::NoteBody { end: false, body: RichText::plain("Znote") }))), ..Default::default() });
        let doc = Document { blocks: vec![Block::text("Zbefore"), table, Block::text("Zafter")], ..Default::default() };
        let mut setup = crate::page::PageSetup::default();
        setup.footer.page_number = false;
        let pages = layout::paginate(&doc, &setup, &mut |b, s, w| layout::para_lines(&b.text.text, s, w));
        let painted = build(&doc, &setup, &pages, &[]).unwrap();
        let texts: Vec<Vec<(String, f32)>> = painted.pages.iter().map(|p| p.items.iter().filter_map(|i| match i { Item::Text { y, spans, .. } => Some((spans.iter().map(|s| s.text.as_str()).collect::<String>(), *y)), _ => None }).filter(|(t, _)| t.starts_with('Z')).collect()).collect();
        let on = |text: &str| texts.iter().enumerate().flat_map(|(i, p)| p.iter().filter(|(t, _)| t.starts_with(text)).map(move |_| i)).collect::<Vec<_>>();
        assert!(painted.pages.len() > 4, "{}", painted.pages.len());
        assert_eq!(on("Zbefore"), [0]);
        assert_eq!(on("Zafter"), [painted.pages.len() - 1]);
        assert_eq!(on("Zhead"), (0..painted.pages.len()).collect::<Vec<_>>(), "on every page");
        for r in 1..120 { assert_eq!(on(&format!("Z{r};")).len(), 1, "row {r}"); }
        for i in 0..70 { assert_eq!(on(&format!("Zline{i};")).len(), 1, "line {i}"); }
        assert!(on("Zline69;") > on("Zline0;"));
        assert_eq!(on("Zmerged"), on("Z30;"));
        assert_eq!((0..pages.len()).filter(|&i| !pages.pages[i].notes.is_empty()).collect::<Vec<_>>(), on("Z100;"));
        // Nothing is below the text area, or above the heading row.
        let (top, bottom) = (setup.margins.top, setup.margins.top + setup.content_h());
        for (i, page) in texts.iter().enumerate() { assert!(page.iter().all(|(t, y)| *y >= top - 0.01 && *y < bottom && (i == 0 || t == "Zhead" || *y > top + 20.)), "page {i}"); }
        // The page of what is in a cell is where it is, not where the table begins.
        let core = crate::editor::core::Core::new(doc.clone());
        let BlockKind::Table(t) = &core.table(id).map(|t| BlockKind::Table(t.clone())).unwrap() else { unreachable!() };
        let page = |b: &Block| super::super::comment::anchor_location(&core, &pages, crate::editor::core::Pos::new(b.id, 0)).unwrap().0;
        assert_eq!([page(&t.rows[1][0].blocks[0]), page(&t.rows[119][0].blocks[0]), page(&t.rows[60][1].blocks[69])], [on("Z1;")[0], on("Z119;")[0], on("Zline69;")[0]]);
    }

    /// A picture, a text box and a line in a cell are printed there.
    #[test]
    fn a_picture_in_a_cell_is_printed_in_it() {
        let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let image = Block::new(BlockKind::Image { src_kind: "src".into(), src: png.into(), width: Some(60.), height: Some(40.), caption: None, crop: None, wrap: None }, Default::default());
        let mut table = pureoffice_core::legacy::table_block(vec![vec!["Za".into(), "Zb".into()]]);
        let id = table.id;
        if let BlockKind::Table(t) = &mut table.kind { t.rows[0][1].blocks.extend([image, Block::new(BlockKind::Divider, Default::default()), Block::text("Zend")]); }
        let doc = Document { blocks: vec![table], ..Default::default() };
        let setup = crate::page::PageSetup::default();
        let pages = layout::paginate(&doc, &setup, &mut |b, s, w| layout::para_lines(&b.text.text, s, w));
        assert_eq!(pages.table_rows[&id], [4. + 2. * layout::BODY_LINE + 40. + 14. + 3. * layout::CELL_RICH_GAP]);
        let items = &build(&doc, &setup, &pages, &[]).unwrap().pages[0].items;
        let picture = items.iter().find_map(|i| match i { Item::Picture { x, y, w, h, .. } => Some((*x, *y, *w, *h)), _ => None }).unwrap();
        assert_eq!(picture, (setup.margins.left + setup.content_w() / 2. + 6., setup.margins.top + 3. + layout::BODY_LINE + layout::CELL_RICH_GAP, 60., 40.));
        assert!(items.iter().any(|i| matches!(i, Item::Line { x0, y0, .. } if *x0 == picture.0 && *y0 > picture.1 + 40.)));
    }

    #[test]
    fn notes_pdf_keeps_markers_and_all_note_bodies() {
        use super::*;
        use crate::model::{InlineKind,NoteBody};
        let add=|b:&mut Block,end,body|b.text.push("\u{fffc}",Marks {inline:Some(crate::docxml::to_inline(InlineKind::Note(NoteBody {end,body:RichText::plain(body)}))),..Default::default()});
        let mut b=Block::text("REFS ");
        for (end,body) in [(true,"END ONE"),(false,"FOOT ONE\nSECOND LINE"),(false,"FOOT TWO"),(true,"END TWO")] {add(&mut b,end,body.to_string());}
        let mut extra=Block::text("EXTRAS ");for i in 0..6 {add(&mut extra,false,format!("EXTRA{i}"));}
        let mut table=pureoffice_core::legacy::table_block(vec![vec!["TABLE ".into()]]);
        if let BlockKind::Table(t)=&mut table.kind {add(&mut t.rows[0][0].blocks[0],false,"TABLE BODY".to_string());}
        let doc=Document {blocks:vec![b,extra,table],..Default::default()};
        let setup=crate::page::PageSetup::default();
        let pages=layout::paginate(&doc,&setup,&mut |b,s,w|layout::para_lines(&b.text.text,s,w));
        let painted=build(&doc,&setup,&pages,&[]).unwrap();
        assert_eq!(painted.pages.len(),2);
        assert_eq!(pages.pages[0].notes.len(),10);
        for bytes in [pdf::render(&painted).unwrap(),pureoffice_core::pdf_portable::render(&painted).unwrap()] {
            let pdf=pureoffice_pdf::Pdf::open(bytes).unwrap();let first=pdf.text(0);let last=pdf.text(1);
            assert!(first.contains("REFS †12†"),"{first}");
            for body in ["FOOT ONE","SECOND LINE","FOOT TWO","TABLE BODY","EXTRA0","EXTRA5"] {assert_eq!(first.matches(body).count(),1,"{first}");}
            assert!(first.contains("TABLE 9"),"{first}");
            assert!(last.contains("END ONE")&&last.contains("END TWO"),"{last}");
            assert!(!first.contains('\u{fffc}'));
        }
    }

    #[test]
    fn word_pdf_cjk_search_preserves_literal_radicals_and_original_unicode() {
        let source="中文 ⽂ office";
        let doc=Document {blocks:vec![Block::new(BlockKind::Text,RichText::plain(source))],..Default::default()};
        let mut setup=crate::page::PageSetup::default();setup.footer.page_number=false;
        let pages=layout::paginate(&doc,&setup,&mut |b,s,w|layout::para_lines(&b.text.text,s,w));
        let painted=build(&doc,&setup,&pages,&[]).unwrap();
        for render in [pdf::render,pureoffice_core::pdf_portable::render] {
            let pdf=pureoffice_pdf::Pdf::open(render(&painted).unwrap()).unwrap();
            assert_eq!(pdf.text(0).trim(),source);assert_eq!(pdf.search("中文").len(),1);assert_eq!(pdf.search("⽂").len(),1);
        }
    }

    #[test]
    fn wordart_missing_glyph_warns_but_exports_remaining_document() {
        use crate::model::{TextBox,WordArt};
        let source="Missing ? \u{0378}\u{10FFFD}";
        let mut doc=Document {blocks:vec![
            Block::new(BlockKind::TextBox(TextBox {word_art:Some(WordArt::default()),w:Some(320.),h:Some(90.),..Default::default()}),RichText::plain(source)),
            Block::new(BlockKind::TextBox(TextBox {word_art:Some(WordArt::default()),w:Some(320.),h:Some(90.),..Default::default()}),RichText::plain("AzureRim")),
            Block::new(BlockKind::Text,RichText::plain("Ordinary body survives")),
        ],..Default::default()};
        let warnings=validate_word_art(&doc).unwrap();assert_eq!(warnings,vec![pureoffice_core::wordart::PDF_FONT_WARNING]);
        let mut setup=crate::page::PageSetup::default();setup.footer.page_number=false;
        let pages=layout::paginate(&doc,&setup,&mut |b,s,w|layout::para_lines(&b.text.text,s,w));
        let (painted,assembly_warnings)=build_with_warnings(&doc,&setup,&pages,&[],&mut |_,_,_,_|None).unwrap();assert_eq!(warnings,assembly_warnings);
        for renderer in [pdf::render,pureoffice_core::pdf_portable::render] {
            let parsed=pureoffice_pdf::Pdf::open(renderer(&painted).unwrap()).unwrap();let text=(0..painted.pages.len()).map(|i|parsed.text(i)).collect::<Vec<_>>().join("\n");
            for source in [source,"AzureRim","Ordinary body survives"] {assert_eq!(text.matches(source).count(),1,"{text:?}");}
        }
        let BlockKind::TextBox(textbox)=&mut doc.blocks[0].kind else {unreachable!()};textbox.word_art.as_mut().unwrap().outline_width=f32::NAN;
        assert!(validate_word_art(&doc).is_err());assert!(build_with_warnings(&doc,&setup,&pages,&[],&mut |_,_,_,_|None).is_err());
    }

    #[test]
    fn wordart_preflight_accepts_system_font_fallback_scripts() {
        use super::*;
        use crate::model::{TextBox,WordArt};
        let doc=Document {blocks:vec![Block::new(BlockKind::TextBox(TextBox {word_art:Some(WordArt::default()),..Default::default()}),RichText::plain("مرحبا"))],..Default::default()};
        let result=validate_word_art(&doc);assert!(result.is_ok(),"{result:?}");
    }

    #[test]
    fn advanced_wordart_pdf_has_effect_image_and_searchable_text() {
        use super::*; use crate::model::{TextBox,WordArt,WordArtWarp,ColorName};
        let art=WordArt {warp:WordArtWarp::Wave,gradient:Some(ColorName("purple".into())),glow:Some(ColorName("blue".into())),reflection:true,..Default::default()};
        let doc=Document {blocks:vec![Block::new(BlockKind::TextBox(TextBox {word_art:Some(art),w:Some(320.),h:Some(90.),..Default::default()}),RichText::plain("Advanced Wave"))],..Default::default()};
        validate_word_art(&doc).unwrap(); let setup=crate::page::PageSetup::default(); let pages=layout::paginate(&doc,&setup,&mut |b,s,w|layout::para_lines(&b.text.text,s,w)); let painted=build(&doc,&setup,&pages,&[]).unwrap();
        assert_eq!(count_item(&painted.pages[0].items,&|i|matches!(i,Item::Image {..})),0);assert!(count_item(&painted.pages[0].items,&|i|matches!(i,Item::ArtPath {..}))>0);assert_eq!(text_count(&painted.pages[0].items,"Advanced Wave"),1);
        for renderer in [pdf::render,pureoffice_core::pdf_portable::render] {let bytes=renderer(&painted).unwrap();assert!(!bytes.windows(b"/Subtype /Image".len()).any(|w|w==b"/Subtype /Image"));let parsed=pureoffice_pdf::Pdf::open(bytes).unwrap();let text=parsed.text(0);assert_eq!(text.matches("Advanced Wave").count(),1,"{text}");let mut without_text=painted.clone();strip_transparent_text(&mut without_text.pages[0].items);let expected=pureoffice_pdf::Pdf::open(renderer(&without_text).unwrap()).unwrap().render(0,1.).unwrap();assert_eq!(parsed.render(0,1.).unwrap().rgba,expected.rgba);}
    }

    #[test]
    fn advanced_nonreflection_wordart_uses_clipped_vector_paths_and_transparent_search_text() {
        use super::*;use crate::model::{ColorName,TextBox,WordArt,WordArtWarp};
        let art=WordArt {warp:WordArtWarp::Wave,gradient:Some(ColorName("purple".into())),glow:Some(ColorName("blue".into())),outline:Some(ColorName("#202020".into())),outline_width:2.,shadow:true,..Default::default()};
        let doc=Document {blocks:vec![Block::new(BlockKind::TextBox(TextBox {word_art:Some(art),w:Some(320.),h:Some(90.),..Default::default()}),RichText::plain("Vector Wave\n中文"))],..Default::default()};
        let setup=crate::page::PageSetup::default();let pages=layout::paginate(&doc,&setup,&mut |b,s,w|layout::para_lines(&b.text.text,s,w));let painted=build(&doc,&setup,&pages,&[]).unwrap();let items=&painted.pages[0].items;
        assert!(count_item(items,&|i|matches!(i,Item::ArtPath {..}))>0);assert_eq!(count_item(items,&|i|matches!(i,Item::Image {..})),0);assert_eq!(text_count(items,"Vector"),1);assert_eq!(text_count(items,"中文"),1);
        assert!(count_item(items,&|i|matches!(i,Item::Transform {items,..} if matches!(items.as_slice(),[Item::Clip {..}])))>0);
        for renderer in [pdf::render,pureoffice_core::pdf_portable::render] {let bytes=renderer(&painted).unwrap();assert!(!bytes.windows(b"/Subtype /Image".len()).any(|w|w==b"/Subtype /Image"));let parsed=pureoffice_pdf::Pdf::open(bytes).unwrap();let text=parsed.text(0);assert_eq!(text.matches("Vector").count(),1,"{text}");assert_eq!(text.matches("中文").count(),1,"{text}");let mut without_text=painted.clone();strip_transparent_text(&mut without_text.pages[0].items);let expected=pureoffice_pdf::Pdf::open(renderer(&without_text).unwrap()).unwrap().render(0,1.).unwrap();let rendered=parsed.render(0,1.).unwrap();assert_eq!(rendered.rgba,expected.rgba);assert!(rendered.rgba.as_chunks::<4>().0.iter().any(|p|p[0]<240||p[1]<240||p[2]<240));assert!(!parsed.render(0,4.).unwrap().rgba.is_empty());}
    }

    #[test]
    fn preflight_passes_but_expanded_footnote_wordart_fails_pdf_assembly() {
        use super::*;use crate::model::{InlineKind,NoteBody,TextBox,WordArt,WordArtWarp};
        let mut text=RichText::default();let markers="\u{fffc}".repeat(10_922);text.push(&markers,Marks {inline:Some(crate::docxml::to_inline(InlineKind::Note(NoteBody {end:false,body:RichText::plain("note")}))),..Default::default()});
        let block=Block::new(BlockKind::TextBox(TextBox {word_art:Some(WordArt {warp:WordArtWarp::Wave,..Default::default()}),w:Some(320.),h:Some(90.),..Default::default()}),text);let doc=Document {blocks:vec![block],..Default::default()};
        validate_word_art(&doc).unwrap();assert!(doc.blocks[0].text.plain_text().is_empty());assert_eq!(super::super::notes::display_text(&doc.blocks[0].text,1).plain_text().len(),43_504);
        let setup=crate::page::PageSetup::default();let pages=layout::paginate(&doc,&setup,&mut |b,s,w|layout::para_lines(&b.text.text,s,w));assert!(build(&doc,&setup,&pages,&[]).is_err());
    }

    #[test]
    fn textbox_and_wordart_pdf_keep_text_and_effect_layers() {
        use super::*;
        use crate::model::{TextBox,WordArt,ColorName};
        let mut art=TextBox::default(); art.word_art=Some(WordArt { fill:ColorName("#4472c4".into()),outline:Some(ColorName("#202020".into())),outline_width:2.,shadow:true,font_size:32.,..Default::default() });
        let doc=Document { blocks:vec![Block::new(BlockKind::TextBox(TextBox::default()),RichText::plain("Normal textbox")),Block::new(BlockKind::TextBox(art),RichText::plain("WordArt title"))],..Default::default() };
        let setup=crate::page::PageSetup::default();
        let pages=layout::paginate(&doc,&setup,&mut |b,s,w|layout::para_lines(&b.text.text,s,w));
        let painted=build(&doc,&setup,&pages,&[]).unwrap();
        let labels:Vec<_>=painted.pages.iter().flat_map(|p|&p.items).filter_map(|i|if let Item::Text { spans,.. }=i { Some(spans.iter().map(|s|s.text.as_str()).collect::<String>()) } else { None }).collect();
        assert!(labels.iter().any(|s|s=="Normal textbox"));assert_eq!(text_count(&painted.pages[0].items,"WordArt title"),1);assert!(count_item(&painted.pages[0].items,&|i|matches!(i,Item::ArtPath {..}))>0);assert_eq!(count_item(&painted.pages[0].items,&|i|matches!(i,Item::Image {..})),0);assert!(!labels.iter().any(|s|s=="—"));
        let pdf=pureoffice_pdf::Pdf::open(pdf::render(&painted).unwrap()).unwrap(); assert!(pdf.text(0).contains("Normal textbox"));assert_eq!(pdf.text(0).matches("WordArt title").count(),1);
    }
    use super::*;
    use crate::model::Run;

    /// 打印预览 / 导出 PDF of `行内公式 E = mc^2 结束`: the formula is KaTeX
    /// glyph outlines in its advance between the text pieces — never the
    /// U+FFFC the text renderers print as "–".
    #[gpui::test]
    fn inline_equation_prints_as_vectors_between_its_text(cx:&mut gpui::TestAppContext) {
        let mut text=RichText::plain("行内公式 ");text.push("\u{fffc}",crate::model::Marks {inline:Some(crate::docxml::to_inline(crate::model::InlineKind::Equation("E = mc^2".into()))),..Default::default()});text.push(" 结束",Default::default());
        let doc=Document {blocks:vec![Block::new(BlockKind::Text,text)],..Default::default()};
        let v=cx.add_window(|window,cx|WriterView::build(doc,None,Default::default(),window,cx));
        v.update(cx,|v,window,_| {
            v.repaginate(window);
            let items=to_pdf_doc_with_warnings(v,window).unwrap().0.pages.remove(0).items;
            let texts:Vec<(f32,String)>=items.iter().filter_map(|i|match i {Item::Text {x,spans,..}=>Some((*x,spans.iter().map(|s|s.text.as_str()).collect())),_=>None}).collect();
            assert!(texts.iter().all(|(_,t)|!t.contains('\u{fffc}')&&!t.contains('–')),"{texts:?}");
            let at=|want:&str|texts.iter().find(|(_,t)|t.trim()==want).map(|(x,_)|*x).unwrap_or_else(||panic!("{want} in {texts:?}"));
            let glyphs:Vec<f32>=items.iter().filter_map(|i|match i {Item::ArtPath {layer}=>Some(layer.transform[4]),_=>None}).collect();
            assert!(!glyphs.is_empty(),"formula glyphs");
            let (before,after)=(at("行内公式"),at("结束"));
            assert!(glyphs.iter().all(|x|*x>before&&*x<after),"formula between its text: {before} {glyphs:?} {after}");
            // The window-less builder leaves the room blank instead.
            let blank=build(&v.core.doc,v.page_setup(),&v.pages,&v.toc).unwrap();
            assert_eq!(count_item(&blank.pages[0].items,&|i|matches!(i,Item::ArtPath {..})),0);
            // KaTeX's SVG pieces (the √) print as paths clipped to their box.
            let id=v.core.doc.blocks[0].id;let pos=crate::editor::core::Pos::new(id,"行内公式 ".len());
            v.core.set_equation_source(pos,"\\sqrt{x}");v.pages_stale=true;v.repaginate(window);
            let items=to_pdf_doc_with_warnings(v,window).unwrap().0.pages.remove(0).items;
            let clips:Vec<_>=items.iter().filter_map(|i|match i {Item::Clip {x,y,w,h,items}=>Some(([*x,*y,*w,*h],items)),_=>None}).collect();
            assert!(!clips.is_empty(),"√ piece");
            for ([x,y,w,h],inner) in clips {
                assert!(inner.iter().any(|i|matches!(i,Item::ArtPath {..})));
                for i in inner {if let Item::ArtPath {layer}=i {
                    let b=layer.path.bounds();let t=layer.transform;let (l,top)=(t[0]*b.left()+t[2]*b.top()+t[4],t[1]*b.left()+t[3]*b.top()+t[5]);
                    assert!(l<x+w&&l>=x-w&&top<y+h&&top>=y-h,"path at ({l},{top}) outside its box {:?}",[x,y,w,h]);
                }}
            }
        }).unwrap();
    }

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
            Block::new(BlockKind::Table(crate::model::Table { column_grid: None, column_revisions: vec![None; 2],
                col_widths: vec![100., 160.],
                col_aligns: vec![],
                header_rows: 1,
                header_col: false,
                row_revisions: vec![None; 2],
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
        let pdf_doc = build(&doc, &crate::page::PageSetup::default(), &pages, &[]).unwrap();
        let bytes = pdf::render(&pdf_doc).unwrap();
        assert!(bytes.windows(17).any(|w| w == b"Quartz PDFContext"));
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/artifacts/m2-sample.pdf");
        std::fs::write(&path, &bytes).unwrap();
        eprintln!("wrote {}", path.display());
    }
}
