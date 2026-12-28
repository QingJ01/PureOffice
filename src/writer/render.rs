//! Painting one paginated page: the sheet, header/footer, shaped text lines
//! (per-run styling, selection, caret) and the atomic blocks.
//!
//! Lines receive their byte ranges from `layout`; the actual glyphs come from
//! GPUI's text system here, so line breaks and the painted widths agree.

use super::layout::{self, Line, Placed, RunStyle};
use super::{WriterView, equations, images};
use crate::editor::text::{build_runs, TextSpec};
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;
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

pub fn next_zoom(current:f32,rendered:f32,delta:f32) -> f32 {let current=if current>0. {current} else {rendered/BASE_SCALE}; ((current+delta)*100.).round().clamp(25.,200.)/100.}

/// The editor's text spec for a writer style; run colours/weights inside the
/// paragraph come from `build_runs` (which reads the `Marks`).
pub fn spec_for(style: &RunStyle, zoom: f32) -> TextSpec {
    TextSpec {
        size: (style.size * zoom).max(1.),
        line_height: (style.line * zoom).max(1.),
        weight: if style.bold { FontWeight::SEMIBOLD } else { FontWeight::NORMAL },
        color: style.ink.map_or_else(Theme::text, |c| rgb(c).into()),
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

/// A run of 删除线 (or a tracked deletion): its bytes and the line's colour.
pub(super) type Strike = (std::ops::Range<usize>, Hsla);

/// The runs of `rt`, and the strikes `build_runs` leaves to its caller.
pub(super) fn build_line(rt: &RichText, spec: &TextSpec, marked: Option<&std::ops::Range<usize>>) -> (Vec<TextRun>, Vec<Strike>) {
    let runs = build_runs(rt, spec, marked, None);
    let (mut strikes, mut at) = (vec![], 0);
    for r in &runs {
        let struck = rt.spans().find(|(s, _)| s.contains(&at)).is_some_and(|(_, m)| (m.strike || spec.strike_all || m.tracked.as_ref().is_some_and(|t| t.kind == crate::model::TrackKind::Del)) && m.inline.is_none());
        if struck { strikes.push((at..at + r.len, r.color)); }
        at += r.len;
    }
    (runs, strikes)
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

pub(super) fn measure_inline(rt:&RichText,style:&RunStyle,width:f32,window:&mut Window)->Vec<Line> {
    layout::rich_lines(rt,style,width,&mut |text,marks,size| shape_metrics(text,marks,size,style,window.text_system()))
}

fn shape_metrics(text:&str,marks:&crate::model::Marks,size:f32,style:&RunStyle,system:&gpui::WindowTextSystem)->(f32,f32,f32) {
    // 双行合一: half-size text in two rows, so half the half-size advance.
    let combine=marks.ext.as_deref().is_some_and(|e|e.combine);let size=if combine {size*0.5} else {size};
    let mut rich=RichText::default();rich.push(text,marks.clone());let spec=spec_for(&RunStyle {size,..*style},1.);let runs=build_runs(&rich,&spec,None,None);let s=system.shape_line(text.to_string().into(),px(size),&runs,None);
    // 字符间距 after every character.
    let gap=letter_gap(marks)*unicode_segmentation::UnicodeSegmentation::graphemes(text,true).count() as f32;
    (f32::from(s.width)*if combine {0.5} else {1.}+gap,f32::from(s.ascent),f32::from(s.descent))
}

/// Text `size` px large at `zoom`, as wide as `shape_metrics` measured it: the
/// system font spaces small letters wider, so lines shaped at the size they
/// are shown in would not end where they were broken.
fn shape_zoomed(text: SharedString, size: f32, zoom: f32, runs: &[TextRun], system: &gpui::WindowTextSystem) -> ShapedLine {
    let zoom = zoom.max(0.01);
    system.shape_line(text, px(size / zoom), runs, None).scaled(zoom)
}

/// Room each 带圈字符 takes beyond its glyph, as a share of the font size.
pub(super) const ENCLOSE_GAP: f32 = 0.3;

/// A run's 字符间距 in unzoomed px (带圈字符 add room for the ring).
pub(super) fn letter_gap(marks:&crate::model::Marks)->f32 {
    let e=marks.ext.as_deref();
    e.and_then(|e|e.spacing).map_or(0.,|pt|pt*crate::page::PX_PER_PT)+if e.is_some_and(|e|e.enclose.is_some()) {marks.size.map_or(layout::BODY_SIZE,|pt|pt*crate::page::PX_PER_PT)*ENCLOSE_GAP} else {0.}
}

/// 中文版式 drawn around a segment.
#[derive(Clone)]
enum Deco { None, Ruby(SharedString), Enclose(&'static str), Combine(SharedString, Vec<TextRun>) }

/// The ring glyph of a 带圈字符.
pub(super) fn ring(e: crate::model::Enclose) -> &'static str { match e { crate::model::Enclose::Circle => "○", crate::model::Enclose::Square => "□", crate::model::Enclose::Triangle => "△", crate::model::Enclose::Diamond => "◇" } }

/// Where a 双行合一 run splits: the first row takes the extra character.
pub(super) fn combine_split(s: &str) -> usize { let n = s.chars().count(); s.char_indices().nth(n.div_ceil(2)).map_or(s.len(), |(i, _)| i) }

/// A paragraph with tabs: wrapped against its 制表位 (`paint_line` lays
/// the same stops out).
pub(super) fn measure_tabbed(b:&Block,style:&RunStyle,width:f32,window:&mut Window)->Vec<Line> {
    let (o0,o1)=layout::tab_origins(b,style);let stops=b.ext.as_ref().map(|e|e.tabs.clone()).unwrap_or_default();
    layout::rich_lines_tabbed(&b.text,style,width,Some((&stops,o0,o1)),&mut |text,marks,size| shape_metrics(text,marks,size,style,window.text_system()))
}

fn highlight_rects(runs:&[TextRun],origin:Point<Pixels>,height:Pixels,x_for:impl Fn(usize)->Pixels)->Vec<(Bounds<Pixels>,Hsla)> {
    let mut out=vec![];let mut start=0usize;
    for run in runs {let end=start.saturating_add(run.len);if let Some(color)=run.background_color {let (a,b)=(x_for(start),x_for(end));let width=(b-a).abs();if width>px(0.)&&height>px(0.) {out.push((Bounds::new(point(origin.x+a.min(b),origin.y),size(width,height)),color));}}start=end;}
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
#[derive(Clone)]
pub struct LineHit {
    pub block: BlockId,
    pub start: usize,
    /// End of the line's bytes (the caret may sit on it).
    pub end: usize,
    pub bounds: Bounds<Pixels>,
    /// A column of 竖排文字: the stops go down.
    pub down: bool,
    dx: Pixels,
    stops: Vec<(usize,Pixels)>,
}

fn caret_stops(source:&str,display:&str,width:Pixels,x_for:impl Fn(usize)->Pixels)->Vec<(usize,Pixels)> {
    if source!=display {return vec![(0,px(0.)),(source.len(),width)];}
    source.grapheme_indices(true).map(|(i,_)|i).chain(std::iter::once(source.len())).map(|i|(i,x_for(i))).collect()
}

fn line_dx(align:crate::model::Align,width:Pixels,total:Pixels,extra:Pixels)->Pixels {
    let room=(width-extra).max(px(0.));extra+match align {crate::model::Align::Center=>((room-total)/2.).max(px(0.)),crate::model::Align::Right=>(room-total).max(px(0.)),_=>px(0.)}
}

impl LineHit {
    /// A column, or a line with nothing between its ends, from the places of its stops.
    pub fn new(block:BlockId,(start,end):(usize,usize),bounds:Bounds<Pixels>,down:bool,stops:Vec<(usize,Pixels)>)->Self {LineHit {block,start,end,bounds,down,dx:px(0.),stops}}

    /// The caret offset in the block for a click at `x`.
    pub fn offset_at(&self, x: Pixels) -> usize { self.nearest(x-self.bounds.left()-self.dx) }

    /// The caret offset for a click at `p`.
    pub fn offset_near(&self, p: Point<Pixels>) -> usize { if self.down {self.nearest(p.y-self.bounds.top())} else {self.offset_at(p.x)} }

    /// Where the character under `p` begins.
    pub fn under(&self, p: Point<Pixels>) -> usize {
        let at=if self.down {p.y-self.bounds.top()} else {p.x-self.bounds.left()-self.dx};
        self.start+self.stops.iter().rfind(|(_,pos)|*pos<=at).or(self.stops.first()).map_or(0,|s|s.0)
    }

    /// The caret's place, without a width along the text.
    pub fn caret(&self, offset: usize) -> Bounds<Pixels> {
        let (b,at)=(self.bounds,self.x_at(offset));
        if self.down {Bounds::new(point(b.left(),b.top()+at),size(b.size.width,px(0.)))} else {Bounds::new(point(b.left()+at,b.top()),size(px(0.),b.size.height))}
    }

    fn nearest(&self, x: Pixels) -> usize {
        let mut best=(0,px(f32::INFINITY));
        for &(offset,pos) in &self.stops {let distance=(x-pos).abs();if distance<best.1||distance==best.1&&x>=pos&&offset>best.0 {best=(offset,distance);}}
        (self.start+best.0).min(self.end)
    }

    pub fn x_at(&self,offset:usize)->Pixels {
        let rel=offset.clamp(self.start,self.end)-self.start;
        self.dx+self.stops.iter().find(|(i,_)|*i>=rel).or_else(||self.stops.last()).map_or(px(0.),|(_,x)|*x)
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

/// The IME marked range inside one shaped segment, in that segment's bytes.
fn ime_marked_for_seg(view: &WriterView, block: BlockId, line: &Line, seg: &Seg) -> Option<std::ops::Range<usize>> {
    let marked = view.ime.as_ref()?;
    if marked.block != block || !super::ime_state_current(&view.core, marked) {
        return None;
    }
    let seg_start = line.start + seg.rel_start;
    let seg_end = line.start + seg.rel_end;
    let start = marked.range.start.max(seg_start);
    let end = marked.range.end.min(seg_end);
    (start < end).then(|| start - seg_start..end - seg_start)
}

/// Split a line by the marks that change its size or vertical shift. Colour,
/// weight and font family ride inside a segment (`build_runs` handles them).
fn line_segments(block: &Block, line: &Line, style: &RunStyle, zoom: f32) -> Vec<Seg> {
    let base = style.size * zoom;
    let mut out: Vec<Seg> = vec![];
    // 字符间距: spaced runs go one character per segment (never merged).
    let mut solo = false;
    let mut push = |rel_start: usize, rel_end: usize, size: f32, vert: Option<crate::model::Vert>, rich: RichText, spaced: bool| {
        if rel_end <= rel_start {
            return;
        }
        let was = std::mem::replace(&mut solo, spaced);
        if !was && !spaced
            && let Some(last) = out.last_mut()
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
        // 拼音指南 / 双行合一 runs are segments of their own (the latter half size).
        let ea = marks.ext.as_deref().is_some_and(|e| e.combine || e.ruby.is_some());
        let size = if marks.ext.as_deref().is_some_and(|e| e.combine) { size * 0.5 } else { size };
        if letter_gap(marks) != 0. {
            for (i, g) in unicode_segmentation::UnicodeSegmentation::grapheme_indices(&block.text.text[s..e], true) {
                push(s + i - line.start, s + i + g.len() - line.start, size, marks.vert, slice_rich(&block.text, s + i..s + i + g.len()), true);
            }
            continue;
        }
        push(s - line.start, e - line.start, size, marks.vert, slice_rich(&block.text, s..e), ea);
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
    /// A tab laid out against the 制表位: its advance and leader.
    Tab(Pixels, crate::model::TabLeader),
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
    hit: LineHit,
}

/// Where a line-relative byte offset sits: inside a shaped segment or on the
/// formula box an equation piece reserves.
fn x_for_rel(p: &Painted, rel: usize) -> Pixels {
    p.hit.x_at(p.hit.start+rel)-p.hit.dx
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
    // 制表位 (the measurer wrapped the paragraph against the same stops).
    let tabbed = block.text.text.get(line.start..line.end).is_some_and(|t| t.contains('\t'));
    let justify = placed.align == crate::model::Align::Justify && !last && !tabbed;
    let mut raw = line_segments(block, line, &style, zoom);
    if justify {
        raw = justify_pieces(raw);
    }
    // Split each segment at inline objects: equations become their own
    // piece, note markers (task-30) become a superscript label piece.
    let mut pieces: Vec<(Seg, Option<(String, u32)>)> = vec![];
    {
        let mut no = view.pages.eq_nos.get(&block.id).copied().unwrap_or(0);
        let mut foot_no = view.pages.note_nos.get(&block.id).copied().unwrap_or(1);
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
    // Each tab becomes its own piece, sized when the line is laid out.
    let mut is_tab = vec![];
    if tabbed {
        let mut out = vec![];
        for (seg, eq) in pieces {
            if eq.is_some() || !seg.rich.text.contains('\t') { is_tab.push(false); out.push((seg, eq)); continue; }
            let sub = |a: usize, b: usize| (Seg { rel_start: seg.rel_start + a, rel_end: seg.rel_start + b, size: seg.size, vert: seg.vert, rich: slice_rich(&seg.rich, a..b) }, None);
            let mut cur = 0;
            for (i, _) in seg.rich.text.match_indices('\t') {
                if i > cur { out.push(sub(cur, i)); is_tab.push(false); }
                out.push(sub(i, i + 1)); is_tab.push(true);
                cur = i + 1;
            }
            if cur < seg.rich.text.len() { out.push(sub(cur, seg.rich.text.len())); is_tab.push(false); }
        }
        pieces = out;
    } else {
        is_tab = vec![false; pieces.len()];
    }
    let tab_stops: Vec<crate::model::TabStop> = if tabbed { block.ext.as_ref().map(|e| e.tabs.clone()).unwrap_or_default() } else { vec![] };
    let tab_origin = { let (o0, o1) = layout::tab_origins(block, &style); if first { o0 } else { o1 } };
    let mut strikes: Vec<Vec<Strike>> = vec![];
    let mut segments: Vec<(Seg, Option<(String, u32)>, TextSpec, SharedString, Vec<TextRun>)> = pieces
        .into_iter()
        .zip(is_tab.iter())
        .map(|((seg, eq), tab)| {
            let spec = spec_for(&RunStyle { size: seg.size / zoom.max(0.01), ..style }, zoom);
            let marked = ime_marked_for_seg(view, block.id, line, &seg);
            let (runs, struck) = if eq.is_some() || *tab { (vec![], vec![]) } else { build_line(&seg.rich, &spec, marked.as_ref()) };
            strikes.push(struck);
            let text: SharedString = seg.rich.text.clone().into();
            (seg, eq, spec, text, runs)
        })
        .collect();
    // 中文版式: 双行合一 shapes its first row here (the second paints below
    // it), 拼音指南 and 带圈字符 paint over the shaped text.
    let mut decos: Vec<Deco> = vec![];
    for (seg, eq, spec, text, runs) in segments.iter_mut() {
        let ext = if eq.is_some() { None } else { seg.rich.spans().next().and_then(|(_, m)| m.ext.as_deref().cloned()) };
        decos.push(match ext {
            Some(e) if e.combine && seg.rich.text.chars().count() > 1 => {
                let mid = combine_split(&seg.rich.text);
                let (top, bottom) = (slice_rich(&seg.rich, 0..mid), slice_rich(&seg.rich, mid..seg.rich.text.len()));
                *text = top.text.clone().into();
                *runs = build_runs(&top, spec, None, None);
                Deco::Combine(bottom.text.clone().into(), build_runs(&bottom, spec, None, None))
            }
            Some(e) if e.enclose.is_some() => Deco::Enclose(ring(e.enclose.unwrap_or_default())),
            Some(e) if e.ruby.as_deref().is_some_and(|r| !r.is_empty()) => Deco::Ruby(e.ruby.unwrap_or_default().into()),
            _ => Deco::None,
        });
    }
    let base_runs: Vec<Option<TextRun>> = segments.iter().map(|(.., runs)| runs.first().cloned()).collect();
    // 拼音指南 lines keep the reading's room above the text.
    let ruby_shift = if decos.iter().any(|d| matches!(d, Deco::Ruby(_))) { style.size * layout::RUBY_ROOM * zoom / 2. } else { 0. };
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
    // 字符间距 after each spaced character (zoomed px).
    let gaps: Vec<Pixels> = segments.iter().map(|(seg, ..)| px(block.text.spans().find(|(r, _)| r.start <= line.start + seg.rel_start && line.start + seg.rel_start < r.end).map_or(0., |(_, m)| letter_gap(m)) * zoom)).collect();
    // A 带圈字符 sits in the middle of its room.
    let pre: Vec<Pixels> = gaps.iter().zip(&decos).map(|(g, d)| if matches!(d, Deco::Enclose(_)) { *g / 2. } else { px(0.) }).collect();
    let backgrounds:Vec<Vec<TextRun>>=segments.iter().map(|(_,_,_,_,runs)|runs.clone()).collect();
    // 首行缩进 shifts only the first line of the paragraph; 首字下沉 its first rows.
    let cap_inset = layout::drop_cap(block, &style).filter(|_| !placed.continued).filter(|g| placed.lines.iter().take(g.lines).any(|l| l.start == line.start)).map_or(0., |g| g.w);
    let extra = px(((if first { placed.indent_first } else { 0. }) + cap_inset) * zoom);
    let again = placed.again;
    let selection = view.selection_in(block.id, line).filter(|_| !again);
    let caret = view.caret_in(block.id, line).filter(|_| !again);
    let align = if tabbed { crate::model::Align::Left } else { placed.align };
    let leader_ink = Theme::text();
    let hit = view.line_hits.clone();
    let block_id = block.id;
    let start = line.start;
    let line_end = line.end;
    let source_text=slice_rich(&block.text,line.start..line.end).text;
    let spell = super::spell::for_block(view, block.id, &block.kind, &block.text);
    canvas(
        move |bounds, window, _cx| {
            let row_w = (f32::from(bounds.size.width) - f32::from(extra)).max(8.);
            let mut shaped_segs = vec![];
            let mut eqs: Vec<Rc<equations::EqGeom>> = vec![];
            let mut x = px(0.);
            for (k, (seg, eq, spec, text, runs)) in segments.iter().enumerate() {
                if is_tab[k] {
                    shaped_segs.push((x, PaintedSeg::Tab(px(0.), crate::model::TabLeader::None), seg.rel_start));
                    continue;
                }
                if let Some((src, no)) = eq {
                    // The formula's advance: hit-testing sees a 3-byte run so
                    // a click lands at its start or end.
                    let geom = Rc::new(equations::eq_geom(seg.rel_start, src, crate::editor::math::FONT_PX * zoom, row_w, spec.color, *no, window));
                    let adv = px(geom.adv);
                    shaped_segs.push((x, PaintedSeg::Eq(eqs.len()), seg.rel_start));
                    x += adv;
                    eqs.push(geom);
                    continue;
                }
                let shaped = shape_zoomed(text.clone(), spec.size, zoom, runs, window.text_system());
                x += pre[k];
                x += shaped.width;
                shaped_segs.push((x - shaped.width, PaintedSeg::Text(shaped), seg.rel_start));
                x += gaps[k] - pre[k];
            }
            if tabbed {
                // 制表位 in unzoomed px, then back to the zoomed row.
                let z = zoom.max(0.01);
                let tp: Vec<layout::TabPiece> = shaped_segs.iter().map(|(_, s, _)| match s {
                    PaintedSeg::Tab(..) => layout::TabPiece { tab: true, w: 0., dec: None },
                    PaintedSeg::Text(sh) => layout::TabPiece { tab: false, w: f32::from(sh.width) / z, dec: sh.text.find('.').map(|i| f32::from(sh.x_for_index(i)) / z) },
                    PaintedSeg::Eq(j) => layout::TabPiece { tab: false, w: eqs[*j].adv / z, dec: None },
                }).collect();
                let at = layout::tab_positions(tab_origin, &tab_stops, &tp, row_w / z);
                for ((sx, seg, _), (px0, w, leader)) in shaped_segs.iter_mut().zip(at) {
                    *sx = px(px0 * z);
                    if let PaintedSeg::Tab(tw, l) = seg { *tw = px(w * z); *l = leader; }
                }
                x = shaped_segs.last().map_or(px(0.), |(sx, s, _)| *sx + match s { PaintedSeg::Text(t) => t.width, PaintedSeg::Eq(j) => px(eqs[*j].adv), PaintedSeg::Tab(w, _) => *w });
            }
            let mut total_w = x;
            if justify && shaped_segs.len() > 1 {
                // Word's justify: the line fills the column, gaps equal.
                let gap = px((row_w - f32::from(total_w)) / (shaped_segs.len() - 1) as f32);
                let mut cx0 = px(0.);
                let n = shaped_segs.len();
                for i in 0..n {
                    shaped_segs[i].0 = cx0;
                    let w=match &shaped_segs[i].1 {PaintedSeg::Text(s)=>s.width,PaintedSeg::Eq(j)=>px(eqs[*j].adv),PaintedSeg::Tab(w,_)=>*w};
                    cx0 += w + if i + 1 < n { gap } else { px(0.) };
                }
                total_w = px(row_w);
            }
            let pilcrow = pilcrow_runs.as_ref().map(|runs| window.text_system().shape_line("\u{b6}".into(), px(11. * zoom), runs, None));
            let mut stops=vec![];for ((seg,..),(x,shaped,_)) in segments.iter().zip(&shaped_segs) {let local=match shaped {PaintedSeg::Text(s)=>caret_stops(&source_text[seg.rel_start..seg.rel_end],&s.text,s.width,|i|s.x_for_index(i)),PaintedSeg::Eq(j)=>vec![(0,px(0.)),(seg.rel_end-seg.rel_start,px(eqs[*j].adv))],PaintedSeg::Tab(w,_)=>vec![(0,px(0.)),(1,*w)]};for (off,pos) in local {stops.push((seg.rel_start+off,*x+pos));}}stops.dedup_by_key(|(i,_)|*i);
            let geometry=LineHit {block:block_id,start,end:line_end,bounds,down:false,dx:line_dx(align,bounds.size.width,total_w,extra),stops};if !again {hit.borrow_mut().push(geometry.clone());}
            Painted { segs: shaped_segs, eqs, total_w, selection, caret, pilcrow,hit:geometry }
        },
        move |bounds, painted, window, cx| {
            let dx=painted.hit.dx;
            let (_,baseline)=layout::line_box(f32::from(lh),painted.segs.iter().enumerate().filter_map(|(i,(_,seg,_))|if let PaintedSeg::Text(s)=seg {Some((f32::from(s.ascent),f32::from(s.descent),layout::vert_offset(verts.get(i).copied().flatten(),sizes.get(i).copied().unwrap_or(style.size*zoom))))} else {None}));
            let baseline=baseline+ruby_shift;
            for (i,(x,seg,_)) in painted.segs.iter().enumerate() {let PaintedSeg::Text(s)=seg else {continue};let dy=layout::vert_offset(verts.get(i).copied().flatten(),sizes.get(i).copied().unwrap_or(style.size*zoom));let origin=point(bounds.left()+dx+*x,bounds.top()+px(baseline+dy)-s.ascent);for (rect,color) in highlight_rects(&backgrounds[i],origin,s.ascent+s.descent,|offset|s.x_for_index(offset)) {window.paint_quad(fill(rect,color));}}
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
                let vert_dy=layout::vert_offset(verts.get(i).copied().flatten(),sizes.get(i).copied().unwrap_or(style.size*zoom));
                let top = bounds.top()+px(baseline+vert_dy)-shaped.ascent;
                let x0 = bounds.left() + dx + *x;
                let h = shaped.ascent + shaped.descent;
                let size_i = sizes.get(i).copied().unwrap_or(style.size * zoom);
                let extra = |s: &SharedString, size: f32, window: &mut Window| base_runs[i].clone().map(|r| shape_zoomed(s.clone(), size, zoom, &[TextRun { len: s.len(), background_color: None, underline: None, strikethrough: None, ..r }], window.text_system()));
                match &decos[i] {
                    // 双行合一: the first row above the line's middle, the second below.
                    Deco::Combine(bottom, bruns) => {
                        let mid = bounds.top() + lh / 2.;
                        let _ = shaped.paint(point(x0, mid - h), h, window, cx);
                        let b = shape_zoomed(bottom.clone(), size_i, zoom, bruns, window.text_system());
                        let _ = b.paint(point(x0, mid), b.ascent + b.descent, window, cx);
                    }
                    _ => { let _ = shaped.paint(point(x0, top), h, window, cx); }
                }
                let y = if matches!(decos[i], Deco::Combine(..)) { bounds.top() + lh / 2. } else { top + h / 2. };
                for (r, color) in &strikes[i] {
                    let (a, b) = (shaped.x_for_index(r.start), shaped.x_for_index(r.end));
                    window.paint_quad(fill(Bounds::new(point(x0 + a, y), size(b - a, px(zoom.max(1.)))), *color));
                }
                match &decos[i] {
                    // 拼音指南: the reading centred above the text.
                    Deco::Ruby(r) => if let Some(rs) = extra(r, size_i * 0.5, window) {
                        let _ = rs.paint(point(x0 + (shaped.width - rs.width) / 2., top - (rs.ascent + rs.descent)), rs.ascent + rs.descent, window, cx);
                    },
                    // 带圈字符: the ring around the character.
                    Deco::Enclose(g) => if let Some(rs) = extra(&SharedString::from(*g), size_i * 1.35, window) {
                        let rh = rs.ascent + rs.descent;
                        let _ = rs.paint(point(x0 + (shaped.width - rs.width) / 2., top + (h - rh) / 2.), rh, window, cx);
                    },
                    _ => {}
                }
            }
            // 前导符 of the tabs.
            for (x, seg, _) in &painted.segs {
                let PaintedSeg::Tab(w, leader) = seg else { continue };
                if *leader == crate::model::TabLeader::None || *w < px(4.) { continue; }
                let (x0, x1) = (bounds.left() + dx + *x + px(2.), bounds.left() + dx + *x + *w - px(2.));
                let base = bounds.top() + px(baseline);
                let unit = px(zoom.max(0.5));
                match leader {
                    crate::model::TabLeader::Underscore => window.paint_quad(fill(Bounds::new(point(x0, base), size(x1 - x0, unit)), leader_ink)),
                    crate::model::TabLeader::Hyphen => { let mut cx0 = x0; while cx0 + unit * 3. <= x1 { window.paint_quad(fill(Bounds::new(point(cx0, base - lh / 6.), size(unit * 3., unit)), leader_ink)); cx0 += unit * 5.; } }
                    _ => { let y = if *leader == crate::model::TabLeader::MiddleDot { base - lh / 5. } else { base - unit * 1.5 }; let mut cx0 = x0; while cx0 + unit * 1.5 <= x1 { window.paint_quad(fill(Bounds::new(point(cx0, y), size(unit * 1.5, unit * 1.5)), leader_ink)); cx0 += unit * 4.; } }
                }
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
                    if let PaintedSeg::Tab(..) = seg {
                        let mid = bounds.top() + lh / 2.;
                        window.paint_quad(fill(Bounds::new(point(bounds.left() + dx + *x + px(1.), mid), size(px(8.), px(1.))), mark));
                        window.paint_quad(fill(Bounds::new(point(bounds.left() + dx + *x + px(7.), mid - px(2.)), size(px(3.), px(3.))), mark));
                        continue;
                    }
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
            // 拼写检查: red squiggles under misspelled words.
            if let Some(spell) = &spell {
                super::spell::paint_line(window, spell, start..line_end, bounds, bounds.top() + px(baseline), zoom, |i| bounds.left() + painted.hit.x_at(i));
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
/// its own row (flex-wrap), so it is never clipped mid-glyph. `cut` is what a
/// page has of a cell that is on more than one.
#[allow(clippy::too_many_arguments)]
fn cell_rich(view:&WriterView,placed:&Placed,cell: &crate::model::TableCell, (width, height): (f32, f32), cut: Option<Seen>, zoom: f32,header:bool,ink:Option<u32>, cx: &mut Context<WriterView>) -> AnyElement {
    // 竖排: the cell's text down in columns (`width`/`height` are zoomed).
    if layout::goes_down(cell) { return super::vertical::cell_element(view, cell, (header, ink), ((width / zoom.max(0.01) - 10.).max(8.), (height / zoom.max(0.01) - 4.).max(8.)), zoom, placed.again); }
    let mut col = div().flex().flex_col().flex_none().gap(px(layout::CELL_RICH_GAP * zoom)).w_full();
    let parts = layout::cell_parts(cell, height / zoom.max(0.01), &view.pages.inlines, &view.pages.table_rows);
    // From the top of the first one, with the room its frames have above it. In a
    // cut cell everything stands where it would in the whole one.
    let top = parts.first().map_or(0., |p| p.y - p.above());
    if let Some(seen) = cut { col = col.mt(px((top - 2. - seen.from.max(0.)) * zoom)); }
    let text_w = width / zoom.max(0.01) - layout::CELL_PAD;
    for f in layout::cell_frames(&parts, text_w) { col = col.relative().children(frame_el(view, &f, (0., -top), zoom)); }
    // What ends above the next one keeps its frames' room there.
    let mut bottom = top;
    for part in parts {
        let above = part.y - bottom;
        bottom = part.y + part.h + layout::CELL_RICH_GAP;
        for (i, el) in cell_part(view, placed, part, (width, height), cut, zoom, header, ink, cx).into_iter().enumerate() {
            col = col.child(if i == 0 && above > 0.01 { div().flex_none().w_full().pt(px(above * zoom)).child(el).into_any_element() } else { el });
        }
    }
    col.into_any_element()
}

/// A paragraph of a cell line by line, or the table or box it is.
#[allow(clippy::too_many_arguments)]
fn cell_part(view: &WriterView, placed: &Placed, part: layout::CellPart, (width, height): (f32, f32), cut: Option<Seen>, zoom: f32, header: bool, ink: Option<u32>, cx: &mut Context<WriterView>) -> Vec<AnyElement> {
    let gone = |h: f32| div().flex_none().h(px(h * zoom)).into_any_element();
    if let Some(seen) = cut && !seen.has(part.y, part.h) { return vec![gone(part.h)] }
    let boxes: Vec<(f32, f32)> = if cut.is_some() { part.boxes().collect() } else { vec![] };
    let (y, tall) = (part.y, part.h);
    let layout::CellPara { block: b, mut style, mut marker, right, .. } = part.para;
    // The marker stays with the first line.
    if let Some((seen, (y, h))) = cut.zip(boxes.first()) && !seen.has(*y, *h) { marker = None; }
    (style.bold, style.ink) = (style.bold | header, ink.or(style.ink));
    // Lists: every line past the marker, which stands before the first.
    let room = style.indent + style.marker;
    let width = width - (room + right) * zoom;
    let mut line = |el: AnyElement| if room == 0. && right == 0. { el } else { div().flex().items_start().w_full().pl(px(style.indent * zoom)).pr(px(right * zoom)).child(marker_el(marker.take(), &style, zoom)).child(div().flex_1().min_w_0().child(el)).into_any_element() };
    if let BlockKind::Table(t) = &b.kind {
        let rows = view.pages.table_rows.get(&b.id).cloned().unwrap_or_default();
        let table = div().relative().w_full().h(px(rows.iter().sum::<f32>() * zoom)).children(table_cells(view, b, t, placed, &rows, cut.map_or(Seen::ALL, |s| s.below(y)), (width - layout::CELL_PAD * zoom).max(8.), zoom, cx));
        return vec![line(div().pb(px(layout::CELL_TABLE_GAP * zoom)).child(table).into_any_element())];
    }
    if layout::is_box(&b.kind) {
        let p = Placed { id: b.id, style, h: tall, x: 0., align: b.align, lines: vec![], part: None, ..placed.clone() };
        let el = paint_atomic(view, b, &p, (width / zoom.max(0.01) - layout::CELL_PAD).max(8.), zoom, cx);
        return vec![line(div().flex_none().w_full().h(px(tall * zoom)).child(el).into_any_element())];
    }
    let spans: Vec<(std::ops::Range<usize>, Option<String>)> = b.text.spans().map(|(r, m)| (r, layout::cell_equation_source(m).map(str::to_owned))).collect();
    let formulas = spans.iter().filter(|(_, s)| s.is_some()).count();
    if formulas == 0 && let Some(lines) = view.pages.inlines.get(&b.id) {
        let p = Placed { style, align: b.align, ..placed.clone() };
        return lines.iter().enumerate().map(|(i, l)| match cut.zip(boxes.get(i)) {
            Some((seen, (y, h))) if !seen.has(*y, *h) => gone(*h),
            _ => line(paint_line(view, b, l, &p, i == 0, i + 1 == lines.len(), zoom)),
        }).collect();
    }
    let has_text = spans.iter().any(|(r, s)| s.is_none() && !b.text.text[r.clone()].trim().is_empty());
    if formulas == 1 && !has_text
        && let Some((_, Some(src))) = spans.iter().find(|(_, s)| s.is_some())
    {
        let display = crate::editor::math::is_block(src);
        let h = if cut.is_some() { tall * zoom } else if display { height.max(28. * zoom) } else { (layout::BODY_LINE) * zoom };
        // A block formula's box spans the whole row; inside a cell we lay
        // it out as an inline box (natural width) so it can be shrunk to
        // the cell's width instead of overflowing it.
        let src = if display { cell_eq_source(src) } else { src.clone() };
        return vec![line(div().relative().w_full().child(eq_canvas(src, width, h, display, zoom)).child(ends(view, b, placed.again)).into_any_element())];
    }
    let mut row = div().relative().flex().flex_wrap().items_center().w_full().child(ends(view, b, placed.again));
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
    vec![line(row.into_any_element())]
}

/// A paragraph with formulas in a cell has a place for the caret at its start and end.
fn ends(view: &WriterView, b: &Block, again: bool) -> AnyElement {
    let (hits, id, len, head) = (view.line_hits.clone(), b.id, b.text.len(), view.core.sel.head);
    canvas(
        move |bounds, _, _| {
            let hit = LineHit::new(id, (0, len), bounds, false, vec![(0, px(0.)), (len, bounds.size.width - px(1.5))]);
            let caret = (head.block == id && !again).then(|| hit.caret(head.offset));
            if !again { hits.borrow_mut().push(hit); }
            caret
        },
        |_, caret, window, _| if let Some(c) = caret { window.paint_quad(fill(Bounds::new(c.origin, size(px(1.5), c.size.height)), Theme::caret()).corner_radii(px(1.))); },
    ).absolute().inset_0().into_any_element()
}

/// A 引用's bar or a 高亮块's field and icon, `at` this place in what it is put into.
fn frame_el(view: &WriterView, f: &layout::Drawn, (x, y): (f32, f32), zoom: f32) -> Vec<AnyElement> {
    let at = |x0: f32, y0: f32| div().absolute().left(px((x + x0) * zoom)).top(px((y + y0) * zoom));
    let Some(block) = view.core.block(f.id) else { return vec![] };
    let BlockKind::Callout { emoji, bg, border, .. } = &block.kind else { return vec![at(f.x, f.y).w(px(layout::QUOTE_BAR * zoom)).h(px(f.h * zoom)).rounded(px(zoom)).bg(Theme::quote_bar()).into_any_element()] };
    let (bg, border) = callout_colors(bg.as_ref(), border.as_ref());
    let mut out = vec![at(f.x, f.y).w(px(f.w * zoom)).h(px(f.h * zoom)).rounded(px(3. * zoom)).border_1().border_color(border).bg(bg).into_any_element()];
    if let Some(icon) = f.icon { out.push(at(f.x + layout::ICON.0, icon).text_size(px(layout::ICON.1 * zoom)).line_height(px(layout::BODY_LINE * zoom)).whitespace_nowrap().child(emoji.clone()).into_any_element()); }
    out
}

/// A 高亮块's fill and edge, those of a new one if it has none.
pub(super) fn callout_colors(bg: Option<&crate::model::ColorName>, border: Option<&crate::model::ColorName>) -> (Hsla, Hsla) {
    (bg.and_then(|c| theme::callout_bg(&c.0)).unwrap_or(theme::c(craft::O50)), border.and_then(|c| theme::callout_border(&c.0)).unwrap_or(theme::c(craft::O200)))
}

/// The room before a list item's lines, with the marker in it on the first.
fn marker_el(marker: Option<String>, style: &RunStyle, zoom: f32) -> Div {
    div()
        .flex_none()
        .w(px(style.marker * zoom))
        .whitespace_nowrap()
        .text_size(px(style.size * zoom))
        .line_height(px(style.line * zoom))
        .text_color(spec_for(style, zoom).color)
        .children(marker)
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

fn cell_height(cell:&crate::model::TableCell) -> f32 {
    let base=match cell_eq_display(cell) {Some(true)=>56.,Some(false)=>38.,None=>26.};
    base*cell.rowspan.max(1) as f32
}

pub(super) fn table_row_top(table:&crate::model::Table,row:usize,heights:Option<&Vec<f32>>) -> f32 {
    heights.map(|h|h.iter().take(row).sum()).unwrap_or_else(||table.rows.iter().take(row).map(|r|r.iter().filter(|c|!c.is_covered()).map(cell_height).fold(0.,f32::max)).sum())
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

/// What is drawn of a table: from `from` down to `to`, moved down by `shift`.
#[derive(Clone, Copy)]
pub(super) struct Seen { pub from: f32, pub to: f32, pub shift: f32 }

impl Seen {
    pub const ALL: Seen = Seen { from: 0., to: f32::INFINITY, shift: 0. };

    /// Whether something `h` tall is in it, not only by what rounding leaves.
    pub fn has(&self, y: f32, h: f32) -> bool { y + h > self.from + 2. && y < self.to - 2. }

    /// The same for what is `y` down in it.
    pub fn below(&self, y: f32) -> Seen { Seen { from: self.from - y, to: self.to - y, shift: 0. } }
}

/// A table `avail` (zoomed) px wide; the ones in its cells are drawn the same way.
fn table_el(view: &WriterView, block: &Block, t: &crate::model::Table, placed: &Placed, avail: f32, zoom: f32, cx: &mut Context<WriterView>) -> AnyElement {
    let rows = view.pages.table_rows.get(&block.id).cloned().unwrap_or_else(|| t.rows.iter().map(|r| r.iter().filter(|c| !c.is_covered()).map(cell_height).fold(0., f32::max)).collect());
    let table = div().relative().w_full();
    let Some(part) = placed.part else { return table.h(px(rows.iter().sum::<f32>() * zoom)).children(table_cells(view, block, t, placed, &rows, Seen::ALL, avail, zoom, cx)).into_any_element() };
    let table = table.h(px((part.head + part.to - part.from) * zoom));
    let again = Placed { again: true, ..placed.clone() };
    let head = if part.head > 0. { table_cells(view, block, t, &again, &rows, Seen { from: 0., to: part.head, shift: 0. }, avail, zoom, cx) } else { vec![] };
    table.children(table_cells(view, block, t, placed, &rows, Seen { from: part.from, to: part.to, shift: part.head - part.from }, avail, zoom, cx)).children(head).into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn table_cells(view: &WriterView, block: &Block, t: &crate::model::Table, placed: &Placed, rows: &[f32], seen: Seen, avail: f32, zoom: f32, cx: &mut Context<WriterView>) -> Vec<AnyElement> {
    let total: f32 = t.col_widths.iter().sum::<f32>().max(1.);
    let sel = view.cell_selection(block.id);
    // Selected text shows itself, but for a paragraph with formulas in a cell.
    let text_cell=(!view.core.sel.is_collapsed()&&view.core.sel.anchor.block==view.core.sel.head.block&&view.core.text_of(view.core.sel.head.block).is_some_and(|t|t.spans().any(|(_,m)|layout::cell_equation_source(m).is_some()))).then(||view.core.cell_of(view.core.sel.head.block)).flatten();
    let look = block.ext.as_ref().and_then(|e| e.table.as_ref());
    let edge = if pureoffice_core::table_style::is_plain(look) { transparent_black() } else { Theme::line_border() };
    let (mut out, mut bottom) = (vec![], 0f32);
    for (r, row) in t.rows.iter().enumerate() {
        let top = bottom;
        bottom += rows.get(r).copied().unwrap_or(0.);
        if top >= seen.to { break }
        let mut left = 0f32;
        for (c, cell) in row.iter().enumerate() {
            let x = left;
            left += t.col_widths.get(c).copied().unwrap_or(0.);
            if cell.is_covered() {
                continue;
            }
            let tall: f32 = rows.iter().skip(r).take(cell.rowspan.max(1) as usize).sum();
            if !seen.has(top, tall) { continue }
            let span = cell.colspan.max(1) as usize;
            let span_w: f32 = t.col_widths.iter().skip(c).take(span).sum();
            let w = (avail * span_w / total).max(8.);
            let (from, to) = (top.max(seen.from), (top + tall).min(seen.to));
            // A cell that is on more than one page has on each what is there of it.
            let cut = (from > top + 0.01 || to < top + tall - 0.01).then(|| seen.below(top));
            let selected=!placed.again&&sel.map_or(text_cell==Some((block.id,r,c)),|(r0,c0,r1,c1)|r>=r0&&r<=r1&&c>=c0&&c<=c1);
            // 表格样式 fills, borders and header ink; the cell's own colours win.
            let styled = look.map(|l| pureoffice_core::table_style::cell_look(t, l, r, c));
            let header = styled.map_or(r < t.header_rows || (t.header_col && c == 0), |s| s.bold);
            let fill = layout::row_tint(t, r).or_else(|| cell.bg.as_ref().and_then(|n| theme::block_bg(&n.0))).or_else(|| match styled { Some(s) => s.fill.map(|f| rgb(f).into()), None => header.then(Theme::table_header) });
            let line = cell.border.as_ref().and_then(|n| theme::callout_border_swatch(&n.0)).or_else(|| styled.and_then(|s| s.border).map(|b| rgb(b).into())).unwrap_or(edge);
            let content = cell_rich(view, placed, cell, (w, tall * zoom), cut, zoom, header, styled.and_then(|s| s.text), cx);
            let hits = view.cell_hits.clone();
            let (table_id, rr, cc, again) = (block.id, r, c, placed.again);
            let last_col = c + span >= t.ncols();
            out.push(
                div()
                    .absolute()
                    .left(px(avail * x / total))
                    .top(px((from + seen.shift) * zoom))
                    .w(px(w))
                    .h(px((to - from) * zoom))
                    .border_1()
                    .border_color(line)
                    .flex()
                    .flex_col()
                    .map(|d| match cell.valign.as_deref().filter(|_| cut.is_none()) {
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
                            move |bounds, _, _| if !again { hits.borrow_mut().push(CellHit { table: table_id, row: rr, col: cc, bounds, last_col }) },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .into_any_element(),
            );
        }
    }
    out
}

fn paint_atomic(view: &WriterView, block: &Block, placed: &Placed, content_w: f32, zoom: f32, cx: &mut Context<WriterView>) -> AnyElement {
    let w = content_w - placed.x;
    match &block.kind {
        BlockKind::Divider => div()
            .w_full()
            .h(px(placed.h * zoom))
            .when_some(layout::block_tint(block), |d, tint| d.bg(tint))
            .flex()
            .items_center()
            .child(div().w_full().h(px(1.)).bg(Theme::line_border()))
            .into_any_element(),
        BlockKind::Table(t) => table_el(view, block, t, placed, (content_w - placed.x).max(20.) * zoom, zoom, cx),
        // M4-image: the real bitmap through the shared picture cache.
        BlockKind::Image { .. } => images::image_el(view, block, placed, w, zoom, cx),
        BlockKind::Raw { tag, xml } if tag == pureoffice_core::index::TAG => view.index_el(xml, w, zoom),
        BlockKind::Raw { tag, xml } if tag == pureoffice_core::toc::TAG => {
            let mut list = div().w_full().flex().flex_col().py(px(4. * zoom));
            let entries = super::toc_entries(&view.toc, pureoffice_core::toc::levels(xml));
            if entries.is_empty() {
                list = list.child(
                    div()
                        .h(px(20. * zoom))
                        .text_size(px(11. * zoom))
                        .text_color(Theme::text_caption())
                        .child(crate::settings::text("目录（无标题）")),
                );
            }
            for (i, entry) in placed.lines.iter().filter_map(|l| Some((l.start, *entries.get(l.start)?))) {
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
        // 图表: the shared chart view (表格 / 演示 paint the same) at its
        // size; click selects, double-click edits the data.
        BlockKind::Chart(c) => {
            let id = block.id;
            let selected = view.core.sel.head.block == id;
            div().w(px(c.w.min(w) * zoom)).h(px(placed.h * zoom)).border_1().border_color(if selected { Theme::caret() } else { Theme::line_border() })
                .child(crate::charts::view(&c.chart, zoom)).cursor_pointer()
                .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
                    v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(id, 0));
                    cx.stop_propagation(); cx.notify();
                    if ev.click_count == 2 { v.open_chart_data(window, cx); }
                }))
                .into_any_element()
        }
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
            if let Some(art) = &t.word_art {
                if art.advanced() {
                    box_=match word_art_png(art,&block.text.plain_text(),bw/zoom,placed.h).and_then(art_image) {
                        Ok(image)=>box_.child(img(image).w_full().h_full()),
                        Err(error)=>box_.child(format!("艺术字效果不可用 / Effect unavailable: {error}")),
                    };
                } else {
                let text = block.text.plain_text();
                let layer = |dx: f32, dy: f32, color: Hsla| div().absolute().left(px(dx)).top(px(dy)).size_full().flex().items_center().justify_center().text_size(px(art.font_size.clamp(8., 144.) * zoom)).font_weight(FontWeight::BOLD).text_color(color).child(text.clone());
                let mut face = div().relative().size_full();
                if art.shadow { face = face.child(layer(2. * zoom, 2. * zoom, Theme::text_caption().opacity(0.4))); }
                if let Some(c) = art.outline.as_ref().map(|c| word_art_color(&c.0)) {
                    let r = art.outline_width.clamp(0., 10.) * zoom;
                    for (dx, dy) in [(r, 0.), (-r, 0.), (0., r), (0., -r), (r * 0.7, r * 0.7), (-r * 0.7, r * 0.7), (r * 0.7, -r * 0.7), (-r * 0.7, -r * 0.7)] { face = face.child(layer(dx, dy, c)); }
                }
                box_ = box_.child(face.child(layer(0., 0., word_art_color(&art.fill.0))));
                }
            } else { match t.shape {
                // 形状 gallery presets: the shared outline (also used by the
                // PDF) filled and stroked on a canvas, the body inset on top.
                shape if !matches!(shape, crate::model::BoxShape::Rect | crate::model::BoxShape::Ellipse | crate::model::BoxShape::Line) => {
                    let (bh, sw) = (placed.h * zoom, t.stroke_w.max(0.) * zoom);
                    let pts = shape.outline(bw, bh);
                    box_ = box_.relative().child(canvas(|_, _, _| {}, move |b, _, window, _| {
                        let path = |mut p: PathBuilder| { for (i, (x, y)) in pts.iter().enumerate() { let q = b.origin + point(px(*x), px(*y)); if i == 0 { p.move_to(q); } else { p.line_to(q); } } p.close(); p.build().ok() };
                        if let Some(f) = fill && let Some(p) = path(PathBuilder::fill()) { window.paint_path(p, f); }
                        if sw > 0. && let Some(p) = path(PathBuilder::stroke(px(sw))) { window.paint_path(p, edge); }
                    }).absolute().top_0().left_0().size_full());
                    let (l, tp, r, bt) = shape.text_inset();
                    let mut inner = div().absolute().left(px(bw * l)).top(px(bh * tp)).right(px(bw * r)).bottom(px(bh * bt)).flex().flex_col().justify_center().px(px(6. * zoom)).overflow_hidden();
                    if t.vertical {inner=inner.items_center().child(super::vertical::element(&super::vertical::box_paras(block,&view.pages.note_nos,placed.style),(bw*(1.-l-r)/zoom-12.).max(8.),(placed.h*(1.-tp-bt)).max(8.),zoom));}
                    else if let Some(lines)=view.pages.inlines.get(&block.id) {let mut p=placed.clone();p.style=RunStyle {size:11.,line:14.,..p.style};p.align=crate::model::Align::Center;for (i,l) in lines.iter().enumerate() {inner=inner.child(paint_line(view,block,l,&p,i==0,i+1==lines.len(),zoom));}}
                    box_ = box_.child(inner);
                }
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
                    if t.vertical {inner=inner.child(super::vertical::element(&super::vertical::box_paras(block,&view.pages.note_nos,placed.style),(bw/zoom-16.).max(8.),(placed.h-8.).max(8.),zoom));}
                    else if let Some(lines)=view.pages.inlines.get(&block.id) {let mut p=placed.clone();p.style=RunStyle {size:11.,line:14.,..p.style};for (i,l) in lines.iter().enumerate() {inner=inner.child(paint_line(view,block,l,&p,i==0,i+1==lines.len(),zoom));}} else {inner=inner.child(block.text.plain_text());}
                    box_ = box_.child(inner);
                }
            }
            }
            box_.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, ev: &MouseDownEvent, _window, cx| {
                        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(id, 0));
                        cx.stop_propagation();
                        cx.notify();
                        if ev.click_count == 2 {
                            cx.stop_propagation();
                            v.open_textbox_edit(id, _window, cx);
                        }
                    }),
                )
                .into_any_element()
        }
        // An empty one, of which only the frame is to be seen.
        BlockKind::Callout { .. } => div().into_any_element(),
        _ => div()
            .w(px(w * zoom))
            .h(px(placed.h * zoom))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11. * zoom))
            .text_color(Theme::text_caption())
            .when_some(layout::block_tint(block), |d, tint| d.bg(tint))
            .child(if matches!(block.kind, BlockKind::PageBreak) { crate::settings::text("分页符") } else { "—" })
            .into_any_element(),
    }
}

/// A text box's stored color: `#rrggbb` reads hex, anything else a theme
/// palette name (callout fill works for both token sets).
pub(super) fn word_art_color(name:&str) -> Hsla {let c=pureoffice_core::wordart::ink(name); gpui::rgb((u32::from(c.r)<<16)|(u32::from(c.g)<<8)|u32::from(c.b)).into()}

pub(super) fn word_art_png(art:&crate::model::WordArt,text:&str,w:f32,h:f32) -> Result<std::sync::Arc<Vec<u8>>,String> {
    let col=|c:&crate::model::ColorName|pureoffice_core::wordart::ink(&c.0);
    let fallback=pureoffice_core::palette::Rgba {r:0,g:0,b:0,a:1.};
    pureoffice_core::wordart::render(art,text,w,h,&pureoffice_core::wordart::Colors {fill:col(&art.fill),gradient:art.gradient.as_ref().map(col),outline:art.outline.as_ref().map(col),glow:art.glow.as_ref().map(col),shadow:pureoffice_core::palette::Rgba {a:0.4,..fallback}})
}

fn art_image(png:std::sync::Arc<Vec<u8>>) -> Result<std::sync::Arc<RenderImage>,String> {
    thread_local! {static CACHE:std::cell::RefCell<std::collections::VecDeque<(std::sync::Arc<Vec<u8>>,std::sync::Arc<RenderImage>)>>=const {std::cell::RefCell::new(std::collections::VecDeque::new())};}
    CACHE.with(|cache| {let mut cache=cache.borrow_mut(); if let Some((_,image))=cache.iter().find(|(p,_)|std::sync::Arc::ptr_eq(p,&png)) {return Ok(image.clone());}
        let mut data=image::load_from_memory(&png).map_err(|e|e.to_string())?.into_rgba8(); for p in data.pixels_mut() {p.0.swap(0,2);} let image=std::sync::Arc::new(RenderImage::new(vec![image::Frame::new(data)])); cache.push_back((png,image.clone())); while cache.len()>12 {cache.pop_front();} Ok(image)
    })
}

pub(super) fn box_color(s: &str) -> Option<Hsla> {
    let h = s.strip_prefix('#').unwrap_or(s);
    if h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        return u32::from_str_radix(h, 16).ok().map(crate::theme::c);
    }
    crate::editor_theme::callout_bg(s)
}

#[cfg(test)]
pub(super) fn header_footer_lines_for_page(setup: &crate::page::PageSetup, number: usize, total: usize, section_first: bool) -> Option<(Vec<String>, Vec<String>)> {
    let effective = setup.effective_header_footer_for_page(number, section_first);
    if effective.first && effective.header.is_empty() && effective.footer.is_empty() { return None; }
    Some((effective.header.render_lines(number, total), effective.footer.render_lines(number, total)))
}

fn header_footer_story(story: &super::hf::Story, editing: bool, zoom: f32) -> AnyElement {
    const EDIT_PAD: f32 = 4.;
    let mut layer = div().absolute().top(px((story.y - if editing { EDIT_PAD } else { 0. }) * zoom))
        .left(px(story.x * zoom)).w(px(story.width * zoom))
        .h(px((story.height + if editing { EDIT_PAD * 2. } else { 0. }) * zoom));
    if editing {
        layer = layer.rounded(px(2.)).bg(theme::light(Theme::selection)).border_1().border_color(Theme::caret());
    }
    for row in &story.rows {
        for placement in &row.parts {
            let (left, top) = ((placement.x + if editing { EDIT_PAD } else { 0. }) * zoom,
                (row.y + placement.y + if editing { EDIT_PAD } else { 0. }) * zoom);
            let item = match &placement.content {
                super::hf::Content::Text { text, placeholder } => div().absolute().left(px(left)).top(px(top))
                    .w(px(placement.width * zoom)).h(px(placement.height * zoom))
                    .text_size(px(10. * zoom)).line_height(px(14. * zoom))
                    .text_color(if *placeholder { Theme::text_caption() } else if editing { Theme::text() } else { Theme::text_caption() })
                    .child(text.clone()).into_any_element(),
                super::hf::Content::Image(image) => div().absolute().left(px(left)).top(px(top))
                    .w(px(placement.width * zoom)).h(px(placement.height * zoom))
                    .child(images::header_footer_image_el(&image.src, Some(placement.width), Some(placement.height), image.crop, zoom))
                    .into_any_element(),
            };
            layer = layer.child(item);
        }
    }
    layer.into_any_element()
}

/// Paints a border stroke. A straight one fills whole device pixels: a path
/// thinner than a pixel may cover no pixel's center and vanish.
fn paint_stroke(s: &super::page_deco::Stroke, origin: Point<Pixels>, zoom: f32, ink: Hsla, window: &mut Window) {
    let at = |(x, y): (f32, f32)| origin + point(px(x * zoom), px(y * zoom));
    let scale = window.scale_factor();
    if let [a, b] = s.pts[..] {
        let device = |p: Point<Pixels>| (f32::from(p.x) * scale, f32::from(p.y) * scale);
        if let Some((x, y, w, h)) = super::page_deco::pixel_rect(device(at(a)), device(at(b)), s.width * zoom * scale) {
            let d = |v: f32| px(v / scale);
            return window.paint_quad(fill(Bounds::new(point(d(x), d(y)), size(d(w), d(h))), ink));
        }
    }
    let mut p = PathBuilder::stroke(px((s.width * zoom).max(1. / scale)));
    for (i, q) in s.pts.iter().enumerate() { if i == 0 { p.move_to(at(*q)); } else { p.line_to(at(*q)); } }
    if let Ok(path) = p.build() { window.paint_path(path, ink); }
}

/// 水印 on the canvas: the rotated text raster (or flat text when no outline
/// font has the glyphs), or the picture, faded, centred in the text area.
fn watermark_el(mark: &crate::page::Watermark, page: &layout::Page, zoom: f32) -> AnyElement {
    let m = page.setup.margins;
    let (cw, ch) = (page.content_w, page.content_h);
    let layer = div().absolute().left(px(m.left * zoom)).top(px(m.top * zoom)).w(px(cw * zoom)).h(px(ch * zoom));
    match mark {
        crate::page::Watermark::Text { text, font, .. } => {
            let Some(geom) = pureoffice_core::watermark::text_mark(mark, cw, ch) else { return div().into_any_element() };
            if let Ok(png) = pureoffice_core::watermark::raster(text, font, &geom, cw, ch) && let Ok(image) = art_image(png) {
                return layer.child(img(image).size_full().object_fit(ObjectFit::Fill)).into_any_element();
            }
            layer.flex().items_center().justify_center().opacity(geom.alpha).text_size(px(geom.size * zoom)).text_color(rgb(geom.color)).font_family(crate::fonts::drawn(font).to_string()).child(text.clone()).into_any_element()
        }
        crate::page::Watermark::Image { src, scale, washout } => {
            let natural = images::natural_size(src).unwrap_or((cw, ch));
            let (x, y, w, h) = pureoffice_core::watermark::image_box(*scale, natural, cw, ch);
            layer.child(div().absolute().left(px(x * zoom)).top(px(y * zoom)).opacity(pureoffice_core::watermark::image_alpha(*washout))
                .child(images::header_footer_image_el(src, Some(w), Some(h), None, zoom))).into_any_element()
        }
    }
}

/// One sheet, its header/footer and everything placed on it.
pub fn paint_page(view: &WriterView, page: &layout::Page, number: usize, total: usize, zoom: f32, cx: &mut Context<WriterView>) -> AnyElement {
    let setup = &page.setup;
    let (page_w, page_h) = setup.size_px();
    let m = setup.margins;
    // 页面颜色 is document-wide (the document setup, not the section's).
    let paper: Hsla = view.page_setup().page_color.map(|c| rgb(c).into()).unwrap_or(white());
    let mut sheet = div().relative().flex_none().w(px(page_w * zoom)).h(px(page_h * zoom)).bg(paper).shadow(theme::shadow_panel());

    for (section_ix, section_id) in page.section_ends.iter().copied().enumerate() {
        sheet = sheet.child(
            div()
                .absolute()
                .right(px(8. * zoom))
                .bottom(px((4. + section_ix as f32 * 28.) * zoom))
                .px(px(6. * zoom))
                .py(px(2. * zoom))
                .rounded(px(3. * zoom))
                .border_1()
                .border_color(Theme::line_border())
                .bg(white())
                .text_size(px(10. * zoom))
                .text_color(Theme::text_caption())
                .cursor_pointer()
                .child(crate::settings::text("分节设置"))
                .on_mouse_down(MouseButton::Left, cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    if event.click_count == 1 {
                        cx.stop_propagation();
                        view.open_section_setup(section_id, window, cx);
                    }
                })),
        );
    }

    let editing = |footer: bool| view.hf_edit.is_some_and(|edit| edit.page == number - 1 && edit.footer == footer);
    let edit_header = editing(false);
    let edit_footer = editing(true);
    let hf = super::hf::page_layout(setup, number, total, page.section_first, edit_header, edit_footer);
    if hf.header.visible { sheet = sheet.child(header_footer_story(&hf.header, edit_header, zoom)); }
    if hf.footer.visible { sheet = sheet.child(header_footer_story(&hf.footer, edit_footer, zoom)); }
    // 水印 (document-wide, behind the text), 页面边框 and 分隔线.
    if page.note_title.is_none() && let Some(mark) = &view.page_setup().watermark {
        sheet = sheet.child(watermark_el(mark, page, zoom));
    }
    let mut strokes = page.setup.borders.as_ref().map(|b| super::page_deco::border_strokes(b, setup, page.section_first)).unwrap_or_default();
    let border_ink: Hsla = page.setup.borders.as_ref().map_or(Theme::text(), |b| rgb(b.line.color).into());
    let rules: Vec<_> = super::page_deco::column_rules(page).into_iter().map(|(x, y0, y1)| super::page_deco::Stroke { pts: vec![(x, y0), (x, y1)], width: 0.75 }).collect();
    let rule_from = strokes.len();
    strokes.extend(rules);
    if !strokes.is_empty() {
        let rule_ink: Hsla = Theme::text();
        sheet = sheet.child(canvas(|_, _, _| {}, move |b, _, window, _| {
            for (i, s) in strokes.iter().enumerate() { paint_stroke(s, b.origin, zoom, if i < rule_from { border_ink } else { rule_ink }, window); }
        }).absolute().top_0().left_0().size_full());
    }

    let paint_placed = |view: &WriterView, placed: &layout::Placed, sheet: Div, zoom: f32, cx: &mut Context<WriterView>| {
        let Some(block) = view.core.block(placed.id) else { return sheet };
        let sheet = sheet.when(layout::revised(block), |d| d.child(div().absolute().left(px((m.left - layout::CHANGE_BAR) * zoom)).top(px((m.top + placed.y) * zoom))
            .w(px((1.5 * zoom).max(1.))).h(px(placed.height() * zoom)).bg(theme::c(craft::N500))));
        let mut col = div()
            .absolute()
            .left(px((m.left + placed.x) * zoom))
            .top(px((m.top + placed.y) * zoom))
            .w(px((page.content_w - placed.x - placed.indent_right.max(0.)).max(8.) * zoom));
        if placed.atomic {
            // In a column the rest of the text area is right indent.
            col = col.child(paint_atomic(view, block, placed, page.content_w - placed.indent_right.max(0.), zoom, cx));
        } else {
            // 底纹 (`w:pPr/w:shd`): the swatch color the DOCX writer uses.
            if let Some(bg) = block.bg.as_ref().filter(|_| block.kind.has_text()).and_then(|n| theme::bg_swatch(&n.0)) {
                col = col.bg(bg);
            }
            let mut row = div().flex().items_start().w_full();
            if placed.style.marker > 0. { row = row.child(marker_el(placed.marker.clone(), &placed.style, zoom)); }
            let mut lines = div().flex().flex_col().flex_1().min_w_0();
            for (i, line) in placed.lines.iter().enumerate() {
                lines = lines.child(paint_line(view, block, line, placed, i == 0, i + 1 == placed.lines.len(), zoom));
            }
            col = col.child(row.child(lines));
            // 首字下沉: the letter over the first rows (or in the margin).
            if let Some(g) = layout::drop_cap(block, &placed.style).filter(|_| !placed.continued) {
                let m = block.text.marks_at(0);
                let ink = m.color_hex.map(|c| Hsla::from(rgb(c))).or_else(|| m.text_color.as_ref().and_then(|n| theme::text_color(&n.0))).unwrap_or_else(Theme::text);
                let font = block.ext.as_ref().and_then(|e| e.drop_cap.as_ref()).and_then(|d| d.font.clone()).or(m.font.clone());
                let x = if g.margin { -(g.size * 0.8 + 4.) } else { placed.indent_first.max(0.) } + if placed.marker.is_some() { placed.style.marker } else { 0. };
                col = col.child(div().absolute().left(px(x * zoom)).top(px(-g.size * 0.08 * zoom)).text_size(px(g.size * zoom)).line_height(px(g.size * 1.15 * zoom)).text_color(ink)
                    .when_some(font, |d, f| d.font_family(crate::fonts::drawn(&f).to_string())).when(m.bold, |d| d.font_weight(FontWeight::BOLD)).child(block.text.text[..g.len].to_string()));
            }
            // 段落边框 around the text (drawn past the column into the spacing).
            if let Some(bd) = block.ext.as_ref().and_then(|e| e.borders.clone()) {
                let (w, h) = ((page.content_w - placed.x - placed.indent_right.max(0.)).max(8.), placed.height());
                let ink = theme::c(bd.line.color);
                col = col.child(canvas(|_, _, _| {}, move |b, _, window, _| {
                    for s in super::page_deco::para_border_strokes(&bd, (0., 0., w, h)) { paint_stroke(&s, b.origin, zoom, ink, window); }
                }).absolute().top_0().left_0().size_full());
            }
        }
        sheet.child(col)
    };

    for f in page.frames() { sheet = sheet.children(frame_el(view, &f, (m.left, m.top), zoom)); }

    // task-30 环绕: 衬于文字下方 floats paint under the content, everything
    // else on top of it.
    let mut floats: Vec<&layout::Placed> = vec![];
    for band in &page.bands {
        for placed in &band.placements {
            if placed.overlay
                && view.core.block(placed.id).is_some_and(|b| matches!(b.kind, BlockKind::Image { wrap: Some(crate::model::ImageWrap::Behind), .. }))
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

    let note_spec=spec_for(&super::notes::style(),zoom);
    if let Some(title)=page.note_title {
        sheet=sheet.child(div().absolute().left(px(m.left*zoom)).top(px(m.top*zoom)).text_size(px(10.5*zoom)).text_color(Theme::text()).child(crate::fd::bi(title)));
    } else if let Some(first)=page.notes.first() {
        sheet=sheet.child(div().absolute().left(px(m.left*zoom)).top(px((m.top+first.y-6.)*zoom)).h(px(zoom)).w(px(120.*zoom)).bg(Theme::line_border()));
    }
    for note in &page.notes {
        let pos=note.pos;
        let (text,runs,size,h)=(SharedString::from(note.text.text.clone()),build_runs(&note.text,&note_spec,None,None),note_spec.size,px(note.h*zoom));
        let text=canvas(|_,_,_|(),move|b,_,window,cx| {let line=shape_zoomed(text,size,zoom,&runs,window.text_system());let _=line.paint_background(b.origin,h,window,cx);let _=line.paint(b.origin,h,window,cx);}).size_full();
        sheet=sheet.child(div().absolute().left(px(m.left*zoom)).top(px((m.top+note.y)*zoom))
            .w(px(page.content_w*zoom)).h(px(note.h*zoom)).cursor_pointer().child(text)
            .on_mouse_down(MouseButton::Left,cx.listener(move|v,ev:&MouseDownEvent,window,cx| {
                cx.stop_propagation();
                if ev.click_count==2 {v.open_note_edit(pos,window,cx);}
                else {v.core.sel=crate::editor::core::Selection::caret(pos);v.core.reveal_caret();v.autoscroll_pending=true;cx.notify();}
            })));
    }
    sheet.into_any_element()
}

/// Above the first sheet and below the last.
pub const STACK_PAD: f32 = 22.;
/// The scrollable stack of sheets, at most `view_h` px of it showing. Sheets
/// out of sight are left empty, one box for all in a row, except those whose
/// lines and boxes something else needs (`WriterView::needed_pages`).
pub fn render_pages(view: &WriterView, zoom: f32, view_h: f32, cx: &mut Context<WriterView>) -> AnyElement {
    let total = view.pages.len().max(1);
    let max_page_w = view.largest_page().0;
    let mut stack = div().flex().flex_col().items_center().gap(px(PAGE_GAP)).py(px(STACK_PAD)).w_full().min_w(px(max_page_w*zoom+2.*SHEET_PAD));
    let heights: Vec<f32> = view.pages.pages.iter().map(|page| page.setup.size_px().1 * zoom).collect();
    let near = crate::ui::in_sight(&heights, STACK_PAD, PAGE_GAP, -f32::from(view.scroll.offset().y), view_h);
    let needed = view.needed_pages();
    // Where the last box put in ends, and the last page: added up as the layout does, so that a box
    // for many pages leaves the next one where they would, to the pixel.
    let (mut end, mut y) = (STACK_PAD, STACK_PAD);
    let gap = |after: f32| if after == STACK_PAD { 0. } else { PAGE_GAP };
    let room = |end: f32, y: f32| (y > end).then(|| div().flex_none().h(px(y - end - gap(end))));
    for (i, page) in view.pages.pages.iter().enumerate() {
        let next = y + (gap(y) + heights[i]);
        if near.contains(&i) || needed.contains(&i) {
            stack = stack.children(room(end, y)).child(paint_page(view, page, i + 1, total, zoom, cx));
            end = next;
        }
        y = next;
    }
    stack.children(room(end, y)).into_any_element()
}

/// Page-area background: the grey desk the sheets sit on.
pub fn desk() -> Hsla {
    crate::theme::c(craft::N200)
}

/// The status bar's fields.
pub fn status_text(view: &WriterView) -> Vec<String> {
    let words = view.document_word_count();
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
    fn measured_hit(block:&super::Block,line:&super::Line,zoom:f32,align:crate::model::Align)->super::LineHit {
        use super::*;let mut stops=vec![];let mut advance=px(0.);for seg in line_segments(block,line,&layout::run_style(&block.kind,0),zoom) {let mut xs=vec![];let mut width=px(0.);for (i,g) in seg.rich.text.grapheme_indices(true) {xs.push((i,width));width+=px(seg.size*if g=="W" {0.9} else {0.5});}xs.push((seg.rich.len(),width));let local=caret_stops(&seg.rich.text,&seg.rich.text,width,|i|xs.iter().find(|(at,_)|*at>=i).unwrap().1);for (i,x) in local {stops.push((seg.rel_start+i,advance+x));}advance+=width;}stops.dedup_by_key(|(i,_)|*i);let bounds=Bounds::new(point(px(100.),px(50.)),size(px(900.*zoom),px(line.h*zoom)));LineHit {block:block.id,start:line.start,end:line.end,bounds,down:false,dx:line_dx(align,bounds.size.width,advance,px(12.*zoom)),stops}
    }

    #[test]
    fn inline_hit_end_and_midpoints_share_painted_caret_selection_positions() {
        use super::*;use crate::model::{Marks,Vert};let mut rt=RichText::default();rt.push("WRITER-RED-544",Marks {size:Some(40.),..Default::default()});let block=Block::new(BlockKind::Text,rt);let line=Line {start:0,end:block.text.len(),h:70.};
        for zoom in [1.,2.] {for align in [crate::model::Align::Left,crate::model::Align::Center,crate::model::Align::Right] {let hit=measured_hit(&block,&line,zoom,align);let origin=hit.bounds.left();let end=hit.x_at(line.end);let before=hit.x_at(line.end-1);assert_eq!(hit.offset_at(origin+end+px(8.*zoom)),line.end);let anchor=hit.offset_at(origin+before+(end-before)*0.95);assert_eq!(anchor,line.end);assert_eq!(hit.offset_at(origin+before+(end-before)*0.1),line.end-1);assert_eq!(hit.offset_at(origin+hit.x_at(0)-px(8.)),0);for pair in hit.stops.windows(2) {let mid=origin+hit.dx+(pair[0].1+pair[1].1)/2.;assert_eq!(hit.offset_at(mid-px(0.1)),pair[0].0);assert_eq!(hit.offset_at(mid+px(0.1)),pair[1].0);}let mut head=anchor;for _ in 0..3 {head=crate::editor::core::prev_grapheme(&block.text.text,head);}assert_eq!(&block.text.text[head..anchor],"544");let p=Painted {segs:vec![],eqs:vec![],total_w:end,selection:Some((line.end-3,line.end)),caret:Some(line.end),pilcrow:None,hit:hit.clone()};assert_eq!(x_for_rel(&p,line.end)+hit.dx,end);assert_eq!(x_for_rel(&p,line.end)-x_for_rel(&p,line.end-3),hit.x_at(line.end)-hit.x_at(line.end-3));}}
        let mut rt=RichText::default();rt.push("prefix ",Marks::default());rt.push("中e\u{301}",Marks {size:Some(40.),..Default::default()});rt.push("2",Marks {size:Some(14.),vert:Some(Vert::Superscript),..Default::default()});let b=Block::new(BlockKind::Text,rt);let line=Line {start:7,end:b.text.len(),h:80.};for zoom in [1.,2.] {let h=measured_hit(&b,&line,zoom,crate::model::Align::Left);for &(i,_) in &h.stops {let off=line.start+i;assert!(b.text.text.is_char_boundary(off));assert_ne!(off,11);assert_eq!(h.offset_at(h.bounds.left()+h.x_at(off)),off);}assert_eq!(h.offset_at(h.bounds.right()+px(100.)),line.end);}
    }

    #[test]
    fn caret_stops_empty_and_inline_object_labels_keep_source_byte_boundaries() {
        use super::*;assert_eq!(caret_stops("","",px(0.),|_|px(0.)),vec![(0,px(0.))]);for display in ["1","123","注"] {assert_eq!(caret_stops("\u{fffc}",display,px(30.),|_|panic!("objects use endpoints")),vec![(0,px(0.)),(3,px(30.))]);}let b=Block::text("");let line=Line {start:0,end:0,h:22.};let h=measured_hit(&b,&line,2.,crate::model::Align::Left);assert_eq!(h.offset_at(px(-100.)),0);assert_eq!(h.offset_at(px(9999.)),0);let clustered=LineHit {end:2,stops:vec![(0,px(0.)),(1,px(20.)),(2,px(20.))],..h};assert_eq!(clustered.offset_at(clustered.bounds.left()+clustered.dx+px(21.)),2);
    }

    /// At every zoom a line fits the width it was broken for.
    #[cfg(target_os = "macos")]
    #[test]
    fn zoomed_lines_end_where_they_were_broken() {
        use super::*;
        use crate::model::Marks;
        let system = gpui::mac_text_system();
        let style = layout::run_style(&BlockKind::Text, 0);
        let mut rt = RichText::default();
        for i in 0..6 { rt.push("The quick brown fox jumps over the ", Marks::default()); rt.push("lazy dog, ", Marks { bold: i % 2 == 0, italic: i % 2 == 1, ..Default::default() }); }
        let lines = layout::rich_lines(&rt, &style, 540., &mut |text, marks, size| shape_metrics(text, marks, size, &style, &system));
        assert!(lines.len() > 3);
        for zoom in [0.25, BASE_SCALE, 1., 2.] {
            let spec = spec_for(&style, zoom);
            for l in &lines {
                let rich = slice_rich(&rt, l.start..l.end);
                let shaped = shape_zoomed(rich.text.clone().into(), spec.size, zoom, &build_runs(&rich, &spec, None, None), &system);
                assert!(f32::from(shaped.x_for_index(rich.text.trim_end().len())) <= 541. * zoom, "{zoom} {:?}", rich.text);
            }
        }
    }

    #[test]
    fn inline_highlight_rects_follow_styles_sizes_scripts_and_clipped_ranges() {
        use super::*;use crate::model::{Marks,ColorName,Vert};
        let color=theme::bg_color("light-yellow").unwrap();let mut rt=RichText::default();rt.push("A",Marks::default());rt.push("中",Marks {bg_color:Some(ColorName("light-yellow".into())),bold:true,italic:true,underline:true,size:Some(14.),..Default::default()});rt.push("2",Marks {bg_color:Some(ColorName("light-yellow".into())),size:Some(40.),vert:Some(Vert::Superscript),..Default::default()});
        let block=Block::new(BlockKind::Text,rt.clone());let line=Line {start:0,end:rt.len(),h:100.};for zoom in [1.,2.] {let segs=line_segments(&block,&line,&layout::run_style(&BlockKind::Text,0),zoom);assert_eq!(segs.len(),3);for seg in segs {let spec=spec_for(&RunStyle {size:seg.size/zoom,..layout::run_style(&BlockKind::Text,0)},zoom);let runs=build_runs(&seg.rich,&spec,None,None);let dy=layout::vert_offset(seg.vert,seg.size);let origin=point(px(30.*zoom),px(100.*zoom+dy-seg.size*0.8));let rects=highlight_rects(&runs,origin,px(seg.size),|offset|px(offset as f32*7.*zoom));if seg.rich.text=="A" {assert!(rects.is_empty());} else {assert_eq!(rects.len(),1);assert_eq!(rects[0].1,color);assert_eq!(rects[0].0.origin,origin);assert_eq!(rects[0].0.size.height,px(seg.size));assert_eq!(rects[0].0.size.width,px(seg.rich.len() as f32*7.*zoom));}}}
        let spec=spec_for(&layout::run_style(&BlockKind::Text,0),1.);let clipped=slice_rich(&rt,1..4);let runs=build_runs(&clipped,&spec,None,None);let rects=highlight_rects(&runs,point(px(4.),px(5.)),px(20.),|i|px(i as f32));assert_eq!(rects.len(),1);assert_eq!(rects[0].0.size.width,px(3.));assert!(highlight_rects(&runs,point(px(0.),px(0.)),px(0.),|_|px(0.)).is_empty());assert!(highlight_rects(&[],point(px(0.),px(0.)),px(20.),|_|px(0.)).is_empty());let mut invalid=RichText::default();invalid.push("x",Marks {bg_color:Some(ColorName("not-a-color".into())),..Default::default()});assert!(highlight_rects(&build_runs(&invalid,&spec,None,None),point(px(0.),px(0.)),px(20.),|i|px(i as f32)).is_empty());
    }

    #[test]
    fn wordart_palette_is_opaque_native_ink_not_callout_background() {
        use super::*; use crate::model::{WordArt,WordArtWarp};
        let art=WordArt {warp:WordArtWarp::CurveUp,..Default::default()};
        let c=gpui::Rgba::from(word_art_color("blue")); assert_eq!(((c.r*255.).round() as u8,(c.g*255.).round() as u8,(c.b*255.).round() as u8,c.a),(78,131,253,1.));
        let png=word_art_png(&art,"WAVE",320.,90.).unwrap(); let img=image::load_from_memory(&png).unwrap().into_rgba8(); assert!(img.pixels().filter(|p|p.0==[78,131,253,255]).count()>100);
    }
    #[test]
    fn writer_zoom_steps_use_logical_percentage() {
        use super::*; let mut current=1.;
        for i in 1..=10 {current=next_zoom(current,BASE_SCALE,0.1); assert!((current-(1.+i as f32*0.1)).abs()<0.0001);}
        assert_eq!(next_zoom(current,BASE_SCALE*current,0.1),2.); assert_eq!(next_zoom(current,BASE_SCALE*current,-0.1),1.9);
        assert_eq!(next_zoom(0.,BASE_SCALE*0.8,0.1),0.9); assert_eq!(next_zoom(0.25,BASE_SCALE*0.25,-0.1),0.25);
    }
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
