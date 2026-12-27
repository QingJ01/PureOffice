//! 竖排 (文字方向 tbRl) for text boxes and table cells: characters run top
//! to bottom, columns right to left, a paragraph starts a new column. The
//! canvas and the PDF share `place`.

use super::layout::{self, RunStyle};
use super::render::{LineHit, build_line, letter_gap, ring, slice_rich, spec_for};
use super::WriterView;
use crate::model::{Block, BlockId, Inline, InlineKind, RichText, TableCell};
use crate::theme::Theme;
use gpui::{prelude::FluentBuilder, *};
use rustc_hash::FxHashMap;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Rows a cell column holds before it wraps.
pub const CELL_ROWS: usize = 12;
/// A character's square, in font sizes.
const LINE: f32 = 1.2;

/// A paragraph as it shows (note numbers and equation sources in place of
/// the objects), in its block's style.
pub type Para = (RichText, RunStyle);

/// One character: its paragraph and bytes there, and the square it is
/// centred in (px).
pub struct Glyph { pub para: usize, pub range: Range<usize>, pub x: f32, pub y: f32, pub step: f32 }

impl Glyph {
    pub fn size(&self) -> f32 { self.step / LINE }

    /// The character with its own formatting, less what `place` made room
    /// for and what belongs to a horizontal line (拼音指南, 双行合一).
    pub fn rich(&self, text: &RichText) -> RichText {
        let mut out = slice_rich(text, self.range.clone());
        for r in &mut out.runs {
            r.marks.vert = None;
            if let Some(e) = &mut r.marks.ext { e.spacing = None; e.ruby = None; e.combine = false; }
        }
        out
    }
}

/// `paras` in a `w`×`h` box, and the width their columns take. A character
/// has a square of its own font size, a column the width of its largest one;
/// 上标 / 下标 move to the right / left.
pub fn place(paras: &[Para], w: f32, h: f32) -> (Vec<Glyph>, f32) {
    let (cols, wide) = columns(paras, w, h);
    (cols.into_iter().flat_map(|c| c.glyphs).collect(), wide)
}

/// A column: its paragraph, the byte there it begins at, its left edge and width.
struct Column { para: usize, at: usize, x: f32, w: f32, glyphs: Vec<Glyph> }

fn columns(paras: &[Para], w: f32, h: f32) -> (Vec<Column>, f32) {
    // An empty one is as wide as its paragraph's text would make it.
    let mut cols: Vec<Column> = vec![];
    for (para, (text, style)) in paras.iter().enumerate() {
        let blank = style.size * LINE;
        let mut y = 0.;
        let col = |at| Column { para, at, x: 0., w: blank, glyphs: vec![] };
        cols.push(col(0));
        for (run, m) in text.spans() {
            let size = m.size.map_or(style.size, |pt| pt * crate::page::PX_PER_PT);
            let step = size * LINE;
            for (i, g) in text.text[run.clone()].grapheme_indices(true) {
                let line_end = g.contains('\n');
                let at = run.start + i;
                if line_end || y > 0. && y + step > h + 0.05 { cols.push(col(if line_end { at + g.len() } else { at })); y = 0.; }
                if line_end { continue }
                if let Some(col) = cols.last_mut() { col.glyphs.push(Glyph { para, range: at..at + g.len(), x: -layout::vert_offset(m.vert, size), y, step }); }
                y += (step + letter_gap(m)).max(1.);
            }
        }
    }
    let mut right = w;
    for col in &mut cols {
        col.w = col.glyphs.iter().map(|g| g.step).reduce(f32::max).unwrap_or(col.w);
        for g in &mut col.glyphs { g.x += right - (col.w + g.step) / 2.; }
        right -= col.w;
        col.x = right;
    }
    (cols, w - right)
}

fn para(text: &RichText, id: BlockId, notes: &FxHashMap<BlockId, u32>, style: RunStyle) -> Para {
    (shown(text, notes.get(&id).copied().unwrap_or(1)).0, style)
}

/// The text as it shows, and the byte of `text` that each of its bytes is from.
fn shown(text: &RichText, first_note: u32) -> (RichText, Vec<usize>) {
    let (mut out, mut from, mut note) = (RichText::default(), vec![], first_note);
    for (r, m) in text.spans() {
        for (i, c) in text.text[r.clone()].char_indices().map(|(i, c)| (r.start + i, c)) {
            let was = out.len();
            if c != '\u{fffc}' { out.push(c.encode_utf8(&mut [0; 4]), m.clone()); }
            else if let Some(src) = m.inline.as_ref().and_then(Inline::equation) { let mut m = m.clone(); m.inline = None; out.push(src, m); }
            else {
                let one = super::notes::display_text(&text.slice(i..i + c.len_utf8()), note);
                if let Some(InlineKind::Note(n)) = m.inline.as_ref().map(|i| &i.kind) { note += u32::from(!n.end); for (r, m) in one.spans() { out.push(&one.text[r], m.clone()); } }
            }
            from.extend((0..out.len() - was).map(|k| if c == '\u{fffc}' { i } else { i + k }));
        }
    }
    from.push(text.len());
    (out, from)
}

/// A cell's paragraphs, lists with their markers; 表格样式 makes a header bold and gives its ink.
pub fn cell_paras(cell: &TableCell, notes: &FxHashMap<BlockId, u32>, bold: bool, ink: Option<u32>) -> Vec<Para> {
    layout::cell_paras(cell).into_iter().map(|p| {
        let mut text = RichText::plain(p.marker.unwrap_or_default());
        let (rest, style) = para(&p.block.text, p.block.id, notes, RunStyle { bold: p.style.bold || bold, ink, ..p.style });
        text.append(&rest);
        (text, style)
    }).collect()
}

/// A cell's text in columns, with the caret and the selection, and where a click goes.
pub fn cell_element(view: &WriterView, cell: &TableCell, (bold, ink): (bool, Option<u32>), (w, h): (f32, f32), zoom: f32, again: bool) -> AnyElement {
    let paras = cell_paras(cell, &view.pages.note_nos, bold, ink);
    let sources: Vec<(BlockId, usize, Vec<usize>)> = layout::cell_paras(cell).into_iter().map(|p| {
        let first = view.pages.note_nos.get(&p.block.id).copied().unwrap_or(1);
        (p.block.id, p.marker.map_or(0, |m| m.len()), shown(&p.block.text, first).1)
    }).collect();
    let (hits, head) = (view.line_hits.clone(), view.core.sel.head);
    let mut cols: Vec<(LineHit, Option<(usize, usize)>)> = vec![];
    for col in columns(&paras, w - 2., h - 4.).0 {
        let Some((id, marker, from)) = sources.get(col.para) else { continue };
        let source = |at: usize| from.get(at.saturating_sub(*marker)).copied().unwrap_or(0);
        // Before each character, and after the last one; a list's marker is before the text.
        let mut stops: Vec<(usize, f32)> = vec![];
        for g in col.glyphs.iter().filter(|g| g.range.start >= *marker) {
            let at = source(g.range.start);
            if stops.last().is_none_or(|s| s.0 != at) { stops.push((at, g.y)); }
        }
        let end = col.glyphs.last().map_or((source(col.at), 0.), |g| (source(g.range.end), g.y + g.step));
        if stops.last().is_none_or(|s| s.0 != end.0) { stops.push(end); }
        let (start, end) = (stops[0].0, end.0);
        let bounds = Bounds::new(point(px(col.x * zoom), px(0.)), size(px(col.w * zoom), px(h * zoom)));
        let hit = LineHit::new(*id, (start, end), bounds, true, stops.into_iter().map(|(at, y)| (at - start, px(y * zoom))).collect());
        cols.push((hit, view.selection_in(*id, &layout::Line { start, end, h: 0. })));
    }
    let caret = cols.iter().position(|(c, _)| !again && view.caret_on((c.block, c.start, c.end)));
    let marks = canvas(
        move |bounds, _, _| {
            for (c, _) in &mut cols { c.bounds.origin += bounds.origin; }
            if !again { hits.borrow_mut().extend(cols.iter().map(|c| c.0.clone())); }
            cols
        },
        move |_, cols, window, _| {
            for (c, sel) in &cols {
                let Some((a, b)) = sel.filter(|_| !again) else { continue };
                let (a, b) = (c.caret(c.start + a), c.caret(c.start + b));
                window.paint_quad(fill(Bounds::from_corners(a.origin, b.bottom_right()), Theme::selection()));
            }
            if let Some(c) = caret.and_then(|i| cols.get(i)) {
                let at = c.0.caret(head.offset);
                window.paint_quad(fill(Bounds::new(at.origin, size(at.size.width, px(1.5))), Theme::caret()).corner_radii(px(1.)));
            }
        },
    );
    div().relative().w(px(w * zoom)).h(px(h * zoom)).child(marks.absolute().inset_0()).child(element(&paras, w, h, zoom)).into_any_element()
}

/// A text box's text.
pub fn box_paras(block: &Block, notes: &FxHashMap<BlockId, u32>, style: RunStyle) -> Vec<Para> {
    vec![para(&block.text, block.id, notes, RunStyle { size: 11., line: 14., ..style })]
}

/// Height a vertical cell with `w` for its columns asks for: its longest
/// paragraph, up to `CELL_ROWS`, and more while the columns don't fit.
pub fn cell_height(cell: &TableCell, w: f32, least: f32) -> f32 {
    let paras = cell_paras(cell, &Default::default(), false, None);
    let (mut h, mut longest, mut row) = (least - 8., 0f32, 0);
    for g in place(&paras, w, f32::INFINITY).0 {
        row = if g.y == 0. { 1 } else { row + 1 };
        let end = g.y + g.step;
        longest = longest.max(end);
        h = h.max(if row <= CELL_ROWS { end } else { g.step });
    }
    while h < longest && place(&paras, w, h).1 > w { h = (h * 1.25).min(longest); }
    h + 8.
}

/// The canvas element: one absolutely placed character per grapheme.
pub fn element(paras: &[Para], w: f32, h: f32, zoom: f32) -> AnyElement {
    let mut el = div().relative().w(px(w * zoom)).h(px(h * zoom)).whitespace_nowrap();
    for g in place(paras, w - 2., h - 4.).0 {
        let Some((text, style)) = paras.get(g.para) else { continue };
        let (rich, step, size) = (g.rich(text), px(g.step * zoom), g.size() * zoom);
        let (runs, strike) = build_line(&rich, &spec_for(&RunStyle { size: g.size(), line: g.step, ..*style }, zoom), None);
        let over = |s: SharedString, size: f32, runs: Vec<TextRun>| div().absolute().top_0().left_0().size(step).flex().items_center().justify_center().text_size(px(size)).line_height(step).child(StyledText::new(s).with_runs(runs));
        let circle = rich.spans().next().and_then(|(_, m)| m.ext.as_ref()?.enclose).map(ring).zip(runs.first().cloned());
        el = el.child(div().absolute().left(px(g.x * zoom)).top(px((g.y + 2.) * zoom)).size(step)
            .child(over(rich.text.into(), size, runs))
            .when_some(circle, |d, (o, r)| d.child(over(o.into(), size * 1.35, vec![TextRun { len: o.len(), background_color: None, underline: None, ..r }])))
            .when_some(strike.first().map(|s| s.1), |d, c| d.child(div().absolute().left((step - px(size)) / 2.).top(step / 2.).w(px(size)).h(px(1.)).bg(c))));
    }
    el.into_any_element()
}

impl WriterView {
    /// 竖排文字 for the selected cells (or the caret's cell).
    pub fn toggle_cell_vertical(&mut self, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Formatting, cx) { return; }
        self.table_seed_sel();
        let on = !self.cell_vertical();
        if self.core.table_set_vertical(on) { self.changed(cx); }
        self.drop_lone_cell();
    }

    pub fn cell_vertical(&self) -> bool {
        let at = self.core.cell_sel.map(|s| (s.table, s.anchor.0, s.anchor.1)).or_else(|| self.core.cell_of(self.core.sel.head.block));
        at.and_then(|(t, r, c)| self.core.table(t).and_then(|t| t.rows.get(r)?.get(c).map(|c| c.vertical))).unwrap_or(false)
    }

    /// 形状格式 › 竖排文字.
    pub fn toggle_shape_vertical(&mut self, cx: &mut Context<Self>) {
        self.edit_shape(|t| t.vertical = !t.vertical, cx);
    }

    pub fn shape_vertical(&self) -> bool {
        self.selected_shape().and_then(|id| self.core.textbox(id)).is_some_and(|t| t.vertical)
    }
}

#[cfg(test)]
mod tests {
    use super::{Para, WriterView, cell_height, cell_paras, layout, place};
    use crate::model::{Block, BlockKind, Document, MarkExt, Marks, RichText, TextBox, Vert};
    use gpui::{Context, TestAppContext, Window};

    #[test]
    fn characters_run_down_then_right_to_left() {
        assert_eq!(at(&[para(&[("竖排文\n字", Marks::default())], 10.)], 100., 25.), [("竖", 88., 0., 12.), ("排", 88., 12., 12.), ("文", 76., 0., 12.), ("字", 64., 0., 12.)].map(own));
    }

    type At = (String, f32, f32, f32);
    fn own((g, x, y, step): (&str, f32, f32, f32)) -> At { (g.into(), x, y, step) }

    fn para(runs: &[(&str, Marks)], size: f32) -> Para {
        let mut text = RichText::default();
        for (s, m) in runs { text.push(s, m.clone()); }
        (text, layout::RunStyle { size, ..layout::run_style(&BlockKind::Text, 0) })
    }

    /// Each character with its square, to a tenth of a px.
    fn at(paras: &[Para], w: f32, h: f32) -> Vec<At> {
        let r = |v: f32| (v * 10.).round() / 10.;
        place(paras, w, h).0.iter().map(|g| (paras[g.para].0.text[g.range.clone()].to_string(), r(g.x), r(g.y), r(g.step))).collect()
    }

    /// 删除线, a tracked deletion and a finished to-do are struck on the canvas as in the PDF.
    #[test]
    fn struck_runs_are_found_by_their_own_marks() {
        use super::super::render::{build_line, spec_for};
        use crate::model::{TrackKind, Tracked};
        let mut text = RichText::default();
        let del = Marks { tracked: Some(Tracked { kind: TrackKind::Del, id: String::new(), author: String::new(), date: String::new() }), ..Default::default() };
        for (s, m) in [("留", Marks::default()), ("删“除", Marks { strike: true, ..Default::default() }), ("留", Marks::default()), ("修", del)] { text.push(s, m); }
        let struck = |done| {
            let (runs, strikes) = build_line(&text, &spec_for(&layout::run_style(&BlockKind::Todo { done }, 0), 1.), None);
            assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
            strikes.into_iter().map(|(r, _)| &text.text[r]).collect::<String>()
        };
        assert_eq!((struck(false).as_str(), struck(true).as_str()), ("删“除修", "留删“除留修"));
    }

    /// A 15 pt (20 px) character takes 24 px each way and widens its column.
    #[test]
    fn characters_take_the_room_of_their_own_size() {
        let big = Marks { size: Some(15.), ..Default::default() };
        let paras = [para(&[("小", Marks::default()), ("大大", big.clone()), ("小", Marks::default())], 10.), para(&[("", Marks::default())], 10.), para(&[("尾", Marks::default())], 10.)];
        assert_eq!(at(&paras, 100., 40.), [("小", 82., 0., 12.), ("大", 76., 12., 24.), ("大", 52., 0., 24.), ("小", 58., 24., 12.), ("尾", 28., 0., 12.)].map(own));
        // 上标 to the right, 字符间距 along the column.
        let (up, wide) = (Marks { vert: Some(Vert::Superscript), ..Default::default() }, Marks { ext: Some(Box::new(MarkExt { spacing: Some(3.), ..Default::default() })), ..Default::default() });
        assert_eq!(at(&[para(&[("疏疏", wide), ("上", up)], 10.)], 100., 99.), [("疏", 88., 0., 12.), ("疏", 88., 16., 12.), ("上", 91.2, 32., 12.)].map(own));
        // A cell is as tall as its characters, or as its columns need to fit.
        let mut cell = crate::model::TableCell::empty();
        cell.blocks = vec![Block::new(crate::model::BlockKind::Text, para(&[("一二三", big.clone())], 0.).0)];
        assert_eq!(cell_height(&cell, 100., 20.).round(), 80.);
        cell.blocks[0].text = para(&[("字".repeat(40).as_str(), big)], 0.).0;
        let h = cell_height(&cell, 50., 20.);
        assert!(h > 12. * 24. + 8. && place(&cell_paras(&cell, &Default::default(), false, None), 50., h - 8.).1 <= 50., "{h}");
    }

    #[gpui::test]
    fn vertical_cells_and_text_boxes_reach_layout_and_pdf(cx: &mut TestAppContext) {
        let table = pureoffice_core::legacy::table_block(vec![vec!["竖排单元格文字".into(), "横".into()]]);
        let tb = Block::new(BlockKind::TextBox(TextBox { w: Some(80.), h: Some(160.), ..Default::default() }), RichText::plain("竖排框"));
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![table, Block::text("间"), tb], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let (table, tb) = (v.core.doc.blocks[0].id, v.core.doc.blocks[2].id);
        let BlockKind::Table(t) = &v.core.doc.blocks[0].kind else { unreachable!() };
        let cell = t.rows[0][0].blocks[0].id;
        v.repaginate(window);
        let flat = v.pages.table_rows[&table][0];
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(cell, 0));
        v.toggle_cell_vertical(cx);
        assert!(v.cell_vertical());
        v.repaginate(window);
        assert!(v.pages.table_rows[&table][0] > flat * 2., "a vertical cell is as tall as its characters");
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(tb, 0));
        assert_eq!(v.selected_shape(), Some(tb));
        v.toggle_shape_vertical(cx);
        assert!(v.shape_vertical());
        // The PDF draws one character per item for both.
        let pdf = super::super::pdf::build(&v.core.doc, v.page_setup(), &v.pages, &[]).unwrap();
        let singles: String = pdf.pages[0].items.iter().filter_map(|i| match i { pureoffice_core::pdf::Item::Text { spans, .. } if spans.len() == 1 && spans[0].text.chars().count() == 1 => Some(spans[0].text.clone()), _ => None }).collect();
        assert!(singles.contains("竖排单元格文字") && singles.contains("竖排框"), "{singles}");
        // Red, bold, italic, underlined 24 pt text stays so in both, and the row grows with it.
        let tall = v.pages.table_rows[&table][0];
        let marks = Marks { bold: true, italic: true, underline: true, strike: true, size: Some(24.), font: Some("Songti SC".into()), color_hex: Some(0xff0000), ..Default::default() };
        for id in [cell, tb] { v.core.block_mut(id).unwrap().text.update_marks(0..3, |m| *m = marks.clone()); }
        v.repaginate(window);
        assert!(v.pages.table_rows[&table][0] > tall + 20.);
        let pdf = super::super::pdf::build(&v.core.doc, v.page_setup(), &v.pages, &[]).unwrap();
        for (text, size, plain) in [("竖排单元格文字", 32., layout::BODY_SIZE), ("竖排框", 32., 11.)] {
            for (i, c) in text.chars().enumerate() {
                let marked = i == 0;
                let found = pdf.pages[0].items.iter().filter_map(|item| match item { pureoffice_core::pdf::Item::Text { spans, .. } if spans[0].text == c.to_string() => Some(&spans[0]), _ => None }).any(|s| {
                    (s.size, s.bold, s.italic, s.underline, s.strike, s.font == "Songti SC", s.color.r > 200 && s.color.g < 100) == (if marked { size } else { plain }, marked, marked, marked, marked, marked, marked)
                });
                assert!(found, "{text} {c}");
            }
        }
        // Merged with the cell beside it, it starts at the right edge of both.
        let at = |v: &WriterView| super::super::pdf::build(&v.core.doc, v.page_setup(), &v.pages, &[]).unwrap().pages[0].items.iter().find_map(|i| match i { pureoffice_core::pdf::Item::Text { x, w, spans, .. } if spans[0].text == "竖" => Some(x + w / 2.), _ => None }).unwrap();
        let alone = at(v);
        let BlockKind::Table(t) = &mut v.core.block_mut(table).unwrap().kind else { unreachable!() };
        t.rows[0][0].colspan = 2;
        t.rows[0][1] = crate::model::TableCell::covered();
        v.repaginate(window);
        assert!(at(v) > alone + 50., "{} {alone}", at(v));
        let ids: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        assert!(ids.contains(&"rb-tbl-vertical") && ids.contains(&"rb-shape-vertical"));
    }
}
