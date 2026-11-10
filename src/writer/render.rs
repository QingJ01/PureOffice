//! Painting one paginated page: the sheet, header/footer, shaped text lines
//! (per-run styling, selection, caret) and the atomic blocks.
//!
//! Lines receive their byte ranges from `layout`; the actual glyphs come from
//! GPUI's text system here, so line breaks and the painted widths agree.

use super::layout::{self, Line, Placed, RunStyle};
use super::{WriterView, equations, images};
use crate::editor::text::{build_runs, TextSpec};
use std::rc::Rc;
use crate::model::{Block, BlockId, BlockKind, RichText, Run};
use crate::theme::{self, Theme, craft};
use gpui::{prelude::FluentBuilder, *};

/// Gap between two sheets, and the side padding around them.
pub const PAGE_GAP: f32 = 22.;
pub const SHEET_PAD: f32 = 44.;

/// 100% on screen is the reference implementation's 0.63 scale (its status
/// bar shows 100% for a sheet this size on a 1280-wide window).
pub const BASE_SCALE: f32 = 0.63;

/// Display zoom that fits the whole sheet into the pane (100% is never
/// exceeded: a page shrinks to fit, it does not grow past its natural size).
pub fn fit_page(pane: (f32, f32), page: (f32, f32)) -> f32 {
    if pane.0 <= 1. || pane.1 <= 1. || page.0 <= 1. || page.1 <= 1. { return 1. }
    let by_w = (pane.0 - 2. * SHEET_PAD) / page.0;
    let by_h = (pane.1 - 2. * PAGE_GAP) / page.1;
    ((by_w.min(by_h) / BASE_SCALE).clamp(0.4, 1.0) * 100.).floor() / 100.
}

/// The block a placement came from.
pub fn find_block(doc: &crate::model::Document, id: BlockId) -> Option<&Block> {
    fn walk(blocks: &[Block], id: BlockId) -> Option<&Block> {
        for b in blocks {
            if b.id == id {
                return Some(b);
            }
            if let Some(found) = walk(&b.children, id) {
                return Some(found);
            }
            if let BlockKind::Table(t) = &b.kind {
                for row in &t.rows {
                    for cell in row {
                        if let Some(found) = walk(&cell.blocks, id) {
                            return Some(found);
                        }
                    }
                }
            }
        }
        None
    }
    walk(&doc.blocks, id)
}

/// The editor's text spec for a writer style; run colours/weights inside the
/// paragraph come from `build_runs` (which reads the `Marks`).
pub fn spec_for(style: &RunStyle, zoom: f32) -> TextSpec {
    TextSpec {
        size: (style.size * zoom).max(1.),
        line_height: (style.line * zoom).max(1.),
        weight: if style.bold { FontWeight::SEMIBOLD } else { FontWeight::NORMAL },
        color: Theme::text(),
        mono: style.mono,
        strike_all: style.strike,
        wrap: true,
        letter_spacing: 0.,
        dim_marks: false,
        link_underline: false,
        doc_font: true,
        font: if style.mono { Some(theme::MONO_FONT) } else { None },
        italic: false,
    }
}

/// A byte slice of a `RichText`, with its runs clipped to the slice.
pub fn slice_rich(rt: &RichText, range: std::ops::Range<usize>) -> RichText {
    let start = range.start.min(rt.text.len());
    let end = range.end.min(rt.text.len()).max(start);
    let mut out = RichText { text: rt.text[start..end].to_string(), runs: vec![] };
    for (r, marks) in rt.spans() {
        let s = r.start.max(start);
        let e = r.end.min(end);
        if s < e {
            out.runs.push(Run { len: e - s, marks: marks.clone() });
        }
    }
    if out.runs.is_empty() && !out.text.is_empty() {
        out.runs.push(Run { len: out.text.len(), marks: Default::default() });
    }
    out
}

/// One painted table cell, remembered for clicks / drags / the column edges.
#[derive(Clone)]
pub struct CellHit {
    pub table: BlockId,
    pub row: usize,
    pub col: usize,
    pub bounds: Bounds<Pixels>,
    /// Rightmost column of the table (no resize handle there).
    pub last_col: bool,
}

/// One painted line, remembered so a click can be turned into a caret.
pub struct LineHit {
    pub block: BlockId,
    pub start: usize,
    /// End of the line's bytes (the caret may sit on it).
    #[allow(dead_code)]
    pub end: usize,
    pub bounds: Bounds<Pixels>,
    /// The line split by font size / vertical shift (M3): each segment can be
    /// shaped on its own, so a run's own size does not break the line.
    segs: Vec<HitSeg>,
}

struct HitSeg {
    /// Byte offset inside the line where this segment starts.
    rel_start: usize,
    /// x of the segment inside the line's bounds.
    x: Pixels,
    width: Pixels,
    size: Pixels,
    text: SharedString,
    runs: Vec<TextRun>,
}

impl LineHit {
    /// The caret offset in the block for a click at `x`.
    pub fn offset_at(&self, x: Pixels, window: &mut Window) -> usize {
        let rel = (x - self.bounds.left()).max(px(0.));
        if self.segs.is_empty() {
            return self.start;
        }
        let mut seg = self.segs.last().expect("non-empty");
        for s in &self.segs {
            if rel < s.x + s.width {
                seg = s;
                break;
            }
        }
        let local_x = (rel - seg.x).max(px(0.));
        let shaped = window.text_system().shape_line(seg.text.clone(), seg.size, &seg.runs, None);
        let idx = match shaped.index_for_x(local_x) {
            Some(i) => i.min(seg.text.len()),
            None => seg.text.len(),
        };
        self.start + seg.rel_start + idx
    }
}

/// One horizontal run of a line that shares a font size and vertical shift.
struct Seg {
    rel_start: usize,
    rel_end: usize,
    size: f32,
    vert: Option<crate::model::Vert>,
    rich: RichText,
}

/// Split a line by the marks that change its size or vertical shift. Colour,
/// weight and font family ride inside a segment (`build_runs` handles them).
fn line_segments(block: &Block, line: &Line, style: &RunStyle, zoom: f32) -> Vec<Seg> {
    let base = style.size * zoom;
    let mut out: Vec<Seg> = vec![];
    let mut push = |rel_start: usize, rel_end: usize, size: f32, vert: Option<crate::model::Vert>, rich: RichText| {
        if rel_end <= rel_start {
            return;
        }
        if let Some(last) = out.last_mut()
            && last.size == size
            && last.vert == vert
        {
            last.rel_end = rel_end;
            last.rich.text.push_str(&rich.text);
            last.rich.runs.extend(rich.runs);
            return;
        }
        out.push(Seg { rel_start, rel_end, size, vert, rich });
    };
    for (range, marks) in block.text.spans() {
        let s = range.start.max(line.start);
        let e = range.end.min(line.end);
        if s >= e {
            continue;
        }
        let size = marks.size.map(|pt| pt * crate::page::PX_PER_PT * zoom).unwrap_or(base);
        push(s - line.start, e - line.start, size, marks.vert, slice_rich(&block.text, s..e));
    }
    if out.is_empty() {
        let plain = slice_rich(&block.text, line.start..line.end.min(block.text.text.len()));
        out.push(Seg { rel_start: 0, rel_end: plain.text.len(), size: base, vert: None, rich: plain });
    }
    out
}

/// What a painted segment is: shaped text, or an index into `Painted::eqs`
/// (M4-equation — the U+FFFC reserves the formula's advance, no glyphs).
enum PaintedSeg {
    Text(ShapedLine),
    Eq(usize),
}

struct Painted {
    segs: Vec<(Pixels, PaintedSeg, usize)>,
    /// The line's equations in x order (`geom.ix` is the line-rel offset).
    eqs: Vec<Rc<equations::EqGeom>>,
    total_w: Pixels,
    selection: Option<(usize, usize)>,
    caret: Option<usize>,
    /// 编辑标记: the ¶ that closes a paragraph.
    pilcrow: Option<ShapedLine>,
}

/// Where a line-relative byte offset sits: inside a shaped segment or on the
/// formula box an equation piece reserves.
fn x_for_rel(p: &Painted, rel: usize) -> Pixels {
    for (x, seg, start) in &p.segs {
        let len = match seg {
            PaintedSeg::Text(s) => s.text.len(),
            PaintedSeg::Eq(_) => crate::editor::core::EQUATION.len(),
        };
        if rel >= *start && rel <= start + len {
            return match seg {
                PaintedSeg::Text(s) => *x + s.x_for_index((rel - start).min(len)),
                PaintedSeg::Eq(i) => *x + p.eqs.get(*i).map_or(px(0.), |g| px(g.adv * ((rel - start) as f32 / len as f32))),
            };
        }
    }
    p.segs
        .last()
        .map(|(x, seg, _)| {
            *x + match seg {
                PaintedSeg::Text(s) => s.width,
                PaintedSeg::Eq(i) => p.eqs.get(*i).map_or(px(0.), |g| px(g.adv)),
            }
        })
        .unwrap_or(px(0.))
}

/// 两端对齐: split a line into pieces — one per CJK char, per space, per Latin
/// word — so the gap between pieces can fill the column.
fn justify_pieces(segs: Vec<Seg>) -> Vec<Seg> {
    let mut out = vec![];
    for seg in segs {
        let text = seg.rich.text.clone();
        let mut start = 0usize;
        let mut word_start = 0usize;
        let mut in_word = false;
        let flush = |a: usize, b: usize, out: &mut Vec<Seg>| {
            if b > a {
                let rich = slice_rich(&seg.rich, a..b);
                out.push(Seg { rel_start: seg.rel_start + a, rel_end: seg.rel_start + b, size: seg.size, vert: seg.vert, rich });
            }
        };
        for (i, ch) in text.char_indices() {
            let is_word = ch.is_ascii_alphanumeric() || ch == '\'' || ch == '-' || ch == '_';
            if is_word {
                if !in_word {
                    flush(start, i, &mut out);
                    word_start = i;
                    in_word = true;
                }
                start = i + ch.len_utf8();
                continue;
            }
            if in_word {
                flush(word_start, start, &mut out);
                in_word = false;
            }
            if i > start {
                flush(start, i, &mut out);
            }
            flush(i, i + ch.len_utf8(), &mut out);
            start = i + ch.len_utf8();
        }
        if in_word {
            flush(word_start, start, &mut out);
        }
        flush(start, text.len(), &mut out);
    }
    out
}

/// One text line: selection highlight, the shaped glyphs, equations and the
/// caret. Equations (`inline = <latex>`) paint through `equations::eq_geom`,
/// the same KaTeX geometry the note editor's `TextLines` uses.
fn paint_line(view: &WriterView, block: &Block, line: &Line, placed: &Placed, first: bool, last: bool, zoom: f32) -> AnyElement {
    let style = placed.style;
    let lh = px((line.h_or(style.line) * zoom).max(1.));
    let justify = placed.align == crate::model::Align::Justify && !last;
    let mut raw = line_segments(block, line, &style, zoom);
    if justify {
        raw = justify_pieces(raw);
    }
    // Split each segment at inline objects: equations become their own
    // piece, note markers (task-30) become a superscript label piece.
    let mut pieces: Vec<(Seg, Option<(String, u32)>)> = vec![];
    {
        let mut no = view.eq_nos.get(&block.id).copied().unwrap_or(0);
        let mut foot_no = view.note_nos.get(&block.id).copied().unwrap_or(1);
        for seg in raw {
            // (rel ix in seg.rich, eq src | note label) — byte order.
            let mut objs: Vec<(usize, Result<String, String>)> = equations::eq_spans(&seg.rich).into_iter().map(|(ix, src)| (ix, Ok(src))).collect();
            for (ix, end, _) in crate::writer::notes::note_spans(&seg.rich) {
                objs.push((ix, Err(crate::writer::notes::label(end, foot_no))));
                if !end {
                    foot_no += 1;
                }
            }
            objs.sort_by_key(|(ix, _)| *ix);
            if objs.is_empty() {
                pieces.push((seg, None));
                continue;
            }
            let mut cur = seg.rel_start;
            for (ix, obj) in objs {
                let cl = seg.rich.text[ix..].chars().next().map_or(3, |c| c.len_utf8());
                if ix > cur - seg.rel_start {
                    let rich = slice_rich(&seg.rich, cur - seg.rel_start..ix);
                    pieces.push((Seg { rel_start: cur, rel_end: seg.rel_start + ix, size: seg.size, vert: seg.vert, rich }, None));
                }
                match obj {
                    Ok(src) => {
                        let rich = slice_rich(&seg.rich, ix..ix + cl);
                        let count = crate::editor::math::numbers_in(&src);
                        pieces.push((Seg { rel_start: seg.rel_start + ix, rel_end: seg.rel_start + ix + cl, size: seg.size, vert: seg.vert, rich }, Some((src, no))));
                        no += count;
                    }
                    Err(label) => {
                        // Superscript marker shaped as text in place of the
                        // U+FFFC (same paint path as the cell notes).
                        let mut m = seg.rich.marks_at(ix);
                        m.inline = None;
                        m.vert = Some(crate::model::Vert::Superscript);
                        let mut rich = RichText::default();
                        rich.push(&label, m);
                        pieces.push((Seg { rel_start: seg.rel_start + ix, rel_end: seg.rel_start + ix + cl, size: seg.size, vert: Some(crate::model::Vert::Superscript), rich }, None));
                    }
                }
                cur = seg.rel_start + ix + cl;
            }
            if cur < seg.rel_end {
                let rich = slice_rich(&seg.rich, cur - seg.rel_start..seg.rel_end - seg.rel_start);
                pieces.push((Seg { rel_start: cur, rel_end: seg.rel_end, size: seg.size, vert: seg.vert, rich }, None));
            }
        }
    }
    let segments: Vec<(Seg, Option<(String, u32)>, TextSpec, SharedString, Vec<TextRun>)> = pieces
        .into_iter()
        .map(|(seg, eq)| {
            let spec = spec_for(&RunStyle { size: seg.size / zoom.max(0.01), ..style }, zoom);
            let runs = if eq.is_some() { vec![] } else { build_runs(&seg.rich, &spec, None, None) };
            let text: SharedString = seg.rich.text.clone().into();
            (seg, eq, spec, text, runs)
        })
        .collect();
    let verts: Vec<Option<crate::model::Vert>> = segments.iter().map(|(seg, _, _, _, _)| seg.vert).collect();
    // 编辑标记 (M6): ¶ on the paragraph's last line, · for spaces, → for tabs.
    let marks = view.format_marks;
    let pilcrow_runs = if marks && last {
        Some(build_runs(&RichText::plain("\u{b6}"), &spec_for(&style, zoom), None, None))
    } else {
        None
    };
    // Per-piece sizes for the equation middle (the paint closure can't borrow
    // `segments` — prepaint already moved it).
    let sizes: Vec<f32> = segments.iter().map(|(seg, ..)| seg.size).collect();
    // 首行缩进 shifts only the first line of the paragraph.
    let extra = if first { px(placed.indent_first * zoom) } else { px(0.) };
    let selection = view.selection_in(block.id, line);
    let caret = view.caret_in(block.id, line);
    let align = placed.align;
    let hit = view.line_hits.clone();
    let block_id = block.id;
    let start = line.start;
    let line_end = line.end;
    canvas(
        move |bounds, window, _cx| {
            let row_w = (f32::from(bounds.size.width) - f32::from(extra)).max(8.);
            let mut shaped_segs = vec![];
            let mut eqs: Vec<Rc<equations::EqGeom>> = vec![];
            let mut hit_segs = vec![];
            let mut x = px(0.);
            for (seg, eq, spec, text, runs) in &segments {
                if let Some((src, no)) = eq {
                    // The formula's advance: hit-testing sees a 3-byte run so
                    // a click lands at its start or end.
                    let geom = Rc::new(equations::eq_geom(seg.rel_start, src, crate::editor::math::FONT_PX * zoom, row_w, spec.color, *no, window));
                    let adv = px(geom.adv);
                    hit_segs.push(HitSeg { rel_start: seg.rel_start, x, width: adv, size: px(spec.size), text: text.clone(), runs: vec![TextRun { len: text.len(), font: font(crate::editor_theme::body_font()), color: spec.color, background_color: None, underline: None, strikethrough: None }] });
                    shaped_segs.push((x, PaintedSeg::Eq(eqs.len()), seg.rel_start));
                    x += adv;
                    eqs.push(geom);
                    continue;
                }
                let shaped = window.text_system().shape_line(text.clone(), px(spec.size), runs, None);
                hit_segs.push(HitSeg { rel_start: seg.rel_start, x, width: shaped.width, size: px(spec.size), text: text.clone(), runs: runs.clone() });
                x += shaped.width;
                shaped_segs.push((x - shaped.width, PaintedSeg::Text(shaped), seg.rel_start));
            }
            let mut total_w = x;
            if justify && shaped_segs.len() > 1 {
                // Word's justify: the line fills the column, gaps equal.
                let gap = px((row_w - f32::from(total_w)) / (shaped_segs.len() - 1) as f32);
                let mut cx0 = px(0.);
                let n = shaped_segs.len();
                for i in 0..n {
                    shaped_segs[i].0 = cx0;
                    let w = hit_segs[i].width;
                    cx0 += w + if i + 1 < n { gap } else { px(0.) };
                }
                for i in 0..n {
                    hit_segs[i].x = shaped_segs[i].0;
                }
                total_w = px(row_w);
            }
            let pilcrow = pilcrow_runs.as_ref().map(|runs| window.text_system().shape_line("\u{b6}".into(), px(11. * zoom), runs, None));
            hit.borrow_mut().push(LineHit { block: block_id, start, end: line_end, bounds, segs: hit_segs });
            Painted { segs: shaped_segs, eqs, total_w, selection, caret, pilcrow }
        },
        move |bounds, painted, window, cx| {
            let room = (bounds.size.width - extra).max(px(0.));
            let dx = extra + match align {
                crate::model::Align::Center => ((room - painted.total_w) / 2.).max(px(0.)),
                crate::model::Align::Right => (room - painted.total_w).max(px(0.)),
                crate::model::Align::Left | crate::model::Align::Justify => px(0.),
            };
            // Equations show their own selected background instead
            // (`.equation-leaf ::selection` is transparent).
            if let Some((a, b)) = painted.selection {
                let mut parts = vec![];
                let mut cur = a;
                let mut ixs: Vec<usize> = painted.eqs.iter().map(|g| g.ix).collect();
                ixs.sort_unstable();
                for ix in ixs.iter().filter(|ix| a <= **ix && **ix < b) {
                    if cur < *ix {
                        parts.push(cur..*ix);
                    }
                    cur = ix + 3;
                }
                if cur < b || parts.is_empty() && cur == a {
                    parts.push(cur..b);
                }
                for r in parts {
                    let x0 = x_for_rel(&painted, r.start);
                    let x1 = x_for_rel(&painted, r.end);
                    let w = (x1 - x0).max(px(1.));
                    window.paint_quad(fill(Bounds::new(point(bounds.left() + dx + x0, bounds.top()), size(w, lh)), Theme::selection()));
                }
            }
            for (i, (x, seg, _start)) in painted.segs.iter().enumerate() {
                let PaintedSeg::Text(shaped) = seg else { continue };
                let vert_dy = match verts.get(i).copied().flatten() {
                    Some(crate::model::Vert::Superscript) => -lh * 0.32,
                    Some(crate::model::Vert::Subscript) => lh * 0.22,
                    None => px(0.),
                };
                let top = bounds.top() + ((lh - shaped.ascent - shaped.descent).max(px(0.))) / 2. + vert_dy;
                let _ = shaped.paint(point(bounds.left() + dx + *x, top), shaped.ascent + shaped.descent, window, cx);
            }
            // The line's baseline approximated from its text runs: the box's
            // vertical centre sits EQ_MIDDLE·fs above it (the same
            // `vertical-align: middle` the note editor measures with).
            let (mut asc, mut desc) = (0f32, 0f32);
            for (_, seg, _) in &painted.segs {
                if let PaintedSeg::Text(s) = seg {
                    asc = asc.max(f32::from(s.ascent));
                    desc = desc.max(f32::from(s.descent));
                }
            }
            if asc == 0. {
                (asc, desc) = (f32::from(lh) * 0.75, f32::from(lh) * 0.25);
            }
            for (i, (x, seg, start)) in painted.segs.iter().enumerate() {
                let PaintedSeg::Eq(j) = seg else { continue };
                let Some(geom) = painted.eqs.get(*j) else { continue };
                let fs = sizes.get(i).copied().unwrap_or(18. * zoom);
                let base = bounds.top() + px(((f32::from(lh) - asc - desc).max(0.)) / 2. + asc);
                let mid = point(bounds.left() + dx + *x, base - px(0.375 * fs));
                let selected = painted.selection.is_some_and(|(a, b)| a <= *start && *start + 3 <= b);
                equations::paint_eq(geom, mid, selected, window, cx);
            }
            if marks {
                let mark = Theme::text_caption();
                for (x, seg, _start) in &painted.segs {
                    let PaintedSeg::Text(shaped) = seg else { continue };
                    for (ci, ch) in shaped.text.char_indices() {
                        let sx = *x + shaped.x_for_index(ci);
                        match ch {
                            ' ' => {
                                let dot = Bounds::new(point(bounds.left() + dx + sx + px(1.5), bounds.top() + lh / 2.), size(px(1.5), px(1.5)));
                                window.paint_quad(fill(dot, mark));
                            }
                            '\t' => {
                                let mid = bounds.top() + lh / 2.;
                                window.paint_quad(fill(Bounds::new(point(bounds.left() + dx + sx + px(1.), mid), size(px(8.), px(1.))), mark));
                                window.paint_quad(fill(Bounds::new(point(bounds.left() + dx + sx + px(7.), mid - px(2.)), size(px(3.), px(3.))), mark));
                            }
                            _ => {}
                        }
                    }
                }
                if let Some(p) = &painted.pilcrow {
                    let x = dx + painted.total_w + px(2.);
                    let top = bounds.top() + ((lh - p.ascent - p.descent).max(px(0.))) / 2.;
                    let _ = p.paint(point(bounds.left() + x, top), p.ascent + p.descent, window, cx);
                }
            }
            if let Some(off) = painted.caret {
                let x = x_for_rel(&painted, off);
                window.paint_quad(fill(Bounds::new(point(bounds.left() + dx + x, bounds.top()), size(px(1.5), lh)), Theme::caret()).corner_radii(px(1.)));
            }
        },
    )
    .flex_none()
    .h(lh)
    .w_full()
    .into_any_element()
}

/// A table cell's content: text plus inline 公式 (`U+FFFC` runs). A cell that is
/// just one formula renders it at the cell's size; a formula in mixed text gets
/// its own row (flex-wrap), so it is never clipped mid-glyph.
fn cell_rich(cell: &crate::model::TableCell, width: f32, height: f32, zoom: f32) -> AnyElement {
    let mut col = div().flex().flex_col().gap(px(1. * zoom)).w_full();
    for b in &cell.blocks {
        let spans: Vec<(std::ops::Range<usize>, Option<String>)> = b
            .text
            .spans()
            .map(|(r, m)| {
                let src = match m.inline.as_ref().map(|i| &i.kind) {
                    Some(crate::model::InlineKind::Equation(src)) => Some(src.clone()),
                    _ => None,
                };
                (r, src)
            })
            .collect();
        let formulas = spans.iter().filter(|(_, s)| s.is_some()).count();
        let has_text = spans.iter().any(|(r, s)| s.is_none() && !b.text.text[r.clone()].trim().is_empty());
        if formulas == 1 && !has_text
            && let Some((_, Some(src))) = spans.iter().find(|(_, s)| s.is_some())
        {
            let display = crate::editor::math::is_block(src);
            let h = if display { height.max(28. * zoom) } else { (layout::BODY_LINE) * zoom };
            // A block formula's box spans the whole row; inside a cell we lay
            // it out as an inline box (natural width) so it can be shrunk to
            // the cell's width instead of overflowing it.
            let src = if display { cell_eq_source(src) } else { src.clone() };
            col = col.child(eq_canvas(src, width, h, display, zoom));
            continue;
        }
        let mut row = div().flex().flex_wrap().items_center().w_full();
        for (range, src) in &spans {
            match src {
                Some(src) => row = row.child(eq_canvas(src.clone(), width, (layout::BODY_LINE) * zoom, false, zoom)),
                None => {
                    let slice = &b.text.text[range.clone()];
                    if !slice.is_empty() {
                        row = row.child(slice.to_string());
                    }
                }
            }
        }
        col = col.child(row);
    }
    col.into_any_element()
}

/// Strip a `\begin{equation}…\end{equation}` (or split/align/…) wrapper so a
/// display formula can be laid out inline (natural width) inside a cell.
fn cell_eq_source(src: &str) -> String {
    let s = src.trim();
    for env in ["equation", "split", "align", "gather", "alignat", "CD"] {
        let open = format!("\\begin{{{env}}}");
        let close = format!("\\end{{{env}}}");
        if let Some(rest) = s.strip_prefix(&open)
            && let Some(inner) = rest.strip_suffix(&close)
        {
            return inner.trim().to_string();
        }
    }
    s.to_string()
}

/// `Some(true)` when the cell holds a display formula, `Some(false)` for an
/// inline one, `None` for plain text.
fn cell_eq_display(cell: &crate::model::TableCell) -> Option<bool> {
    for b in &cell.blocks {
        for (_, m) in b.text.spans() {
            if let Some(crate::model::InlineKind::Equation(src)) = m.inline.as_ref().map(|i| &i.kind) {
                return Some(crate::editor::math::is_block(src));
            }
        }
    }
    None
}

struct CellEq {
    geom: equations::EqGeom,
}

/// One formula inside a cell: laid out during paint prepaint (needs the window's
/// text system) and painted at `bounds.origin`; the cell's `overflow_hidden`
/// clips a display formula taller than the cell.
fn eq_canvas(src: String, width: f32, h: f32, _display: bool, zoom: f32) -> AnyElement {
    let font_px = crate::editor::math::FONT_PX * zoom;
    let row_w = width.max(8.);
    canvas(
        move |_bounds, window, _| {
            let color = Theme::text();
            // Fit the formula inside the cell: shrink the type until its box fits
            // (cell 内公式的"限宽缩排").
            let mut f = font_px;
            let mut geom = equations::eq_geom(0, &src, f, row_w, color, 0, window);
            let mut tries = 0;
            while geom.view[2] > row_w && tries < 6 {
                f *= 0.82;
                geom = equations::eq_geom(0, &src, f, row_w, color, 0, window);
                tries += 1;
            }
            CellEq { geom }
        },
        move |bounds, painted, window, cx| {
            // Centre the formula's box in the cell (its `view` rect can start
            // above the baseline; a cell clip must never cut the numerator).
            let box_h = painted.geom.view[3].max(1.);
            let avail = h.max(box_h);
            let dy = px((avail - box_h) / 2. - painted.geom.view[1]);
            equations::paint_eq(&painted.geom, point(bounds.left(), bounds.top() + dy), false, window, cx);
        },
    )
    .flex_none()
    .w(px(width.max(8.)))
    .h(px(h.max(8.)))
    .into_any_element()
}

fn paint_atomic(view: &WriterView, block: &Block, placed: &Placed, zoom: f32, cx: &mut Context<WriterView>) -> AnyElement {
    let w = view.pages.content_w - placed.x;
    match &block.kind {
        BlockKind::Divider => div()
            .w_full()
            .h(px(placed.h * zoom))
            .flex()
            .items_center()
            .child(div().w_full().h(px(1.)).bg(Theme::line_border()))
            .into_any_element(),
        BlockKind::Table(t) => {
            let avail = (view.pages.content_w - placed.x).max(20.) * zoom;
            let total: f32 = t.col_widths.iter().sum::<f32>().max(1.);
            let sel = view.cell_selection(block.id);
            let mut table = div().w_full().flex().flex_col();
            for (r, row) in t.rows.iter().enumerate() {
                let mut tr = div().flex().w_full();
                for (c, cell) in row.iter().enumerate() {
                    if cell.is_covered() {
                        continue;
                    }
                    let span = cell.colspan.max(1) as usize;
                    let span_w: f32 = t.col_widths.iter().skip(c).take(span).sum();
                    let w = (avail * span_w / total).max(8.);
                    let base = match cell_eq_display(cell) {
                        Some(true) => 56.,
                        Some(false) => 38.,
                        None => 26.,
                    };
                    let h = base * zoom * cell.rowspan.max(1) as f32;
                    let selected = sel.is_some_and(|(r0, c0, r1, c1)| r >= r0 && r <= r1 && c >= c0 && c <= c1);
                    let header = r < t.header_rows || (t.header_col && c == 0);
                    let fill = cell.bg.as_ref().and_then(|n| theme::block_bg(&n.0)).or(header.then(Theme::table_header));
                    let line = cell.border.as_ref().and_then(|n| theme::callout_border_swatch(&n.0)).unwrap_or_else(Theme::line_border);
                    let content = cell_rich(cell, w, h, zoom);
                    let hits = view.cell_hits.clone();
                    let (table_id, rr, cc) = (block.id, r, c);
                    let last_col = c + span >= t.ncols();
                    tr = tr.child(
                        div()
                            .relative()
                            .flex_none()
                            .w(px(w))
                            .h(px(h))
                            .border_1()
                            .border_color(line)
                            .flex()
                            .flex_col()
                            .map(|d| match cell.valign.as_deref() {
                                Some("middle") | Some("center") => d.justify_center(),
                                Some("bottom") => d.justify_end(),
                                _ => d,
                            })
                            .when(header, |d| d.font_weight(FontWeight::BOLD))
                            .when_some(fill, |d, c| d.bg(c))
                            .when(selected, |d| d.bg(Theme::selection()))
                            .px(px(5. * zoom))
                            .py(px(2. * zoom))
                            .overflow_hidden()
                            .text_size(px(layout::BODY_SIZE * zoom))
                            .line_height(px((layout::BODY_LINE - 4.) * zoom))
                            .child(content)
                            .child(
                                canvas(
                                    move |bounds, _, _| hits.borrow_mut().push(CellHit { table: table_id, row: rr, col: cc, bounds, last_col }),
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            ),
                    );
                }
                table = table.child(tr);
            }
            table.into_any_element()
        }
        // M4-image: the real bitmap through the shared picture cache.
        BlockKind::Image { .. } => images::image_el(view, block, placed, w - placed.indent_right.max(0.), zoom, cx),
        BlockKind::Raw { tag, .. } if tag == "toc" => {
            let mut list = div().w_full().flex().flex_col().py(px(4. * zoom));
            if view.toc.is_empty() {
                list = list.child(
                    div()
                        .h(px(20. * zoom))
                        .text_size(px(11. * zoom))
                        .text_color(Theme::text_caption())
                        .child(crate::settings::text("目录（无标题）")),
                );
            }
            for (i, entry) in view.toc.iter().enumerate() {
                let page = entry.page;
                let indent = (entry.level.saturating_sub(1)) as f32 * 16. * zoom;
                list = list.child(
                    div()
                        .id(SharedString::from(format!("toc-{}-{i}", placed.id.0)))
                        .h(px(22. * zoom))
                        .ml(px(indent))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::fill_hover()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px((12. + if entry.level == 1 { 0. } else { -1. }) * zoom))
                                .child(entry.text.clone()),
                        )
                        .child(div().flex_none().text_size(px(11. * zoom)).text_color(Theme::text_caption()).child(page.to_string()))
                        .on_click(cx.listener(move |this, _, _, cx| this.goto_page(page.saturating_sub(1), cx))),
                );
            }
            list.into_any_element()
        }
        // task-34: double-clicking the section marker opens 页面设置 seeded
        // with this section's PageSetup (the result routes to
        // `set_section_page` via `sect_edit`).
        BlockKind::Section { .. } => {
            let sect_id = block.id;
            div()
                .w(px(w * zoom))
                .h(px(placed.h * zoom))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11. * zoom))
                .text_color(Theme::text_caption())
                .cursor_pointer()
                .child(crate::settings::text("分节符（下一页）"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, ev: &MouseDownEvent, _window, cx| {
                        if ev.click_count == 2 {
                            cx.stop_propagation();
                            v.open_section_setup(sect_id, _window, cx);
                        }
                    }),
                )
                .into_any_element()
        }
        // task-35: a text box — bordered box with its body; double-click
        // edits the body (and later geometry) via the shared text dialog.
        BlockKind::TextBox(t) => {
            let id = block.id;
            let bw = (t.w.unwrap_or(200.).min(w)) * zoom;
            let fill = t.fill.as_ref().and_then(|c| box_color(&c.0));
            let edge = t.stroke.as_ref().and_then(|c| box_color(&c.0)).unwrap_or_else(Theme::line_border);
            let mut box_ = div()
                .w(px(bw))
                .h(px(placed.h * zoom))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .cursor_pointer()
                .text_size(px(11. * zoom))
                .text_color(Theme::text());
            match t.shape {
                crate::model::BoxShape::Line => {
                    // 直线形状: a stroked line across the box's width.
                    box_ = box_.child(div().w_full().h(px((t.stroke_w.max(1.) * zoom).max(1.))).bg(edge));
                }
                _ => {
                    let mut inner = div()
                        .flex_1()
                        .h_full()
                        .px(px(8. * zoom))
                        .py(px(4. * zoom))
                        .whitespace_nowrap()
                        .overflow_hidden();
                    if let Some(f) = fill {
                        inner = inner.bg(f);
                    }
                    let bw_px = t.stroke_w.max(0.) * zoom;
                    if bw_px > 0. {
                        inner = inner.border(px(bw_px)).border_color(edge);
                    }
                    if t.shape == crate::model::BoxShape::Ellipse {
                        inner = inner.rounded_full();
                    } else {
                        inner = inner.rounded(px(2.));
                    }
                    if t.shape == crate::model::BoxShape::Arrow {
                        inner = inner.child("➜ ");
                    }
                    inner = inner.child(block.text.plain_text());
                    box_ = box_.child(inner);
                }
            }
            box_.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, ev: &MouseDownEvent, _window, cx| {
                        if ev.click_count == 2 {
                            cx.stop_propagation();
                            v.open_textbox_edit(id, _window, cx);
                        }
                    }),
                )
                .into_any_element()
        }
        _ => div()
            .w(px(w * zoom))
            .h(px(placed.h * zoom))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11. * zoom))
            .text_color(Theme::text_caption())
            .child(if matches!(block.kind, BlockKind::PageBreak) { crate::settings::text("分页符") } else { "—" })
            .into_any_element(),
    }
}

/// A text box's stored color: `#rrggbb` reads hex, anything else a theme
/// palette name (callout fill works for both token sets).
fn box_color(s: &str) -> Option<Hsla> {
    let h = s.strip_prefix('#').unwrap_or(s);
    if h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        return u32::from_str_radix(h, 16).ok().map(crate::theme::c);
    }
    crate::editor_theme::callout_bg(s)
}

/// One sheet, its header/footer and everything placed on it.
pub fn paint_page(view: &WriterView, page: &layout::Page, number: usize, total: usize, zoom: f32, cx: &mut Context<WriterView>) -> AnyElement {
    let (page_w, page_h) = view.setup.size_px();
    let m = view.setup.margins;
    let mut sheet = div().relative().flex_none().w(px(page_w * zoom)).h(px(page_h * zoom)).bg(white()).shadow(theme::shadow_panel());

    let title_page_blank = view.setup.title_page && number == 1;
    let editing = |footer: bool| view.hf_edit == Some(crate::writer::HfEdit { page: number - 1, footer });
    if !title_page_blank {
        // M9: `text` may carry \n — paint one element per line and let the
        // band grow by line count (the footer grows upward).
        let header_lines = view.setup.header.render_lines(number, total);
        if editing(false) {
            let lines = view.setup.header.text.split('\n').count().max(1) as f32;
            let raw = if view.setup.header.text.is_empty() { "页眉…".to_string() } else { view.setup.header.text.clone() };
            sheet = sheet.child(
                div()
                    .absolute()
                    .top(px((m.header - 4.) * zoom))
                    .left(px(m.left * zoom))
                    .right(px(m.right * zoom))
                    .h(px(lines * 16. * zoom + 4. * zoom))
                    .px(px(4. * zoom))
                    .rounded(px(2.))
                    .bg(theme::light(Theme::selection))
                    .border_1()
                    .border_color(Theme::caret())
                    .text_size(px(10. * zoom))
                    .line_height(px(16. * zoom))
                    .text_color(Theme::text())
                    .children(raw.split('\n').map(|s| s.to_string())),
            );
        } else if !header_lines.iter().all(|l| l.is_empty()) {
            sheet = sheet.child(
                div()
                    .absolute()
                    .top(px(m.header * zoom))
                    .left(px(m.left * zoom))
                    .right(px(m.right * zoom))
                    .text_size(px(10. * zoom))
                    .line_height(px(14. * zoom))
                    .text_color(Theme::text_caption())
                    .children(header_lines),
            );
        }
        let footer_lines = view.setup.footer.render_lines(number, total);
        let footer_n = footer_lines.len() as f32;
        if editing(true) {
            let lines = view.setup.footer.text.split('\n').count().max(1) as f32;
            let raw = if view.setup.footer.text.is_empty() { "页脚…".to_string() } else { view.setup.footer.text.clone() };
            sheet = sheet.child(
                div()
                    .absolute()
                    .top(px((page_h - m.footer - 4. - (lines - 1.) * 16.) * zoom))
                    .left(px(m.left * zoom))
                    .right(px(m.right * zoom))
                    .h(px(lines * 16. * zoom + 4. * zoom))
                    .px(px(4. * zoom))
                    .rounded(px(2.))
                    .bg(theme::light(Theme::selection))
                    .border_1()
                    .border_color(Theme::caret())
                    .text_size(px(10. * zoom))
                    .line_height(px(16. * zoom))
                    .text_color(Theme::text())
                    .text_center()
                    .children(raw.split('\n').map(|s| s.to_string())),
            );
        } else if !footer_lines.iter().all(|l| l.is_empty()) {
            sheet = sheet.child(
                div()
                    .absolute()
                    .top(px((page_h - m.footer - 12. - (footer_n - 1.) * 14.) * zoom))
                    .left(px(m.left * zoom))
                    .right(px(m.right * zoom))
                    .text_size(px(10. * zoom))
                    .line_height(px(14. * zoom))
                    .text_color(Theme::text_caption())
                    .text_center()
                    .children(footer_lines),
            );
        }
    }

    let paint_placed = |view: &WriterView, placed: &layout::Placed, sheet: Div, zoom: f32, cx: &mut Context<WriterView>| {
        let Some(block) = find_block(&view.core.doc, placed.id) else { return sheet };
        let mut col = div()
            .absolute()
            .left(px((m.left + placed.x) * zoom))
            .top(px((m.top + placed.y) * zoom))
            .w(px((view.pages.content_w - placed.x - placed.indent_right.max(0.)).max(8.) * zoom));
        if placed.atomic {
            col = col.child(paint_atomic(view, block, placed, zoom, cx));
        } else {
            let mut row = div().flex().items_start().w_full();
            if let Some(marker) = &placed.marker {
                row = row.child(
                    div()
                        .flex_none()
                        .w(px(layout::MARKER_W * zoom))
                        .text_size(px(placed.style.size * zoom))
                        .line_height(px(placed.style.line * zoom))
                        .text_color(Theme::text())
                        .child(marker.clone()),
                );
            }
            let mut lines = div().flex().flex_col().flex_1().min_w_0();
            for (i, line) in placed.lines.iter().enumerate() {
                lines = lines.child(paint_line(view, block, line, placed, i == 0, i + 1 == placed.lines.len(), zoom));
            }
            col = col.child(row.child(lines));
        }
        sheet.child(col)
    };

    // task-30 环绕: 衬于文字下方 floats paint under the content, everything
    // else on top of it.
    let mut floats: Vec<&layout::Placed> = vec![];
    for band in &page.bands {
        for placed in &band.placements {
            if placed.overlay
                && find_block(&view.core.doc, placed.id).is_some_and(|b| matches!(b.kind, BlockKind::Image { wrap: Some(crate::model::ImageWrap::Behind), .. }))
            {
                sheet = paint_placed(view, placed, sheet, zoom, cx);
            } else if placed.overlay {
                floats.push(placed);
            } else {
                sheet = paint_placed(view, placed, sheet, zoom, cx);
            }
        }
    }
    for placed in floats {
        sheet = paint_placed(view, placed, sheet, zoom, cx);
    }

    // task-30 脚注: the page rail — a thin rule over the note bodies of every
    // footnote ref on this sheet (document-order numbers like the markers).
    let mut notes: Vec<(u32, crate::editor::core::Pos, String)> = vec![];
    for band in &page.bands {
        for placed in &band.placements {
            let Some(block) = find_block(&view.core.doc, placed.id) else { continue };
            let mut n = view.note_nos.get(&block.id).copied().unwrap_or(1);
            for (off, end, body) in crate::writer::notes::note_spans(&block.text) {
                if !end {
                    notes.push((n, crate::editor::core::Pos::new(block.id, off), body));
                    n += 1;
                }
            }
        }
    }
    if !notes.is_empty() {
        let rail_h = (18. + notes.len() as f32 * 16.).min(m.bottom * 0.6);
        let mut rows = div().flex().flex_col().gap(px(1. * zoom));
        for (no, n_pos, body) in notes.iter().take(6) {
            let n_pos = *n_pos;
            let line = format!("{no} {}", if body.is_empty() { "…" } else { body.as_str() });
            // task-34: a rail row click selects the marker; double-click
            // edits the note body in place (EditComment dialog).
            rows = rows.child(
                div()
                    .h(px(16. * zoom))
                    .w_full()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(10.5 * zoom))
                    .line_height(px(14. * zoom))
                    .text_color(Theme::text())
                    .cursor_pointer()
                    .child(line)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if ev.click_count == 2 {
                                v.open_note_edit(n_pos, window, cx);
                            } else {
                                v.core.sel = crate::editor::core::Selection::caret(n_pos);
                                v.core.reveal_caret();
                                v.autoscroll_pending = true;
                                cx.notify();
                            }
                        }),
                    ),
            );
        }
        sheet = sheet.child(
            div()
                .absolute()
                .left(px(m.left * zoom))
                .w(px((page_w - m.left - m.right) * zoom))
                .top(px((page_h - m.bottom * 0.9) * zoom))
                .h(px(rail_h * zoom))
                .child(div().h(px(1.)).w(px(120. * zoom)).bg(Theme::line_border()))
                .child(rows),
        );
    }
    sheet.into_any_element()
}

/// The scrollable stack of sheets.
pub fn render_pages(view: &WriterView, zoom: f32, cx: &mut Context<WriterView>) -> AnyElement {
    let total = view.pages.len().max(1);
    let mut stack = div().flex().flex_col().items_center().gap(px(PAGE_GAP)).py(px(22.)).w_full();
    for (i, page) in view.pages.pages.iter().enumerate() {
        stack = stack.child(paint_page(view, page, i + 1, total, zoom, cx));
    }
    stack.into_any_element()
}

/// Page-area background: the grey desk the sheets sit on.
pub fn desk() -> Hsla {
    crate::theme::c(craft::N200)
}

/// The status bar's fields.
pub fn status_text(view: &WriterView) -> Vec<String> {
    let doc = &view.core.doc;
    let words = crate::docinfo::word_count(&doc.blocks.iter().map(|b| b.text.plain_text()).collect::<Vec<_>>().join(""));
    let page = view.current_page();
    vec![
        format!("页码: {}/{}", page.max(1), view.pages.len().max(1)),
        format!("字数: {words}"),
        "DocxXML".into(),
        if view.path.is_some() { "尚未保存".into() } else { crate::settings::text("尚未保存为文件").to_string() },
        crate::settings::text("中文(中国)").to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::cell_eq_source;

    #[test]
    fn cell_formula_unwraps_display_environments() {
        assert_eq!(cell_eq_source("x^2"), "x^2");
        assert_eq!(cell_eq_source(r"\begin{equation}E=mc^2\end{equation}"), "E=mc^2");
        assert_eq!(cell_eq_source(r"\begin{align}a&=b\\c&=d\end{align}"), r"a&=b\\c&=d");
        // An unbalanced wrapper is left alone (still renders, just as a block).
        assert_eq!(cell_eq_source(r"\begin{equation}x"), r"\begin{equation}x");
    }
}
