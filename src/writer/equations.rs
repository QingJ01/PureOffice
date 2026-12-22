//! M4-equation (writer-dialogs, task-19): on-screen KaTeX for `InlineKind::
//! Equation` runs — the note editor paints them through `TextLines`' measured
//! layout, the writer needs the same maths as `layout::Line`s and canvas
//! pieces. The geometry below is a port of `editor/text.rs`'s `eq_geom` /
//! `adjust_line` / row-height logic, minus the object kinds the writer does
//! not draw inline (button/file/reminder/doc-link still shape as their U+FFFC
//! placeholder, as before).

use super::layout;
use crate::editor::{math, text::{build_runs, TextSpec, wrap_spaced}};
use crate::model::{Block, BlockId, Document, RichText};
use crate::theme::{self, Theme, craft};
use gpui::*;
use std::rc::Rc;

/// The equation box is `vertical-align: middle`: its centre sits this far
/// (in em of the paragraph font) above the baseline. Same constant as the
/// note editor.
const EQ_MIDDLE: f32 = 0.375;

/// Shaped in place of an equation's U+FFFC: same UTF-8 length, a glyph of
/// the text font (so the line's ascent is unchanged). Same as upstream.
const EQ_STAND_IN: &str = "\u{2013}";

/// Equations inside `rt`: (byte offset of each U+FFFC, LaTeX source).
pub fn eq_spans(rt: &RichText) -> Vec<(usize, String)> {
    let mut out = vec![];
    for (r, m) in rt.spans() {
        let Some(obj) = m.inline.as_ref() else { continue };
        if let Some(src) = obj.equation() {
            for (i, _) in rt.text[r.clone()].char_indices() {
                out.push((r.start + i, src.to_string()));
            }
        }
    }
    out
}

/// Equation at/around `pos`, for double-click editing — a click can land on
/// the byte right after the U+FFFC.
pub fn eq_source_at(core: &crate::editor::core::Core, pos: crate::editor::core::Pos) -> Option<(crate::editor::core::Pos, String)> {
    let t = core.text_of(pos.block)?;
    for (ix, src) in eq_spans(t) {
        if pos.offset >= ix && pos.offset <= ix + crate::editor::core::EQUATION.len() {
            return Some((crate::editor::core::Pos::new(pos.block, ix), src));
        }
    }
    None
}

/// First `katexEqnNo` per block, in document order — paint mirrors the order
/// `measure` sees (`chunks` walks the same flattened rows).
pub fn eq_numbers(doc: &Document) -> rustc_hash::FxHashMap<BlockId, u32> {
    fn walk(blocks: &[Block], map: &mut rustc_hash::FxHashMap<BlockId, u32>, n: &mut u32) {
        for b in blocks {
            let eqs = eq_spans(&b.text);
            if !eqs.is_empty() {
                map.insert(b.id, *n);
                for (_, src) in &eqs {
                    *n += math::numbers_in(src);
                }
            }
            if let crate::model::BlockKind::Table(t) = &b.kind {
                for row in &t.rows {
                    for cell in row {
                        walk(&cell.blocks, map, n);
                    }
                }
            }
            walk(&b.children, map, n);
        }
    }
    let mut map = rustc_hash::FxHashMap::default();
    walk(&doc.blocks, &mut map, &mut 0);
    map
}

// ------------------------------------------------------------- geometry

/// An equation's box inside its line — port of `editor/text.rs`'s `EqGeom`
/// (coordinates relative to the box's left edge and vertical centre).
pub struct EqGeom {
    /// Byte offset of its U+FFFC (relative to whatever the caller keys on).
    pub ix: usize,
    pub display: bool,
    /// Advance in the line (`.editor-kit-equation-block`, padding 0 1px).
    pub adv: f32,
    /// Layout height (a `transform: scale` shrink keeps it).
    pub box_h: f32,
    /// The view: x, y, w, h (radius 4, selected background).
    pub view: [f32; 4],
    /// Empty or invalid: `.placeholder` background.
    pub placeholder: bool,
    body: EqBody,
}

enum EqBody {
    /// Baseline origins of the formula and its `\tag`.
    Math { math: Rc<math::Math>, at: [f32; 2], tag_at: Option<[f32; 2]> },
    /// 添加 LaTeX 公式 / 无效公式 (with the warning icon's top-left).
    Text { line: ShapedLine, at: [f32; 2], icon: Option<[f32; 2]> },
}

/// Lay an equation out like the note editor does: display mode takes the
/// whole row and centres; inline gets `min-width: 16px` and the strut
/// baseline metrics. Verbatim port of `text.rs::eq_geom`.
pub fn eq_geom(ix: usize, src: &str, font_px: f32, row_w: f32, color: Hsla, eqno: u32, window: &mut Window) -> EqGeom {
    let display = math::is_block(src);
    let parsed = if src.trim().is_empty() { None } else { Some(math::layout(src, display, font_px, color, eqno, window)) };
    let Some(Some(m)) = parsed else {
        // `.equation-block-placeholder` / `-error-placeholder`: 14px/20px,
        // padding 3px 8px; the error text has margin-left 4 after the icon.
        let error = parsed.is_some();
        let (label, tc) = if error { (crate::settings::text("无效公式"), Theme::text()) } else { (crate::settings::text("添加 LaTeX 公式"), Theme::text_caption()) };
        let font = Font {
            family: theme::UI_FONT.into(),
            features: FontFeatures::default(),
            fallbacks: Some(FontFallbacks::from_fonts(vec!["PingFang SC".into()])),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        };
        let run = TextRun { len: label.len(), font, color: tc, background_color: None, underline: None, strikethrough: None };
        let line = window.text_system().shape_line(label.into(), px(14.), &[run], None);
        let (asc, desc) = (f32::from(line.ascent), f32::from(line.descent));
        let icon_w = if error { 14. + 4. } else { 0. };
        let view_w = 2. + 8. + icon_w + f32::from(line.width) + 8. + 2.;
        let top = -13.;
        let baseline = top + 3. + (20. - asc - desc) / 2. + asc;
        return EqGeom {
            ix,
            display,
            adv: (view_w + 2.).min(row_w),
            box_h: 26.,
            view: [1., top, view_w, 26.],
            placeholder: true,
            body: EqBody::Text { line, at: [1. + 2. + 8. + icon_w, baseline], icon: error.then_some([1. + 2. + 8., top + 3. + 3.]) },
        };
    };
    if display {
        // `.katex-display { margin: 1em 0 }` at the view's 15px, content padding-bottom 3.
        let tag_w = m.tag.as_ref().map_or(0., |t| t.width);
        let r = row_w - 4.;
        let a = m.width + tag_w;
        let squeeze = m.tag.is_some() && r < a + tag_w;
        let d = (r / (a.max(m.width) + 1.)).min(1.);
        let view_h = 15. + m.ascent + m.depth + 15. + 3.;
        let top = -view_h / 2.;
        if d >= 1. && !squeeze {
            let base = top + 15. + m.ascent;
            return EqGeom {
                ix,
                display,
                adv: row_w,
                box_h: view_h,
                view: [1., top, row_w - 2., view_h],
                placeholder: false,
                body: EqBody::Math { at: [3. + (row_w - 6. - m.width) / 2., base], tag_at: m.tag.as_ref().map(|t| [row_w - 3. - t.width, base]), math: m },
            };
        }
        // `.overflow-numbering`: the tag follows the formula and the view
        // shrinks to fit, scaled about its left centre.
        let sm = if d < 1. { math::layout(src, true, font_px * d, color, eqno, window).unwrap_or(m.clone()) } else { m.clone() };
        let view_w = a + 4.;
        let base = (top + 15. + m.ascent) * d;
        return EqGeom {
            ix,
            display,
            adv: row_w,
            box_h: view_h,
            view: [1., top * d, view_w * d, view_h * d],
            placeholder: false,
            body: EqBody::Math { at: [1. + 2. * d, base], tag_at: sm.tag.as_ref().map(|_| [1. + 2. * d + sm.width, base]), math: sm },
        };
    }
    // Inline: `.editor-kit-equation-view { padding: 0 2px; min-width: 16px }`;
    // the katex strut is at least 16.48 / 6.59 around the baseline, plus
    // the content's 3px bottom padding.
    let asc = m.ascent.max(16.48);
    let desc = m.depth.max(6.59);
    let view_w = (m.width + 4.).max(16.);
    let view_h = asc + desc + 3.;
    let top = -view_h / 2.;
    let d = ((row_w - 4.) / (m.width + 1.)).min(1.);
    let (math, d) = if d < 1. {
        (math::layout(src, false, font_px * d, color, eqno, window).unwrap_or(m), d)
    } else {
        (m, 1.)
    };
    EqGeom {
        ix,
        display,
        adv: (view_w + 2.).min(row_w),
        box_h: view_h,
        view: [1., top * d, view_w * d, view_h * d],
        placeholder: false,
        body: EqBody::Math { at: [1. + 2. * d, (top + asc) * d], tag_at: None, math },
    }
}

/// Paint the equation; `origin` = (box left edge, the line's baseline
/// origin). The blue `Theme::block_selected()` chip replaces the text
/// selection rect, exactly like the note editor.
pub fn paint_eq(geom: &EqGeom, origin: Point<Pixels>, selected: bool, window: &mut Window, cx: &mut App) {
    let view = Bounds::new(point(origin.x + px(geom.view[0]), origin.y + px(geom.view[1])), size(px(geom.view[2]), px(geom.view[3])));
    let bg = if selected { Some(Theme::block_selected()) } else if geom.placeholder { Some(theme::c(craft::N100)) } else { None };
    if let Some(bg) = bg {
        window.paint_quad(fill(view, bg).corner_radii(px(4.)));
    }
    match &geom.body {
        EqBody::Math { math, at, tag_at } => {
            math.paint(point(origin.x + px(at[0]), origin.y + px(at[1])), window, cx);
            if let (Some(tag), Some(t)) = (&math.tag, tag_at) {
                tag.paint(point(origin.x + px(t[0]), origin.y + px(t[1])), window, cx);
            }
        }
        EqBody::Text { line, at, icon } => {
            let top = origin.y + px(at[1]) - line.ascent;
            let _ = line.paint(point(origin.x + px(at[0]), top), line.ascent + line.descent, window, cx);
            if let Some(i) = icon {
                let b = Bounds::new(point(origin.x + px(i[0]), origin.y + px(i[1])), size(px(14.), px(14.)));
                let _ = window.paint_svg(b, "editor-icons/equation-error.svg".into(), TransformationMatrix::unit(), theme::c(0xff9200), cx);
            }
        }
    }
}

impl EqGeom {
    /// The equation as PDF paint ops, `origin` as in `paint_eq` (box left
    /// edge, the line's middle). An empty formula's 添加 LaTeX 公式 prompt is
    /// an editing aid and prints nothing; 无效公式 keeps its grey chip.
    pub fn pdf_items(&self, (ox, oy): (f32, f32)) -> Vec<pureoffice_core::pdf::Item> {
        use pureoffice_core::pdf::{Item, PdfAlign, Span};
        match &self.body {
            EqBody::Math { math, at, tag_at } => {
                let mut out = math.pdf_items(ox + at[0], oy + at[1]);
                if let (Some(tag), Some(t)) = (&math.tag, tag_at) {
                    out.extend(tag.pdf_items(ox + t[0], oy + t[1]));
                }
                out
            }
            EqBody::Text { icon: None, .. } => vec![],
            EqBody::Text { line, at, .. } => {
                let ink = |c: Hsla| { let g: Rgba = c.into(); pureoffice_core::palette::rgba((g.r * 255.).round() as u8, (g.g * 255.).round() as u8, (g.b * 255.).round() as u8, g.a) };
                let (asc, desc) = (f32::from(line.ascent), f32::from(line.descent));
                let span = Span { text: line.text.to_string(), font: theme::UI_FONT.into(), size: 14., bold: false, italic: false, color: ink(Theme::text()), bg: None, underline: false, strike: false };
                vec![
                    Item::Rect { x: ox + self.view[0], y: oy + self.view[1], w: self.view[2], h: self.view[3], fill: Some(ink(theme::c(craft::N100))), stroke: None },
                    Item::Text { x: ox + at[0], y: oy + at[1] - asc, w: f32::from(line.width) + 14., align: PdfAlign::Left, line: asc + desc, spans: vec![span] },
                ]
            }
        }
    }
}

// -------------------------------------------------------------- measure

/// Break a block containing equations into `layout::Line`s with real row
/// heights: each U+FFFC is shaped as an invisible stand-in, its glyph is
/// widened to the equation's advance, `wrap_spaced` re-wraps (display
/// equations always sit on their own row), and every row's box grows to the
/// equations it holds. `None` = no equations, the caller uses plain shaping.
/// `eqno` carries the document's `katexEqnNo` counter across blocks.
pub fn measure(rt: &RichText, spec: &TextSpec, width: f32, eqno: &mut u32, window: &mut Window) -> Option<Vec<layout::Line>> {
    let spans = eq_spans(rt);
    if spans.is_empty() {
        return None;
    }
    // Stand-in glyphs, hidden by clearing their runs' colour.
    let mut rich = rt.clone();
    for (ix, _) in &spans {
        rich.text.replace_range(*ix..*ix + 3, EQ_STAND_IN);
    }
    let mut runs = build_runs(&rich, spec, None, None);
    let mut off = 0;
    for run in &mut runs {
        if spans.iter().any(|(ix, _)| *ix >= off && *ix < off + run.len) {
            run.color = transparent_black();
            run.background_color = None;
            run.underline = None;
        }
        off += run.len;
    }
    let ts = window.text_system().clone();
    let lines = ts.shape_text(rich.text.into(), px(spec.size), &runs, None, None).unwrap_or_default();
    let mut out = vec![];
    let mut start = 0usize;
    for l in &lines {
        let len = l.len();
        // Equations inside this shaped line, ix relative to the line's text.
        let geoms: Vec<EqGeom> = spans
            .iter()
            .filter(|(ix, _)| *ix >= start && *ix < start + len)
            .map(|(ix, src)| {
                let g = eq_geom(*ix - start, src, math::FONT_PX, width, spec.color, *eqno, window);
                *eqno += math::numbers_in(src);
                g
            })
            .collect();
        let (layout, marks) = widen_eq(l, &geoms.iter().collect::<Vec<_>>());
        let wraps = wrap_spaced(&l.text, &layout, px(width.max(8.)), &marks);
        // Row boundaries as byte offsets inside this shaped line.
        let mut cuts = vec![0usize];
        for b in &wraps {
            cuts.push(layout.runs[b.run_ix].glyphs[b.glyph_ix].index);
        }
        cuts.push(len);
        // Row heights: the line box grows to contain the equation boxes.
        let base = (spec.line_height - f32::from(l.unwrapped_layout.ascent) - f32::from(l.unwrapped_layout.descent)) / 2. + f32::from(l.unwrapped_layout.ascent);
        for c in cuts.windows(2) {
            let (mut top, mut bottom) = (0f32, spec.line_height);
            for e in geoms.iter().filter(|e| e.ix >= c[0] && e.ix < c[1]) {
                let mid = base - EQ_MIDDLE * spec.size;
                top = top.min(mid - e.box_h / 2.);
                bottom = bottom.max(mid + e.box_h / 2.);
            }
            out.push(layout::Line { start: start + c[0], end: start + c[1].min(len), h: bottom - top });
        }
        start += len;
    }
    if out.is_empty() {
        out.push(layout::Line { start: 0, end: rt.text.len(), h: 0. });
    }
    Some(out)
}

/// Widen each equation's stand-in glyph to its `adv` (upstream `adjust_line`
/// minus letter-spacing) and return the rewritten layout plus the eq marks
/// `wrap_spaced` needs.
fn widen_eq(line: &WrappedLine, eqs: &[&EqGeom]) -> (LineLayout, Vec<(usize, bool)>) {
    let text = line.text.clone();
    let src = line.unwrapped_layout.clone();
    let x_at = |ix: usize| src.runs.iter().flat_map(|r| r.glyphs.iter()).find(|g| g.index >= ix).map_or(src.width, |g| g.position.x);
    let mut shift = vec![px(0.); text.len() + 1];
    let mut acc = px(0.);
    for (i, ch) in text.char_indices() {
        shift[i] = acc;
        if let Some(e) = eqs.iter().find(|e| e.ix == i) {
            acc += px(e.adv) - (x_at(i + ch.len_utf8()) - x_at(i));
        }
    }
    shift[text.len()] = acc;
    let runs = src
        .runs
        .iter()
        .map(|r| ShapedRun { font_id: r.font_id, glyphs: r.glyphs.iter().map(|g| { let mut g = g.clone(); g.position.x += shift[g.index.min(text.len())]; g }).collect() })
        .collect();
    let layout = LineLayout { font_size: src.font_size, width: src.width + acc, ascent: src.ascent, descent: src.descent, runs, len: src.len };
    (layout, eqs.iter().map(|e| (e.ix, e.display)).collect())
}
