//! The writer's pagination engine: flow the block tree into pages.
//!
//! Deliberately free of GPUI and of any text shaper — line breaking is a
//! width estimate (CJK = 1em, Latin = 0.5em) so `paginate` is deterministic and
//! unit tested. `render` paints what this module placed; M1.5 replaces the
//! estimate with real shaping (`Window::text_system`), which only changes
//! `para_lines` and the numbers, not the page model.
//!
//! Structures follow the reference implementation's names (`Pages`, `Band`,
//! `Chunk`, `Line`, `Placed`, `can_break`, `paginate`): a page is a list of
//! bands, a band is a run of chunks that must stay together, a chunk is a
//! (possibly split) block, a line is a byte range inside that block's text.
//!
//! This file measures blocks (`lay`); `flow` puts them on pages, and after an
//! edit measures and places again only what changed.

use super::images;
#[cfg(test)]
pub use super::flow::paginate;
use crate::editor::core::ordered_marker;
use crate::model::{Align, Block, BlockId, BlockKind};
#[cfg(test)]
use crate::model::Document;
use crate::page::PageSetup;
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

/// Metrics of one paragraph style, in px at 96 dpi.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunStyle {
    pub size: f32,
    pub line: f32,
    /// Space above the block (dropped at the top of a page).
    pub before: f32,
    /// Space below the block.
    pub after: f32,
    /// Left indent inside the text column.
    pub indent: f32,
    /// Room for a list marker between the indent and the text.
    pub marker: f32,
    pub bold: bool,
    pub mono: bool,
    /// Draw the caret/list marker in this style.
    pub strike: bool,
    /// Text colour overriding the theme's (a 表格样式 header).
    pub ink: Option<u32>,
}

impl RunStyle {
    pub(super) fn new(size: f32, line: f32, before: f32, after: f32) -> Self {
        RunStyle { size, line, before, after, indent: 0., marker: 0., bold: false, mono: false, strike: false, ink: None }
    }
}

/// Body text: 五号 (10.5 pt ≈ 14 px), 1.5 line spacing (21 px, rounded to 22).
pub const BODY_SIZE: f32 = 14.;
pub const BODY_LINE: f32 = 22.;

pub fn vert_offset(vert:Option<crate::model::Vert>,size:f32)->f32 {match vert {Some(crate::model::Vert::Superscript)=>-size*0.32,Some(crate::model::Vert::Subscript)=>size*0.22,None=>0.}}

pub fn line_box(line:f32,runs:impl Iterator<Item=(f32,f32,f32)>)->(f32,f32) {
    let (mut up,mut down)=(0f32,0f32);for (asc,desc,dy) in runs {up=up.max(asc-dy);down=down.max(desc+dy);}let h=line.max(up+down);(h,(h-up-down)/2.+up)
}

pub fn rich_lines(rt:&crate::model::RichText,style:&RunStyle,width:f32,measure:&mut impl FnMut(&str,&crate::model::Marks,f32)->(f32,f32,f32))->Vec<Line> {rich_lines_tabbed(rt,style,width,None,measure)}

/// 制表位 interval when no custom stop is ahead (settings.xml `w:defaultTabStop` 420 twips).
pub const DEFAULT_TAB: f32 = 28.;

/// The stop a tab at `x` (px from the text column's left edge) jumps to.
pub fn next_tab(stops: &[crate::model::TabStop], x: f32) -> (f32, crate::model::TabAlign, crate::model::TabLeader) {
    if let Some(t) = stops.iter().find(|t| t.pos > x + 0.5) { return (t.pos, t.align, t.leader); }
    (((x + 0.5) / DEFAULT_TAB).floor() * DEFAULT_TAB + DEFAULT_TAB, crate::model::TabAlign::Left, crate::model::TabLeader::None)
}

/// One piece of a tabbed line: a tab, or text `w` wide whose decimal point
/// (if any) sits `dec` in.
#[derive(Clone, Copy, Debug)]
pub struct TabPiece { pub tab: bool, pub w: f32, pub dec: Option<f32> }

/// Lay out a line's pieces against its 制表位: each piece's x (from the
/// line's start) and width, plus each tab's leader. `origin` is the line
/// start from the text column edge; tabs never run past `limit`.
pub fn tab_positions(origin: f32, stops: &[crate::model::TabStop], pieces: &[TabPiece], limit: f32) -> Vec<(f32, f32, crate::model::TabLeader)> {
    use crate::model::{TabAlign, TabLeader};
    let mut out = Vec::with_capacity(pieces.len());
    let mut x = 0f32;
    for (i, p) in pieces.iter().enumerate() {
        if !p.tab { out.push((x, p.w, TabLeader::None)); x += p.w; continue; }
        let (stop, align, leader) = next_tab(stops, origin + x);
        let group = pieces[i + 1..].iter().take_while(|p| !p.tab);
        let w: f32 = group.clone().map(|p| p.w).sum();
        let dec = { let mut acc = 0.; let mut found = None; for p in group { if let Some(d) = p.dec { found = Some(acc + d); break; } acc += p.w; } found.unwrap_or(w) };
        let start = stop - origin - match align { TabAlign::Left => 0., TabAlign::Center => w / 2., TabAlign::Right => w, TabAlign::Decimal => dec };
        let tw = (start - x).max(0.).min((limit - x).max(0.));
        out.push((x, tw, leader));
        x += tw;
    }
    out
}

/// `rich_lines` with 制表位: `tabs` = (stops, first-line origin, origin of
/// the other lines). Tabs advance as left stops (right/centre stops only
/// ever pull text back, so the wrap stays safe).
pub fn rich_lines_tabbed(rt:&crate::model::RichText,style:&RunStyle,width:f32,tabs:Option<(&[crate::model::TabStop],f32,f32)>,measure:&mut impl FnMut(&str,&crate::model::Marks,f32)->(f32,f32,f32))->Vec<Line> {
    let mut out=vec![];let mut start=0;let (mut used,mut up,mut down)=(0f32,0f32,0f32);let width=width.max(1.);
    let tab_w=|used:f32,first:bool|tabs.map(|(stops,o0,o1)|{let o=if first {o0} else {o1};(next_tab(stops,o+used).0-o-used).min((width-used).max(0.))});
    for (range,m) in rt.spans() {let size=m.size.filter(|v|v.is_finite()&&*v>0.).map(|v|v*crate::page::PX_PER_PT).unwrap_or(style.size);let dy=vert_offset(m.vert,size);
        for (off,word) in rt.text[range.clone()].split_word_bound_indices() {
            let at=range.start+off;
            let mut add=|at:usize,text:&str,metrics:(f32,f32,f32)| {let (mut w,asc,desc)=metrics;if text=="\n"||text=="\r\n" {up=up.max(asc-dy);down=down.max(desc+dy);out.push(Line {start,end:at,h:style.line.max(up+down)});start=at+text.len();used=0.;up=0.;down=0.;return;}
                if text=="\t"&&let Some(t)=tab_w(used,out.is_empty()) {w=t;if used>=width&&at>start {out.push(Line {start,end:at,h:style.line.max(up+down)});start=at;used=0.;up=0.;down=0.;w=tab_w(0.,false).unwrap_or(w);}}
                if used+w>width&&at>start {out.push(Line {start,end:at,h:style.line.max(up+down)});start=at;used=0.;up=0.;down=0.;}used+=w;up=up.max(asc-dy);down=down.max(desc+dy);};
            let metrics=measure(if word=="\n"||word=="\r\n" {" "} else {word},m,size);if metrics.0>width&&word!="\n"&&word!="\r\n" {for (i,g) in word.grapheme_indices(true) {add(at+i,g,measure(g,m,size));}} else {add(at,word,metrics);}
        }
    }
    if start==rt.len() {let m=rt.marks_at(rt.len());let size=m.size.filter(|v|v.is_finite()&&*v>0.).map(|v|v*crate::page::PX_PER_PT).unwrap_or(style.size);let (_,a,d)=measure(" ",&m,size);let dy=vert_offset(m.vert,size);up=a-dy;down=d+dy;}
    out.push(Line {start,end:rt.text.len(),h:style.line.max(up+down)});out
}

pub fn run_style(kind: &BlockKind, depth: usize) -> RunStyle {
    let mut s = match kind {
        BlockKind::Heading { level, .. } => match level {
            1 => RunStyle { bold: true, ..RunStyle::new(22., 32., 24., 12.) },
            2 => RunStyle { bold: true, ..RunStyle::new(18., 28., 20., 10.) },
            3 => RunStyle { bold: true, ..RunStyle::new(16., 24., 14., 8.) },
            _ => RunStyle { bold: true, ..RunStyle::new(BODY_SIZE, BODY_LINE, 10., 6.) },
        },
        BlockKind::Code { .. } => RunStyle { mono: true, indent: 0., ..RunStyle::new(12., 20., 8., 8.) },
        BlockKind::Quote | BlockKind::Callout { .. } => RunStyle::new(BODY_SIZE, BODY_LINE, 8., 8.),
        BlockKind::Todo { done: true } => RunStyle { strike: true, ..RunStyle::new(BODY_SIZE, BODY_LINE, 2., 2.) },
        BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. } => RunStyle::new(BODY_SIZE, BODY_LINE, 2., 2.),
        BlockKind::Text => RunStyle::new(BODY_SIZE, BODY_LINE, 6., 6.),
        _ => RunStyle::new(BODY_SIZE, BODY_LINE, 6., 6.),
    };
    // List nesting: 18 px per level, plus room for the marker.
    if kind.is_list() || (depth > 0 && kind.nests()) {
        s.indent += 18. * depth as f32;
    }
    if kind.is_list() { s.marker = MARKER_W; }
    s
}

/// One laid-out line of a chunk: the byte range inside `Block::text`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub start: usize,
    pub end: usize,
    /// Row height (unzoomed px); `0.` means the paragraph's `style.line`.
    /// Equations make their row taller (M4-equation).
    pub h: f32,
}

impl Line {
    /// The row's height: `h` when the measurer filled it, else the default.
    pub fn h_or(&self, line: f32) -> f32 {
        if self.h > 0. { self.h } else { line }
    }
}

/// A block, or the part of one that fits on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub id: BlockId,
    pub style: RunStyle,
    /// The lines this placement draws (byte ranges); empty for atomic blocks.
    pub lines: Vec<Line>,
    /// Top of the chunk inside the text column.
    pub y: f32,
    pub x: f32,
    /// Bullet / number / checkbox drawn before the first line. Its room
    /// (`style.marker`) is kept on the pages the item runs on to as well.
    pub marker: Option<String>,
    /// Block that cannot be split (table, image, divider); `h` is its height.
    pub atomic: bool,
    /// task-30: an image with `wrap` — anchored at `y` but consuming no flow
    /// height (浮于/衬于文字下方; 四周型 also narrows the rows after it via
    /// `indent_right` until the picture's bottom passes).
    pub overlay: bool,
    pub h: f32,
    /// Tail of a chunk that started on the previous page.
    pub continued: bool,
    /// Paragraph alignment (`Block.align`), applied when painting the line.
    pub align: Align,
    /// 首行缩进 and 右缩进 (px), applied when painting the lines.
    pub indent_first: f32,
    pub indent_right: f32,
    /// What this page has of a table that takes more than one.
    pub part: Option<TablePart>,
    /// A heading row shown again: only to be read there.
    pub again: bool,
    /// The 引用 and 高亮块 it is in.
    pub frames: Vec<Frame>,
}

/// A table from `from` down to `to`, under its heading rows (`head` tall) if they are shown again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TablePart { pub from: f32, pub to: f32, pub head: f32 }

impl TablePart {
    /// How far down in this part of the table something is that is `y` down in all of it.
    pub fn at(&self, y: f32) -> Option<f32> { (y > self.from - 0.01 && y < self.to - 0.01).then_some(y - self.from + self.head) }
}

impl Placed {
    pub fn height(&self) -> f32 {
        if self.atomic { self.h } else { self.lines.iter().map(|l| l.h_or(self.style.line)).sum() }
    }
}

/// A run of placements that must stay on one page (a heading and the first
/// line it introduces, a paragraph that fits whole, …).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Band {
    pub placements: Vec<Placed>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub bands: Vec<Band>,
    pub notes: Vec<super::notes::NoteLine>,
    pub note_title: Option<&'static str>,
    pub setup: Arc<PageSetup>,
    pub section_end: Option<BlockId>,
    pub section_ends: Vec<BlockId>,
    pub section_id: Option<BlockId>,
    pub section_targets: Vec<Option<BlockId>>,
    pub section_first: bool,
    pub content_w: f32,
    pub content_h: f32,
    /// Height used by the content on this page (for 超高块 overflow checks).
    pub used: f32,
}

/// A paragraph as it was measured: the line breaks hold for this text, style
/// and width.
#[derive(Clone, Debug)]
struct Measured { block: Block, style: RunStyle, width: f32, lines: Vec<Line> }

/// Breaks paragraphs into lines, or knows them from the blocks they replace:
/// shaping text is most of what a layout costs, and a change of one cell or
/// of an alignment leaves the other texts as they were.
pub struct Meter<'a> {
    measure: Measure<'a>,
    known: rustc_hash::FxHashMap<BlockId, Measured>,
    done: Vec<Measured>,
}

impl<'a> Meter<'a> {
    pub fn new(measure: Measure<'a>) -> Self { Meter { measure, known: Default::default(), done: vec![] } }

    /// The paragraphs of a block that is measured again, or gone.
    pub fn know(&mut self, laid: &Laid) { self.known.extend(laid.measured.iter().map(|m| (m.block.id, m.clone()))); }

    pub fn raw(&mut self) -> Measure<'_> { &mut *self.measure }

    /// Not known from before: what shows a number of the document (equations,
    /// notes) and tabs, whose stops are the paragraph's. An empty paragraph
    /// can stand for the marks waiting at the caret.
    fn lines(&mut self, b: &Block, style: &RunStyle, width: f32) -> Vec<Line> {
        if b.text.text.is_empty() || b.text.text.contains(['\u{fffc}', '\t']) { return (self.measure)(b, style, width) }
        let known = self.known.get(&b.id).filter(|m| m.width == width && m.style == *style && (m.block.same(b) || m.block.text == b.text)).map(|m| m.lines.clone());
        let lines = known.unwrap_or_else(|| (self.measure)(b, style, width));
        self.done.push(Measured { block: b.clone(), style: *style, width, lines: lines.clone() });
        lines
    }
}

#[derive(Clone, Debug, Default)]
pub struct Pages {
    pub pages: Vec<Page>,
    /// Kept for table splitting (M2) and the tests.
    #[allow(dead_code)]
    pub content_h: f32,
    /// Changes with anything pagination depends on.
    #[cfg(test)]
    pub fingerprint: u64,
    pub inlines: std::collections::HashMap<BlockId,Vec<Line>>,
    /// The rows of the tables, and one for a picture or another box in a cell.
    pub table_rows: std::collections::HashMap<BlockId,Vec<f32>>,
    /// First `katexEqnNo` per block: paint gives every equation the number
    /// measuring counted out.
    pub eq_nos: Arc<Numbers>,
    /// task-30: first footnote number per block (`notes::number`).
    pub note_nos: Arc<Numbers>,
    /// What the next layout goes on from.
    pub(super) kept: super::flow::Kept,
}

impl Pages {
    #[cfg(test)]
    pub fn content_w(&self) -> f32 {
        self.pages.iter().map(|page| page.content_w).fold(0f32, f32::max)
    }

    pub fn len(&self) -> usize {
        self.pages.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    /// How far down in its cell a block of a table is, at the line with `offset` in it.
    pub(super) fn in_cell(&self, table: BlockId, t: &crate::model::Table, (r, c): (usize, usize), id: BlockId, offset: usize) -> f32 {
        let Some((cell, rows)) = t.rows.get(r).and_then(|row| row.get(c)).zip(self.table_rows.get(&table)) else { return 0. };
        if goes_down(cell) { return 0. }
        let parts = cell_parts(cell, rows.iter().skip(r).take(cell.rowspan.max(1) as usize).sum(), &self.inlines, &self.table_rows);
        parts.iter().find(|p| p.para.block.id == id).map_or(0., |p| p.line_at(offset))
    }
}

/// Whether a block may be split across a page boundary.
pub fn can_break(kind: &BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::Text | BlockKind::Heading { .. } | BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. } | BlockKind::Code { .. } | BlockKind::Quote
    )
}

/// Estimate one line's width in px: CJK full width, Latin half, space a quarter.
/// Only the tests and the (unused) fallback measure path use this — the writer
/// shapes with GPUI's text system.
#[allow(dead_code)]
fn char_w(c: char, size: f32) -> f32 {
    match c {
        '\n' | '\r' => 0.,
        '\t' => size * 2.,
        ' ' => size * 0.28,
        c if (c as u32) < 0x2E80 => size * 0.52,
        _ => size,
    }
}

/// Break `text` into lines no wider than `width`, at spaces for Latin runs and
/// between characters otherwise. Never returns an empty list: an empty block
/// is one empty line. Tests use it; the writer uses real shaping.
#[allow(dead_code)]
pub fn para_lines(text: &str, style: &RunStyle, width: f32) -> Vec<Line> {
    let width = width.max(style.size * 2.);
    let mut out: Vec<Line> = vec![];
    let mut start = 0usize;
    let mut used = 0f32;
    let mut last_break: Option<usize> = None;
    for (i, c) in text.char_indices() {
        if c == '\n' {
            out.push(Line { start, end: i, h: 0. });
            start = i + 1;
            used = 0.;
            last_break = None;
            continue;
        }
        let w = char_w(c, style.size);
        if used + w > width && i > start {
            let cut = last_break.filter(|b| *b > start).unwrap_or(i);
            out.push(Line { start, end: cut, h: 0. });
            start = cut + usize::from(cut < text.len() && text.as_bytes().get(cut) == Some(&b' '));
            used = 0.;
            last_break = None;
            // Re-measure what is now the head of the new line.
            for ch in text[start..i].chars() {
                used += char_w(ch, style.size);
            }
        }
        if c == ' ' {
            last_break = Some(i + 1);
        }
        used += w;
    }
    out.push(Line { start, end: text.len(), h: 0. });
    out
}

/// One row of the flow: a block and its nesting depth (`nests()`/container
/// children become rows of their own, like the note editor does).
struct Row<'a> {
    block: &'a Block,
    depth: usize,
    /// How many lists it is in, which numbers are written after (1. a. i.).
    level: usize,
    item: Item,
    /// How much further in the lists around it have their text, for wide numbers, and the 高亮块 around it.
    inset: f32,
    /// Where what takes no indent of its own stands in the 引用 or 高亮块 around it, and what that keeps free on the right.
    sides: (f32, f32),
    /// The 引用 and 高亮块 around it, the outermost first, and their text colour.
    frames: Vec<Frame>,
    ink: Option<u32>,
}

/// A 引用 or 高亮块 around a paragraph, as it is drawn behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub id: BlockId,
    /// How far out of the paragraph it reaches on the left and on the right.
    pub out: (f32, f32),
    /// Whether the paragraph is the first and the last in it.
    pub ends: (bool, bool),
    /// 高亮块: room above and below the text, and an icon before it.
    pub field: bool,
}

/// How far in the text of a 高亮块 is, past the icon, and how far from its right, top and bottom edges.
const FIELD_LEFT: f32 = 36.;
const FIELD_PAD: (f32, f32) = (12., 8.);

/// Where a 高亮块's icon is and how large, and how wide a 引用's bar is.
pub(super) const ICON: (f32, f32) = (10., 16.);
pub(super) const QUOTE_BAR: f32 = 3.;

/// What the 高亮块 that begin and end with a paragraph need above and below it.
fn frame_room(frames: &[Frame]) -> (f32, f32) {
    let n = |end: fn(&Frame) -> bool| frames.iter().filter(|f| f.field && end(f)).count() as f32 * FIELD_PAD.1;
    (n(|f| f.ends.0), n(|f| f.ends.1))
}

/// The same in a table cell, whose edge the last one keeps off.
fn cell_room(frames: &[Frame]) -> (f32, f32) { let (above, below) = frame_room(frames); (above, below + if below > 0. { CELL_TABLE_GAP } else { 0. }) }

/// Something in frames: where its text begins and ends, how far down it is and how tall.
struct Framed<'a> { frames: &'a [Frame], x: (f32, f32), y: f32, h: f32 }

/// A frame as it is drawn, `icon` far down if that belongs there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Drawn { pub id: BlockId, pub x: f32, pub y: f32, pub w: f32, pub h: f32, pub icon: Option<f32> }

impl Page {
    /// The frames on it, from the top left of the text.
    pub(super) fn frames(&self) -> Vec<Drawn> {
        drawn(self.bands.iter().flat_map(|b| &b.placements).filter(|p| !p.overlay).map(|p| (Framed { frames: &p.frames, x: (p.x, self.content_w - p.indent_right.max(0.)), y: p.y, h: p.height() }, !p.continued)))
    }
}

/// One for all paragraphs of a frame that follow each other, before the ones in it.
fn drawn<'a>(items: impl Iterator<Item = (Framed<'a>, bool)>) -> Vec<Drawn> {
    let mut out: Vec<Drawn> = vec![];
    for (item, begins) in items {
        for (i, f) in item.frames.iter().enumerate() {
            let (above, below) = frame_room(&item.frames[i..]);
            let above = if begins { above } else { 0. };
            let (x, right, y, bottom) = (item.x.0 - f.out.0, item.x.1 + f.out.1, item.y - above, item.y + item.h + below);
            if let Some(d) = out.iter_mut().rfind(|d| d.id == f.id).filter(|d| d.y <= y && (d.x - x).abs() < 1.) {
                (d.w, d.h) = (d.w.max(right - d.x), d.h.max(bottom - d.y));
            } else {
                out.push(Drawn { id: f.id, x, y, w: right - x, h: bottom - y, icon: (f.field && f.ends.0 && begins).then_some(item.y) });
            }
        }
    }
    out
}

impl<'a> Row<'a> {
    fn top(block: &'a Block, item: Item) -> Self { Row { block, depth: 0, level: 0, item, inset: 0., sides: (0., 0.), frames: vec![], ink: None } }

    /// How it is drawn, before its own 段落属性.
    fn style(&self) -> RunStyle {
        let mut style = run_style(&self.block.kind, self.depth);
        if self.block.kind.nests() { style.indent += self.inset; }
        if is_numbered(self.block) { style.marker = self.item.w; }
        if !self.block.kind.nests() { style.indent += self.sides.0; }
        style.ink = self.ink;
        style
    }

    fn marker(&self) -> Option<String> { marker_for(&self.block.kind, self.item.n, self.level) }

    /// The frames around it when its text begins `left` in and ends `right` before the column does.
    fn framed(&self, left: f32, right: f32) -> Vec<Frame> { self.frames.iter().map(|f| Frame { out: (left - f.out.0, right - f.out.1), ..*f }).collect() }
}

fn flatten<'a>(row: Row<'a>, out: &mut Vec<Row<'a>>) {
    let (b, depth) = (row.block, row.depth + 1);
    let level = if b.kind.is_list() { row.level + 1 } else if b.kind.is_container() { 0 } else { row.level };
    let mut inset = row.inset + if is_numbered(b) { row.item.w - MARKER_W } else { 0. };
    let (mut sides, mut frames, mut ink) = (row.sides, row.frames.clone(), row.ink);
    if matches!(b.kind, BlockKind::Quote | BlockKind::Callout { .. }) {
        let left = if row.depth > 0 { 18. * row.depth as f32 + row.inset } else { 0. };
        let field = matches!(b.kind, BlockKind::Callout { .. });
        frames.push(Frame { id: b.id, out: (left, sides.1), ends: (true, true), field });
        sides.0 = left + if field { FIELD_LEFT } else { 18. };
        if field { inset += FIELD_LEFT - 18.; sides.1 += FIELD_PAD.0; }
        if let BlockKind::Callout { text_color: Some(c), .. } = &b.kind { ink = pureoffice_core::palette::text_color(&c.0).map(|c| u32::from_be_bytes([0, c.r, c.g, c.b])).or(ink); }
    }
    if b.kind.is_container() && !b.children.is_empty() {
        // Only what is in it takes room.
        let first = out.len();
        for (block, item) in b.children.iter().zip(items(&b.children, level)) { flatten(Row { block, depth, level, item, inset, sides, frames: frames.clone(), ink }, out); }
        let last = out.len() - 1;
        for (i, row) in out.iter_mut().enumerate().skip(first) {
            if let Some(f) = row.frames.iter_mut().find(|f| f.id == b.id) { f.ends = (i == first, i == last); }
        }
        return;
    }
    out.push(Row { sides, frames, ink, ..row });
    if b.folded || !b.kind.nests() { return }
    let Row { sides, frames, ink, .. } = &out[out.len() - 1];
    let (sides, frames, ink) = (*sides, frames.clone(), *ink);
    for (block, item) in b.children.iter().zip(items(&b.children, level)) { flatten(Row { block, depth, level, item, inset, sides, frames: frames.clone(), ink }, out); }
}

/// A paragraph of a table cell as it is measured and drawn: lists have their
/// markers, and what is in an item comes after it, further in.
pub(super) struct CellPara<'a> { pub block: &'a Block, pub style: RunStyle, pub marker: Option<String>, pub right: f32, pub frames: Vec<Frame> }

pub(super) fn cell_paras(cell: &crate::model::TableCell) -> Vec<CellPara<'_>> {
    let mut rows = vec![];
    for (block, item) in cell.blocks.iter().zip(items(&cell.blocks, 0)) { flatten(Row::top(block, item), &mut rows); }
    rows.into_iter().map(|row| { let style = row.style(); CellPara { block: row.block, style, marker: row.marker(), right: row.sides.1, frames: row.framed(style.indent, row.sides.1) } }).collect()
}

/// Room for a list marker (`•` / `1.` / `☐`) in px.
pub const MARKER_W: f32 = 18.;

/// What each further digit of a number adds to it.
const DIGIT_W: f32 = 9.;

/// What a numbered item shows, and the room its list keeps for the numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Item { pub n: u32, pub w: f32 }

pub(super) fn is_numbered(b: &Block) -> bool { matches!(b.kind, BlockKind::Ordered { .. }) }

/// The numbers of blocks that follow each other, as `core::ordered_number` and
/// the exported files count them: items in a row count on, anything between
/// them begins a new list. All in a row have room for the widest of them, so
/// that their texts line up.
pub(super) fn items(blocks: &[Block], level: usize) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::with_capacity(blocks.len());
    for list in blocks.chunk_by(|a, b| is_numbered(a) && is_numbered(b)) {
        let (from, mut n, mut w) = (out.len(), 0u32, MARKER_W);
        for b in list {
            if let BlockKind::Ordered { seq } = b.kind { n = seq.unwrap_or(n.saturating_add(1)); w = w.max(number_w(n, level)); }
            out.push(Item { n, w });
        }
        for item in &mut out[from..] { item.w = w; }
    }
    out
}

/// Room for a number. Estimated: it has to be the same on every screen and in print.
fn number_w(n: u32, level: usize) -> f32 {
    if level.is_multiple_of(3) { return MARKER_W + DIGIT_W * n.checked_ilog10().unwrap_or(0) as f32 }
    let letters: f32 = ordered_marker(n, level).chars().map(|c| match c { '.' => 0., 'i' | 'j' | 'l' => 4.5, 'm' | 'w' => 13., _ => DIGIT_W }).sum();
    MARKER_W.max(MARKER_W - DIGIT_W + letters)
}

/// Where a paragraph's lines start, from the text column edge (制表位 are
/// measured from there): (first line, the others). `style` is the chunk
/// style (its indent already holds the left indent).
pub fn tab_origins(b: &Block, style: &RunStyle) -> (f32, f32) {
    let rest = style.indent + style.marker;
    (rest + b.para.indent_first.max(0.), rest)
}

/// What stands before a block's first line.
fn marker_for(kind: &BlockKind, n: u32, level: usize) -> Option<String> {
    match kind {
        BlockKind::Bullet => Some("•".into()),
        BlockKind::Todo { done } => Some(if *done { "☑".into() } else { "☐".into() }),
        BlockKind::Ordered { .. } => Some(ordered_marker(n, level)),
        _ => None,
    }
}

/// Fingerprint of everything pagination depends on.
#[cfg(test)]
pub(super) fn fingerprint(doc: &Document, setup: &PageSetup) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(0x1000_0000_01b3);
    };
    mix(crate::page::px_to_twips(setup.content_w()) as u64);
    mix(crate::page::px_to_twips(setup.content_h()) as u64);
    mix(setup.columns.as_ref().map_or(1, |c| c.count as u64));
    for b in &doc.blocks {
        mix(b.id.0);
        mix(b.text.text.len() as u64);
        mix(b.children.len() as u64);
        mix(b.folded as u64);
        if let BlockKind::Section { setup, .. } = &b.kind {
            let (w, h) = setup.size_px();
            mix(w.to_bits() as u64);
            mix(h.to_bits() as u64);
            mix(setup.margins.left.to_bits() as u64);
            mix(setup.margins.right.to_bits() as u64);
            mix(setup.margins.top.to_bits() as u64);
            mix(setup.margins.bottom.to_bits() as u64);
            mix(setup.columns.as_ref().map_or(1, |c| c.count as u64));
        }
        mix(match &b.kind {
            BlockKind::Heading { level, .. } => *level as u64 + 1,
            BlockKind::Bullet => 2,
            BlockKind::Ordered { seq } => 3 + seq.unwrap_or(0) as u64,
            BlockKind::Todo { done } => 4 + *done as u64,
            BlockKind::Code { .. } => 6,
            BlockKind::Quote => 7,
            BlockKind::Callout { .. } => 8,
            BlockKind::Divider => 9,
            BlockKind::PageBreak => 19,
            BlockKind::Section { .. } => 20,
            // task-35: geometry + wrap feed the style hash.
            BlockKind::TextBox(t) => (21 + t.w.map(|v| v as u64).unwrap_or(0) * 31 + t.h.map(|v| v as u64).unwrap_or(0) + t.wrap.is_some() as u64 + t.shape as u64 * 101).wrapping_add((t.pos.0.to_bits() as u64).wrapping_mul(7)).wrapping_add((t.pos.1.to_bits() as u64).wrapping_mul(13)),
            BlockKind::Image { width, height, .. } => 10 + width.map(|w| w as u64).unwrap_or(0) + height.map(|h| h as u64).unwrap_or(0),
            BlockKind::Chart(c) => 22 + c.w as u64 * 31 + c.h as u64,
            BlockKind::Table(t) => 12 + t.rows.len() as u64,
            BlockKind::Grid | BlockKind::Column { .. } => 14,
            BlockKind::SubPageList => 15,
            BlockKind::Countdown(_) => 16,
            BlockKind::File(_) => 17,
            BlockKind::Raw { .. } => 18,
            BlockKind::Text => 0,
        });
    }
    doc.for_each_block(|b| {for byte in b.text.text.bytes() {mix(byte as u64);}for (_,m) in b.text.spans() {mix(m.size.map(f32::to_bits).unwrap_or(0) as u64);mix(m.bold as u64 + 2 * m.regular() as u64);mix(m.italic as u64);mix(match m.vert {Some(crate::model::Vert::Superscript)=>1,Some(crate::model::Vert::Subscript)=>2,None=>0});if let Some(font)=&m.font {for b in font.bytes() {mix(b as u64);}}}});
    h
}

/// Atomic block height in px. Images measure the real file (`images::block_h`
/// fits the column and the page); the rest stays an estimate.
fn atomic_h(block: &Block, container: f32, content_h: f32) -> f32 {
    match &block.kind {
        BlockKind::Divider => 14.,
        BlockKind::Section { .. } => 26.,
        // task-35: a text box measures like its size (default 200×80); the
        // box itself caps at the column width, body lines can grow it.
        BlockKind::TextBox(t) => {
            let body_lines = block.text.text.split('\n').count().max(1) as f32;
            (t.h.unwrap_or(80.)).max(14. + body_lines * BODY_LINE + 14.).min(content_h * 0.8)
        }
        BlockKind::Image { .. } => images::block_h(block, container, content_h),
        BlockKind::Chart(c) => c.h.clamp(40., content_h * 0.9),
        BlockKind::Table(t) => (t.rows.len().max(1) as f32 * 30. + 4.).min(900.),
        BlockKind::Grid => 60.,
        BlockKind::File(_) => 44.,
        BlockKind::SubPageList => 44.,
        BlockKind::Countdown(_) => 44.,
        // One with nothing in it.
        BlockKind::Callout { .. } => BODY_LINE,
        _ => 24.,
    }
}

/// A chunk: the indivisible unit the flow places, possibly split into lines.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Chunk {
    pub block: Block,
    pub style: RunStyle,
    pub lines: Vec<Line>,
    pub marker: Option<String>,
    pub atomic: bool,
    pub h: f32,
    pub before: f32,
    pub after: f32,
    /// What stays of `before` at a page top (a 段落边框's room).
    pub top: f32,
    /// Forces a page break instead of drawing.
    pub page_break: bool,
    /// task-30: text wrap — `Some` overlays it on the flow.
    pub float: Option<Float>,
    pub x: f32,
    pub align: Align,
    pub indent_first: f32,
    pub indent_right: f32,
    pub cuts: Cuts,
    pub frames: Vec<Frame>,
}

impl Chunk {
    /// A heading goes to the next page with the line it introduces.
    pub fn looks_ahead(&self) -> bool { !self.atomic && self.style.size > BODY_SIZE }

    /// What every placement of it has.
    pub fn placed(&self) -> Placed {
        Placed { id: self.block.id, style: self.style, lines: vec![], y: 0., x: self.x, marker: None, atomic: false, overlay: false, h: 0., continued: false, align: self.align, indent_first: self.indent_first, indent_right: self.indent_right, part: None, again: false, frames: self.frames.clone() }
    }
}

/// A picture or shape text wraps around: its offset from where it is anchored
/// and the width it takes from the lines beside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Float { pub wrap: crate::model::ImageWrap, pub at: (f32, f32), pub w: f32 }

/// An index block's height: its lines in `columns` columns.
pub fn index_h(lines: usize, xml: &str) -> f32 {
    let cols = pureoffice_core::index::columns(xml) as usize;
    8. + lines.max(1).div_ceil(cols) as f32 * INDEX_LINE
}

pub const INDEX_LINE: f32 = 20.;

/// A 目录 entry's height, and the room around the entries.
pub const TOC_LINE: f32 = 22.;
pub const TOC_PAD: f32 = 12.;

/// What the generated blocks print: how many headings of each level, and
/// how many lines an index has.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Generated { pub headings: [usize; 9], pub index_lines: usize }

/// What a layout looks for in a block and the ones below it.
pub(super) mod has {
    pub const SECTION: u8 = 1;
    /// Equations, whose numbers go on through the document.
    pub const EQUATION: u8 = 2;
    pub const NOTE: u8 = 4;
    pub const HEADING: u8 = 8;
    /// A 目录 or an 索引: as tall as the headings or entries of the document make it.
    pub const GENERATED: u8 = 16;
    /// A picture without a size of its own: its file's, which may come and go.
    pub const PICTURE: u8 = 32;
    pub const ENTRY: u8 = 64;
    /// It is a numbered item itself.
    pub const NUMBER: u8 = 128;
}

/// `f` for `b` and every block below it, table cells last.
pub(super) fn each_below<'a>(b: &'a Block, f: &mut dyn FnMut(&'a Block)) {
    f(b);
    for c in &b.children { each_below(c, f); }
    if let BlockKind::Table(t) = &b.kind { t.rows.iter().flatten().flat_map(|c| &c.blocks).for_each(|c| each_below(c, f)); }
}

/// What there is in a top-level block (see `has`).
pub(super) fn contents(b: &Block) -> u8 {
    let mut out = if is_numbered(b) { has::NUMBER } else { 0 };
    each_below(b, &mut |b| {
        out |= match &b.kind {
            BlockKind::Section { .. } => has::SECTION,
            BlockKind::Heading { .. } => has::HEADING,
            BlockKind::Raw { tag, .. } if tag == pureoffice_core::toc::TAG || tag == pureoffice_core::index::TAG => has::GENERATED,
            BlockKind::Image { width, height, .. } if width.is_none() || height.is_none() => has::PICTURE,
            _ => 0,
        };
        for r in &b.text.runs {
            out |= match r.marks.inline.as_ref().map(|o| &o.kind) { Some(crate::model::InlineKind::Equation(_)) => has::EQUATION, Some(crate::model::InlineKind::Note(_)) => has::NOTE, _ => 0 };
            if r.marks.ext.as_deref().is_some_and(|e| e.index.is_some()) { out |= has::ENTRY; }
        }
    });
    out
}

/// A top-level block measured for a column: all that placing it on pages
/// takes, whatever comes before it.
#[derive(Clone, Debug)]
pub struct Laid {
    /// Its number, if it is a numbered item.
    pub(super) item: Item,
    /// The column's width and the page's height it is measured for.
    pub(super) room: (f32, f32),
    pub(super) chunks: Vec<Chunk>,
    pub(super) inlines: Vec<(BlockId, Vec<Line>)>,
    /// The rows of the tables, and one for a picture or another box in a cell.
    pub(super) table_rows: Vec<(BlockId, Vec<f32>)>,
    /// Those boxes, with the room they are measured for.
    boxes: Vec<(Block, f32, f32)>,
    pub(super) notes: Vec<super::notes::Note>,
    /// The first number of the equations and of the footnotes in it, by paragraph.
    pub(super) numbers: [Vec<(BlockId, u32)>; 2],
    measured: Vec<Measured>,
}

impl Laid {
    /// Whether it goes on the same pages in the same way.
    pub(super) fn goes_like(&self, old: &Laid) -> bool {
        self.chunks == old.chunks && self.inlines == old.inlines && self.table_rows == old.table_rows && self.notes == old.notes
    }

    /// The marker with another number that takes the same room.
    pub(super) fn renumber(&mut self, item: Item) -> Option<String> {
        self.item = item;
        self.chunks[0].marker = marker_for(&self.chunks[0].block.kind, item.n, 0);
        self.chunks[0].marker.clone()
    }
}

/// 拼音指南: the room a paragraph's lines keep above the text, as a share
/// of the font size.
pub const RUBY_ROOM: f32 = 0.8;

/// The numbers equations and footnotes start with, by paragraph.
pub type Numbers = rustc_hash::FxHashMap<BlockId, u32>;

/// What has a box of its own in a table cell, as it has on the page.
pub(super) fn is_box(kind: &BlockKind) -> bool { matches!(kind, BlockKind::Image { .. } | BlockKind::Chart(_) | BlockKind::TextBox(_) | BlockKind::Divider) }

/// 修订行: how far left of the text the bar beside a changed paragraph, table or picture is.
pub(super) const CHANGE_BAR: f32 = 12.;

/// Whether anything in it waits to be accepted or rejected; of a table, whether rows or columns do.
pub(super) fn revised(b: &Block) -> bool {
    b.paragraph_mark.is_some() || b.paragraph_format_revision.is_some() || b.move_revision.is_some() || matches!(&b.kind, BlockKind::Table(t) if t.has_pending_revisions())
        || b.text.runs.iter().any(|r| r.marks.tracked.is_some() || r.marks.format_revision.is_some())
}

/// The colour a table cell has while its row is new, or deleted.
pub(super) fn row_tint(t: &crate::model::Table, r: usize) -> Option<gpui::Hsla> {
    use crate::theme::{c, craft};
    t.row_revisions.get(r)?.as_ref().map(|m| c(if m.kind == crate::model::TrackKind::Ins { craft::B100 } else { craft::R100 }))
}

/// The same for a line or 分页符, and the colour of the frame around a picture.
pub(super) fn block_tint(b: &Block) -> Option<gpui::Hsla> {
    use crate::theme::{c, craft};
    let new = b.paragraph_mark.as_ref()?.kind == crate::model::TrackKind::Ins;
    match b.kind {
        BlockKind::Divider | BlockKind::PageBreak => Some(c(if new { craft::B100 } else { craft::R100 })),
        BlockKind::Image { .. } => Some(c(if new { craft::B500 } else { craft::R500 })),
        _ => None,
    }
}

/// Whether a cell's text goes down (竖排). With a table or a picture in it, it is drawn the other way.
pub(super) fn goes_down(cell: &crate::model::TableCell) -> bool { cell.vertical && cell_paras(cell).iter().all(|p| !is_box(&p.block.kind) && !matches!(p.block.kind, BlockKind::Table(_))) }

/// The lines of a text box in a column `width` wide.
fn lay_box(b: &Block, width: f32, meter: &mut Meter) -> Option<Vec<Line>> {
    let BlockKind::TextBox(t) = &b.kind else { return None };
    if t.word_art.is_some() { return None }
    let mut s = RunStyle::new(11., 14., 0., 0.);
    s.line = b.para.line_height(s.line);
    let w = t.w.unwrap_or(200.).min(width);
    let inner = if matches!(t.shape, crate::model::BoxShape::Rect | crate::model::BoxShape::Ellipse | crate::model::BoxShape::Line) { w - 16. } else { let (l, _, r, _) = t.shape.text_inset(); w * (1. - l - r) - 12. };
    Some(measure_paragraph(b, &s, inner.max(1.), meter))
}

/// Something in a table cell: how far down it is, how tall, and its lines if they stand one by one.
pub(super) struct CellPart<'a> { pub para: CellPara<'a>, pub y: f32, pub h: f32, pub lines: Option<&'a [Line]> }

/// Where everything in a cell `height` tall is.
pub(super) fn cell_parts<'a, S: std::hash::BuildHasher>(cell: &'a crate::model::TableCell, height: f32, inlines: &'a std::collections::HashMap<BlockId, Vec<Line>, S>, table_rows: &'a std::collections::HashMap<BlockId, Vec<f32>, S>) -> Vec<CellPart<'a>> {
    let mut y = 2.;
    let mut out: Vec<CellPart> = cell_paras(cell).into_iter().map(|para| {
        let room = cell_room(&para.frames);
        y += room.0;
        let (h, lines) = if let Some(rows) = table_rows.get(&para.block.id) { (rows.iter().sum::<f32>() + if matches!(para.block.kind, BlockKind::Table(_)) { CELL_TABLE_GAP } else { 0. }, None) } else {
            let (lines, line) = (inlines.get(&para.block.id).map_or(&[][..], |l| l), para.block.para.line_height(para.style.line));
            let n = cell_rich_child_count(para.block, Some(lines));
            (lines.iter().map(|l| l.h_or(line)).sum::<f32>() + CELL_RICH_GAP * n.saturating_sub(1) as f32, (n == lines.len()).then_some(lines))
        };
        let part = CellPart { para, y, h, lines };
        y += h + room.1 + CELL_RICH_GAP;
        part
    }).collect();
    let room = (height - y + CELL_RICH_GAP - 2.).max(0.);
    let down = match cell.valign.as_deref() { Some("middle") | Some("center") => room / 2., Some("bottom") => room, _ => 0. };
    for p in &mut out { p.y += down; }
    out
}

/// The frames in a cell whose text is `width` wide, from the cell's top.
pub(super) fn cell_frames(parts: &[CellPart], width: f32) -> Vec<Drawn> {
    drawn(parts.iter().map(|p| (Framed { frames: &p.para.frames, x: (p.para.style.indent, width - p.para.right), y: p.y, h: p.h }, true)))
}

impl CellPart<'_> {
    /// What the frames that begin with it need above it.
    pub fn above(&self) -> f32 { frame_room(&self.para.frames).0 }

    /// Its lines, or the one box it is: (how far down in the cell, how tall).
    pub fn boxes(&self) -> impl Iterator<Item = (f32, f32)> {
        let line = self.para.block.para.line_height(self.para.style.line);
        let mut y = self.y;
        let lines = self.lines.unwrap_or_default().iter().map(move |l| { let at = y; y += l.h_or(line) + CELL_RICH_GAP; (at, l.h_or(line)) });
        lines.chain(self.lines.is_none().then_some((self.y, self.h)))
    }

    /// How far down in the cell the line with `offset` in it is.
    pub fn line_at(&self, offset: usize) -> f32 {
        let i = self.lines.map_or(0, |lines| lines.iter().rposition(|l| l.start <= offset).unwrap_or(0));
        self.boxes().nth(i).map_or(self.y, |b| b.0)
    }
}

/// Where a table can go on on the next page. Its rows stay whole; one that is
/// taller than a page goes on after any line that ends no lower than the ones beside it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Cuts {
    /// How far down, the end of the table last. No two are further apart than a page has room for.
    pub at: Vec<f32>,
    /// How tall the heading rows are, if they are shown again on every page.
    pub head: f32,
    /// How far down each note of the block is referred to.
    pub notes: Vec<f32>,
}

/// What of a table that begins `top` down is not to be cut, in rows no taller than `most` or else in lines.
fn solid(t: &crate::model::Table, id: BlockId, top: f32, most: f32, inlines: &rustc_hash::FxHashMap<BlockId, Vec<Line>>, table_rows: &rustc_hash::FxHashMap<BlockId, Vec<f32>>, out: &mut Vec<(f32, f32)>) {
    let Some(heights) = table_rows.get(&id) else { return };
    let mut y = top;
    for (r, (row, &h)) in t.rows.iter().zip(heights).enumerate() {
        let whole = h <= most;
        if whole { out.push((y, y + h)); }
        for cell in row.iter().filter(|c| !c.is_covered() && (!whole || c.rowspan > 1)) {
            let tall = heights.iter().skip(r).take(cell.rowspan.max(1) as usize).sum();
            if goes_down(cell) { out.push((y, y + tall)); continue }
            for part in cell_parts(cell, tall, inlines, table_rows) {
                if let BlockKind::Table(t) = &part.para.block.kind { solid(t, part.para.block.id, y + part.y, most, inlines, table_rows, out); continue }
                // What is close to the top of the row begins with it.
                out.extend(part.boxes().map(|(at, h)| (if at < 4. { y } else { y + at }, y + at + h)));
            }
        }
        y += h;
    }
}

fn cuts(t: &crate::model::Table, id: BlockId, page: f32, inlines: &rustc_hash::FxHashMap<BlockId, Vec<Line>>, table_rows: &rustc_hash::FxHashMap<BlockId, Vec<f32>>) -> Cuts {
    let Some(heights) = table_rows.get(&id) else { return Cuts::default() };
    let end: f32 = heights.iter().sum();
    let mut head: f32 = heights.iter().take(t.header_rows).sum();
    if t.header_rows >= heights.len() || head > page / 3. { head = 0.; }
    let mut boxes = vec![];
    solid(t, id, 0., page - head, inlines, table_rows, &mut boxes);
    boxes.sort_by(|a, b| a.0.total_cmp(&b.0));
    // A cut goes where everything above has ended when the next thing begins.
    let (mut at, mut low) = (vec![], 0f32);
    for (from, to) in boxes {
        if from > low - 0.01 && from > head + 0.01 && at.last().is_none_or(|last| from > last + 0.01) { at.push(from); }
        low = low.max(to);
    }
    at.push(end);
    // Something taller than a page is cut wherever that ends.
    let (mut all, mut last) = (vec![], 0f32);
    for y in at {
        let room = |last: f32| (page - if last > 0. { head } else { 0. }).max(1.);
        while y - last > room(last) + 0.01 { last += room(last); all.push(last); }
        all.push(y);
        last = y;
    }
    Cuts { at: all, head, notes: vec![] }
}

/// How far down in a table each of `notes` is referred to.
fn note_places(t: &crate::model::Table, id: BlockId, top: f32, notes: &[super::notes::Note], inlines: &rustc_hash::FxHashMap<BlockId, Vec<Line>>, table_rows: &rustc_hash::FxHashMap<BlockId, Vec<f32>>, out: &mut [f32]) {
    let Some(heights) = table_rows.get(&id) else { return };
    let mut y = top;
    for (r, (row, h)) in t.rows.iter().zip(heights).enumerate() {
        for cell in row.iter().filter(|c| !c.is_covered()) {
            for part in cell_parts(cell, heights.iter().skip(r).take(cell.rowspan.max(1) as usize).sum(), inlines, table_rows) {
                if let BlockKind::Table(t) = &part.para.block.kind { note_places(t, part.para.block.id, y + part.y, notes, inlines, table_rows, out); continue }
                for (n, at) in notes.iter().zip(&mut *out).filter(|(n, _)| n.pos.block == part.para.block.id) { *at = y + part.line_at(n.pos.offset); }
            }
        }
        y += h;
    }
}

/// Measure a table `width` wide on pages with `page` of room, with everything
/// in its cells. Returns how tall its rows are together.
fn lay_table(id: BlockId, t: &crate::model::Table, (width, page): (f32, f32), meter: &mut Meter, inlines: &mut rustc_hash::FxHashMap<BlockId, Vec<Line>>, laid: &mut Laid) -> f32 {
    let total = t.col_widths.iter().sum::<f32>().max(1.);
    let (mut heights, mut spans) = (vec![26f32; t.rows.len()], vec![]);
    for (r, row) in t.rows.iter().enumerate() {
        for (c, cell) in row.iter().enumerate().filter(|(_, c)| !c.is_covered()) {
            let w = (width * t.col_widths.iter().skip(c).take(cell.colspan.max(1) as usize).sum::<f32>() / total - CELL_PAD).max(1.);
            let (mut h, mut children) = (4., 0);
            for CellPara { block, mut style, right, frames, .. } in cell_paras(cell) {
                let w = (w - style.indent - style.marker - right).max(1.);
                let room = cell_room(&frames);
                h += room.0 + room.1;
                if let BlockKind::Table(t) = &block.kind { h += lay_table(block.id, t, (w, page), meter, inlines, laid) + CELL_TABLE_GAP; children += 1; continue }
                if is_box(&block.kind) {
                    let room = (page - 12.).max(images::MIN);
                    let mut tall = atomic_h(block, w, room);
                    if let Some(lines) = lay_box(block, w, meter) { tall = tall.max(lines.iter().map(|l| l.h_or(14.)).sum::<f32>() + 8.); inlines.insert(block.id, lines); }
                    laid.table_rows.push((block.id, vec![tall]));
                    laid.boxes.push((block.clone(), w, room));
                    h += tall; children += 1; continue
                }
                style.line = block.para.line_height(style.line);
                let lines = measure_paragraph(block, &style, w, meter);
                h += lines.iter().map(|l| l.h_or(style.line)).sum::<f32>();
                children += cell_rich_child_count(block, Some(&lines));
                inlines.insert(block.id, lines);
            }
            h += CELL_RICH_GAP * children.saturating_sub(1) as f32;
            if goes_down(cell) { h = super::vertical::cell_height(cell, w, h); }
            spans.push((r, cell.rowspan.max(1) as usize, h));
        }
    }
    for (r, span, h) in spans {
        let end = (r + span).min(heights.len());
        if end <= r { continue }
        let extra = (h - heights[r..end].iter().sum::<f32>()).max(0.) / (end - r) as f32;
        for row in &mut heights[r..end] { *row += extra; }
    }
    let h = heights.iter().sum();
    laid.table_rows.push((id, heights));
    h
}

/// Measure a top-level block (`item` of the list it is in, if it is one) for a
/// column `content_w` wide on pages with `content_h` of room.
pub(super) fn lay(top: &Block, item: Item, (content_w, content_h): (f32, f32), generated: Generated, [eq_nos, note_nos]: [&Numbers; 2], meter: &mut Meter) -> Laid {
    let mut laid = Laid { item, room: (content_w, content_h), chunks: vec![], inlines: vec![], table_rows: vec![], boxes: vec![], notes: vec![], numbers: [vec![], vec![]], measured: vec![] };
    if matches!(top.kind, BlockKind::Section { .. }) { return laid }
    let mut inlines = rustc_hash::FxHashMap::default();
    each_below(top, &mut |b| if let Some(lines) = lay_box(b, content_w, meter) { inlines.insert(b.id, lines); });
    let (mut rows, mut tables) = (vec![], vec![]);
    flatten(Row::top(top, item), &mut rows);
    for row in rows {
        let mut c = chunk(&row, content_w, content_h, generated, meter);
        if let BlockKind::Table(t) = &row.block.kind {
            c.h = lay_table(c.block.id, t, ((content_w - c.x - c.indent_right).max(20.), content_h), meter, &mut inlines, &mut laid) + 4.;
            let rows = laid.table_rows.iter().cloned().collect();
            c.cuts = cuts(t, c.block.id, content_h, &inlines, &rows);
            tables.push((laid.chunks.len(), rows));
        }
        if let Some(lines) = inlines.get(&row.block.id) { c.h = c.h.max(lines.iter().map(|l| l.h_or(14.)).sum::<f32>() + 8.); }
        laid.chunks.push(c);
    }
    if contents(top) & (has::EQUATION | has::NOTE) != 0 {
        each_below(top, &mut |b| {
            for (numbers, of) in laid.numbers.iter_mut().zip([eq_nos, note_nos]) { numbers.extend(of.get(&b.id).map(|n| (b.id, *n))); }
            super::notes::lay(b, note_nos.get(&b.id).copied().unwrap_or(1), content_w, &mut |b, s, w| meter.lines(b, s, w), &mut laid.notes);
        });
        for (i, rows) in tables.into_iter().filter(|_| !laid.notes.is_empty()) {
            let c = &mut laid.chunks[i];
            c.cuts.notes = vec![f32::NEG_INFINITY; laid.notes.len()];
            if let BlockKind::Table(t) = &c.block.kind { note_places(t, c.block.id, 0., &laid.notes, &inlines, &rows, &mut c.cuts.notes); }
        }
    }
    laid.inlines = inlines.into_iter().collect();
    laid.measured = std::mem::take(&mut meter.done);
    laid
}

/// How tall an atomic block is and what it takes from the lines beside it: what depends on a picture's file.
fn atomic_size(b: &Block, x: f32, content_w: f32, content_h: f32) -> (f32, Option<Float>) {
    let h = atomic_h(b, (content_w - x - b.para.indent_right.max(0.)).max(8.), content_h);
    let float = match &b.kind {
        BlockKind::Image { wrap, .. } => wrap.map(|wrap| Float { wrap, at: (0., 0.), w: images::block_w(b, content_w) }),
        // task-35: a floating text box overlays like an image, at its posOffset
        // from the column / anchor paragraph.
        BlockKind::TextBox(t) => t.wrap.map(|wrap| Float { wrap, at: t.pos, w: t.w.unwrap_or(200.).min(content_w) }),
        _ => None,
    };
    (h, float)
}

/// Whether the pictures in it still have the size they were laid out with.
pub(super) fn pictures_fit(laid: &Laid) -> bool {
    laid.chunks.iter().filter(|c| matches!(c.block.kind, BlockKind::Image { .. })).all(|c| atomic_size(&c.block, c.x, laid.room.0 - (c.indent_right - c.block.para.indent_right.max(0.)), laid.room.1) == (c.h, c.float))
        && laid.boxes.iter().filter(|(b, ..)| matches!(b.kind, BlockKind::Image { .. })).all(|(b, w, h)| laid.table_rows.iter().any(|(id, rows)| *id == b.id && rows[0] == atomic_h(b, *w, *h)))
}

fn chunk(row: &Row, content_w: f32, content_h: f32, generated: Generated, meter: &mut Meter) -> Chunk {
    let b = row.block;
    if matches!(b.kind, BlockKind::PageBreak) {
        return Chunk { block: b.clone(), style: RunStyle::new(BODY_SIZE, BODY_LINE, 0., 0.), lines: vec![], marker: None, atomic: true, h: 0., before: 0., after: 0., top: 0., page_break: true, float: None, x: 0., align: Align::Left, indent_first: 0., indent_right: 0., cuts: Cuts::default(), frames: vec![] };
    }
    let mut style = row.style();
    // 段落属性 (M3): spaced before/after, line spacing and indents.
    let para = b.para;
    style.line = para.line_height(style.line);
    if b.text.spans().any(|(_, m)| m.ext.as_deref().is_some_and(|e| e.ruby.is_some())) { style.line += style.size * RUBY_ROOM; }
    style.before += para.space_before;
    style.after += para.space_after;
    // 段落边框 sit in room of their own above and below the text.
    let top = b.ext.as_ref().and_then(|e| e.borders.as_ref()).map_or(0., |bd| { let (t, bt) = super::page_deco::para_border_room(bd); style.before += t; style.after += bt; t });
    style.indent += para.indent_left.max(0.);
    let marker = row.marker();
    // 首行缩进 narrows every measured line (paint shifts only the first);
    // 右缩进 narrows the column as a whole.
    let right = para.indent_right.max(0.) + row.sides.1;
    let frames = row.framed(style.indent, right);
    let room = frame_room(&frames);
    style.before += room.0;
    style.after += room.1;
    if !can_break(&b.kind) {
        let mut lines = vec![];
        let (mut h, float) = atomic_size(b, style.indent, content_w - row.sides.1, content_h);
        if let BlockKind::Raw { tag, xml } = &b.kind && tag == pureoffice_core::toc::TAG {
            // 目录: a line per entry, its number as the range; a long one splits between pages.
            let n = generated.headings[..pureoffice_core::toc::levels(xml) as usize].iter().sum::<usize>().max(1);
            lines = (0..n).map(|i| Line { start: i, end: i + 1, h: TOC_LINE }).collect();
            h = TOC_PAD + n as f32 * TOC_LINE;
        } else if let BlockKind::Raw { tag, xml } = &b.kind && tag == pureoffice_core::index::TAG {
            h = index_h(generated.index_lines, xml);
        }
        return Chunk { block: b.clone(), style, lines, marker, atomic: true, h, before: style.before, after: style.after, top: 0., page_break: false, float, x: style.indent, align: b.align, indent_first: 0., indent_right: right, cuts: Cuts::default(), frames };
    }
    let lines = measure_paragraph(b, &style, (content_w - style.indent - style.marker - right - para.indent_first.max(0.)).max(8.), meter);
    let h: f32 = lines.iter().map(|l| l.h_or(style.line)).sum();
    Chunk { block: b.clone(), style, lines, marker, atomic: false, h, before: style.before, after: style.after, top, page_break: false, float: None, x: style.indent, align: b.align, indent_first: para.indent_first.max(0.), indent_right: right, cuts: Cuts::default(), frames }
}

/// How a block is broken into lines: the writer passes GPUI text shaping,
/// the tests pass `para_lines`. The width is the text column left for that
/// block (already minus indent and marker).
pub type Measure<'a> = &'a mut dyn FnMut(&Block, &RunStyle, f32) -> Vec<Line>;

/// 首字下沉 of a paragraph: the first grapheme (`len` bytes) drawn `size`
/// px tall over `lines` rows, taking `w` px from them (none when it hangs
/// in the margin).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropGeom { pub len: usize, pub lines: usize, pub size: f32, pub w: f32, pub margin: bool }

pub fn drop_cap(b: &Block, style: &RunStyle) -> Option<DropGeom> {
    let d = b.ext.as_ref()?.drop_cap.as_ref()?;
    if !matches!(b.kind, BlockKind::Text) { return None; }
    let g = b.text.text.graphemes(true).next().filter(|g| !g.trim().is_empty() && !g.contains('\u{fffc}'))?;
    let lines = d.lines.clamp(1, 10) as usize;
    let size = style.line * lines as f32 * 0.8;
    let wide = g.chars().next().is_some_and(|c| c as u32 >= 0x2E80);
    let w = size * if wide { 1.0 } else { 0.68 } + d.distance.max(4.);
    Some(DropGeom { len: g.len(), lines, size, w: if d.margin { 0. } else { w }, margin: d.margin })
}

pub(super) fn measure_paragraph(block: &Block, style: &RunStyle, width: f32, meter: &mut Meter) -> Vec<Line> {
    // 首字下沉: the letter leaves the text; the first rows are narrower.
    if let Some(cap) = drop_cap(block, style) {
        let part = |from: usize| { let mut t = Block::new(block.kind.clone(), block.text.slice(from..block.text.len())); t.id = block.id; t.para = block.para; t };
        let shift = |mut ls: Vec<Line>, by: usize| { for l in &mut ls { l.start += by; l.end += by; } ls };
        let mut lines = shift(meter.lines(&part(cap.len), style, (width - cap.w).max(8.)), cap.len);
        if lines.len() > cap.lines {
            let cut = lines[cap.lines - 1].end;
            lines.truncate(cap.lines);
            lines.extend(shift(meter.lines(&part(cut), style, width), cut));
        }
        let have: f32 = lines.iter().take(cap.lines).map(|l| l.h_or(style.line)).sum();
        let need = style.line * cap.lines as f32;
        if have < need && let Some(last) = lines.last_mut() { last.h = last.h_or(style.line) + need - have; }
        return lines;
    }
    let mut lines = meter.lines(block, style, width);
    if matches!(block.para.absolute_line_spacing, Some(crate::model::AbsoluteLineSpacing::Exact(_))) {
        for line in &mut lines { line.h = style.line; }
    }
    lines
}

pub(super) const CELL_RICH_GAP:f32=1.;

/// What a cell keeps free left and right of its text.
pub(super) const CELL_PAD: f32 = 12.;

/// Room under a table in a cell, which keeps its last line off the cell's.
pub(super) const CELL_TABLE_GAP: f32 = 4.;

pub(super) fn cell_equation_source(marks:&crate::model::Marks)->Option<&str> {
    match marks.inline.as_ref().map(|inline|&inline.kind) {Some(crate::model::InlineKind::Equation(src))=>Some(src),_=>None}
}

pub(super) fn cell_rich_child_count(block:&Block,lines:Option<&[Line]>)->usize {
    if block.text.spans().any(|(_,marks)|cell_equation_source(marks).is_some()) {1} else {lines.map_or(1,|lines|lines.len())}
}

pub(super) fn page_has_block(page: &Page, id: BlockId) -> bool {
    page.bands.iter().flat_map(|band| &band.placements).any(|placed| placed.id == id)
}

/// Append a placement, starting a new band at a page break or a big gap.
pub(super) fn push_placed(page: &mut Page, placed: Placed) {
    let start_new = page
        .bands
        .last()
        .and_then(|b| b.placements.last())
        .is_none_or(|last| placed.continued || placed.y > last.y + last.height() + 0.01 || placed.styles_differ(last));
    if start_new {
        page.bands.push(Band::default());
    }
    if let Some(band) = page.bands.last_mut() {
        page.used = page.used.max(placed.y + placed.height());
        band.placements.push(placed);
    }
}

impl Placed {
    fn styles_differ(&self, other: &Placed) -> bool {
        self.style != other.style || self.atomic != other.atomic
    }
}

/// Byte ranges of every line of `pages`, for tests (concatenating them must
/// give back the document's text).
#[cfg(test)]
pub fn all_lines(pages: &Pages) -> Vec<(BlockId, std::ops::Range<usize>)> {
    let mut out = vec![];
    for p in &pages.pages {
        for b in &p.bands {
            for placed in &b.placements {
                for l in &placed.lines {
                    out.push((placed.id, l.start..l.end));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    fn chunks(doc: &Document, w: f32, h: f32, measure: Measure) -> Vec<Chunk> {
        let none = Numbers::default();
        let mut meter = Meter::new(measure);
        doc.blocks.iter().zip(items(&doc.blocks, 0)).flat_map(|(b, item)| lay(b, item, (w, h), Generated::default(), [&none, &none], &mut meter).chunks).collect()
    }

    fn rich_measure(b:&Block,s:&RunStyle,w:f32)->Vec<Line> {rich_lines(&b.text,s,w,&mut |text,_,size| (text.graphemes(true).count() as f32*size*0.55,size*0.8,size*0.2))}

    #[test]
    fn pr18_round4_0003_saved_body_keeps_its_22px_line_box() {
        let doc = Document { blocks: vec![Block::text("line\nline")], ..Default::default() };
        let reopened = crate::docx::import(&crate::docx::export(&doc, &Default::default()).bytes, &Default::default()).unwrap().doc;
        let parts = chunks(&reopened, 400., 600., &mut rich_measure);
        assert_eq!(parts[0].style.line, 22.); assert_eq!(parts[0].lines[0].h, 22.);
    }

    #[test]
    fn pr18_round3_0003_absolute_spacing_participates_in_pagination() {
        for spacing in [crate::model::AbsoluteLineSpacing::Exact(480), crate::model::AbsoluteLineSpacing::AtLeast(480)] {
            let mut block = Block::text("line"); block.para.absolute_line_spacing = Some(spacing);
            let document = Document { blocks: vec![block], ..Default::default() };
            let parts = chunks(&document, 400., 600., &mut rich_measure);
            assert_eq!(parts[0].style.line, 32.); assert_eq!(parts[0].lines[0].h, 32.);
        }
    }

    #[test]
    fn inline_sizes_wrap_grow_lines_and_paginate_without_overlap() {
        let mut rich=crate::model::RichText::default();rich.push("WRITER-RED-544",crate::model::Marks {size:Some(40.),color_hex:Some(0xFF0000),..Default::default()});let first=Block::new(BlockKind::Text,rich);let second=Block::text("Serif Style X2");let d=Document {blocks:vec![first,second],..Default::default()};let setup=PageSetup::default();let p=paginate(&d,&setup,&mut rich_measure);let items:Vec<_>=p.pages[0].bands.iter().flat_map(|b|&b.placements).collect();assert!(items[0].height()>53.);assert!(items[1].y>=items[0].y+items[0].height());let lines=rich_measure(&d.blocks[0],&run_style(&BlockKind::Text,0),55.);assert!(lines.len()>3);assert!(lines.iter().all(|l|l.h>53.));
        let mut small=setup.clone();small.margins.bottom+=small.content_h()-80.;let p=paginate(&d,&small,&mut rich_measure);assert_eq!(p.pages.len(),2);
        let old=p.fingerprint;let mut changed=d.clone();changed.blocks[0].text.update_marks(0..1,|m|m.size=Some(60.));assert_ne!(paginate(&changed,&small,&mut rich_measure).fingerprint,old);
    }

    #[test]
    fn inline_baselines_empty_unicode_and_container_rows_share_geometry() {
        let (h,baseline)=line_box(22.,[(42.,12.,-17.),(10.,4.,0.)].into_iter());assert_eq!(h,63.);assert_eq!(baseline,59.);assert!(baseline-42.-17.>=0.);assert!(baseline+4.<=h);
        let s=run_style(&BlockKind::Text,0);let empty=rich_lines(&crate::model::RichText::default(),&s,0.,&mut |_,_,_|(0.,10.,3.));assert_eq!(empty.len(),1);assert_eq!(empty[0].h,22.);let mut text=crate::model::RichText::default();text.push("中e\u{301}文\n尾",crate::model::Marks {size:Some(40.),..Default::default()});let b=Block::new(BlockKind::Text,text);for l in rich_measure(&b,&s,1.) {assert!(b.text.text.is_char_boundary(l.start)&&b.text.text.is_char_boundary(l.end));assert_ne!(&b.text.text[l.start..l.end],"\u{301}");}
        let mut table=pureoffice_core::legacy::table_block(vec![vec!["CELL".into()],vec!["small".into()]]);if let BlockKind::Table(t)=&mut table.kind {t.rows[0][0].blocks[0].text.update_marks(0..4,|m|m.size=Some(40.));}let mut boxtext=crate::model::RichText::default();boxtext.push("BOX\nSECOND",crate::model::Marks {size:Some(40.),..Default::default()});let textbox=Block::new(BlockKind::TextBox(Default::default()),boxtext);let d=Document {blocks:vec![table,textbox],..Default::default()};let p=paginate(&d,&PageSetup::default(),&mut rich_measure);let rows=&p.table_rows[&d.blocks[0].id];assert!(rows[0]>rows[1]);let table=p.pages[0].bands.iter().flat_map(|b|&b.placements).find(|b|b.id==d.blocks[0].id).unwrap();assert_eq!(table.h,rows.iter().sum::<f32>()+4.);let bx=p.pages[0].bands.iter().flat_map(|b|&b.placements).find(|b|b.id==d.blocks[1].id).unwrap();assert!(bx.h>106.);
    }

    /// 分栏: text fills the first column, then the next, then the next page;
    /// unequal columns (偏左) rewrap a paragraph that runs into the wider one;
    /// a 分页符 skips the remaining columns; separator lines follow.
    #[test]
    fn columns_flow_left_to_right_then_to_the_next_page() {
        let mut setup = PageSetup::default();
        setup.columns = Some(crate::page::Columns { count: 2, space: 30., widths: vec![], separator: true });
        let full = setup.content_w();
        let col_w = (full - 30.) / 2.;
        let blocks: Vec<Block> = (0..120).map(|i| Block::text(&format!("第{i}段 {}", "分栏文字流动".repeat(6)))).collect();
        let d = Document { blocks, ..Default::default() };
        let p = paginate(&d, &setup, &mut rich_measure);
        assert!(p.pages.len() >= 2, "{}", p.pages.len());
        let first: Vec<_> = p.pages[0].bands.iter().flat_map(|b| &b.placements).collect();
        let right: Vec<_> = first.iter().filter(|pl| pl.x > col_w).collect();
        assert!(!right.is_empty(), "the second column is used");
        for pl in &first {
            let w = full - pl.x - pl.indent_right;
            assert!((w - col_w).abs() < 0.6, "every placement is one column wide: {pl:?}");
        }
        // The second column restarts at the top and continues the order.
        assert!(right[0].y < 1.);
        let last_left = first.iter().rposition(|pl| pl.x < col_w).unwrap();
        assert!(first.iter().position(|pl| pl.x > col_w).unwrap() > last_left);
        // A page holds about twice the single-column content.
        let single = paginate(&d, &PageSetup::default(), &mut rich_measure);
        assert!(p.pages.len() < single.pages.len() + 1);
        assert_eq!(super::super::page_deco::column_rules(&p.pages[0]).len(), 1);
        assert!(p.fingerprint != single.fingerprint);
        // 偏左: a long paragraph crosses into the wide column and rewraps there.
        setup.columns = Some(crate::page::Columns { count: 2, space: 30., widths: vec![1., 2.], separator: false });
        let long = Block::text(&"偏左栏长段落".repeat(400));
        let d = Document { blocks: vec![long.clone()], ..Default::default() };
        let p = paginate(&d, &setup, &mut rich_measure);
        let parts: Vec<_> = p.pages[0].bands.iter().flat_map(|b| &b.placements).collect();
        assert_eq!(parts.len(), 2, "{parts:?}");
        let (narrow, wide) = (full - parts[0].x - parts[0].indent_right, full - parts[1].x - parts[1].indent_right);
        assert!(wide > narrow * 1.9, "{narrow} {wide}");
        assert_eq!(parts[1].lines[0].start, parts[0].lines.last().unwrap().end, "the tail continues where the column ended");
        let per_line = |pl: &Placed| (pl.lines[0].end - pl.lines[0].start) as f32;
        assert!(per_line(parts[1]) > per_line(parts[0]) * 1.8, "rewrapped at the wider width");
        assert!(super::super::page_deco::column_rules(&p.pages[0]).is_empty());
        // A page break ends the page even in the first column.
        let d = Document { blocks: vec![Block::text("前"), Block::new(BlockKind::PageBreak, Default::default()), Block::text("后")], ..Default::default() };
        let p = paginate(&d, &setup, &mut rich_measure);
        assert_eq!(p.pages.len(), 2);
        assert_eq!(p.pages[1].bands[0].placements[0].x, 0.);
    }

    #[test]
    fn section_segments_measure_at_their_own_geometry_without_markers() {
        let mut custom = PageSetup::default();
        custom.custom_paper_mm = Some((120., 180.));
        let mut doc = doc(vec![
            para(&"wide text ".repeat(250)),
            Block::new(BlockKind::Section { setup: Box::new(custom.clone()), raw: String::new(), source_hf_refs: None }, RichText::default()),
            para("final segment"),
        ]);
        let pages = paginate_est(&doc, &PageSetup::default());
        assert!(pages.pages.len() > 2);
        assert_eq!(*pages.pages[0].setup, custom);
        assert!(pages.pages[0].content_w < pages.pages.last().unwrap().content_w);
        assert!(pages.pages.iter().flat_map(|p| &p.bands).flat_map(|b| &b.placements).all(|p| p.id != doc.blocks[1].id));
        assert!(pages.pages.iter().any(|page| page.section_end == Some(doc.blocks[1].id)));
        assert_eq!(*pages.pages.last().unwrap().setup, PageSetup::default());

        let mut next = PageSetup::default();
        next.custom_paper_mm = Some((190., 250.));
        doc.blocks = vec![
            Block::new(BlockKind::Section { setup: Box::new(custom.clone()), raw: String::new(), source_hf_refs: None }, RichText::default()),
            Block::new(BlockKind::Section { setup: Box::new(next.clone()), raw: String::new(), source_hf_refs: None }, RichText::default()),
            para("after consecutive sections"),
        ];
        let pages = paginate_est(&doc, &PageSetup::default());
        assert_eq!(pages.pages.len(), 3);
        assert_eq!(*pages.pages[0].setup, custom);
        assert_eq!(pages.pages[0].section_end, Some(doc.blocks[0].id));
        assert_eq!(*pages.pages[1].setup, next);
        assert_eq!(pages.pages[1].section_end, Some(doc.blocks[1].id));
        assert_eq!(*pages.pages[2].setup, PageSetup::default());
    }

    #[test]
    fn continuous_sections_share_page_only_when_geometry_matches() {
        let section = Block::new(BlockKind::Section {
            setup: Box::new(PageSetup::default()), raw: String::new(), source_hf_refs: None,
        }, RichText::default());
        let section_id = section.id;
        let same = doc(vec![para("before"), section, para("after")]);
        let mut continuous = PageSetup::default();
        continuous.section_start = crate::model::SectionBreak::Continuous;
        let pages = paginate_est(&same, &continuous);
        assert_eq!(pages.pages.len(), 1);
        assert_eq!(pages.pages[0].section_end, Some(section_id));
        assert!(pages.pages[0].section_targets.contains(&Some(section_id)));
        assert!(pages.pages[0].section_targets.contains(&None));
        assert!(pages.pages[0].section_first);
        assert!(pages.pages[0].bands.iter().flat_map(|band| &band.placements).all(|placed| placed.id != section_id));

        let next_page = Block::new(BlockKind::Section {
            setup: Box::new(PageSetup::default()), raw: String::new(), source_hf_refs: None,
        }, RichText::default());
        let pages = paginate_est(&doc(vec![para("before"), next_page, para("after")]), &PageSetup::default());
        assert_eq!(pages.pages.len(), 2);

        let mut changed = PageSetup::default();
        changed.custom_paper_mm = Some((120., 180.));
        changed.section_start = crate::model::SectionBreak::Continuous;
        let continuous_size_change = Block::new(BlockKind::Section {
            setup: Box::new(changed), raw: String::new(), source_hf_refs: None,
        }, RichText::default());
        let pages = paginate_est(&doc(vec![para("before"), continuous_size_change, para("after")]), &PageSetup::default());
        assert_eq!(pages.pages.len(), 2);
    }

    #[test]
    fn continuous_flow_uses_opening_owner_then_later_content_owner() {
        let mut opening_setup = PageSetup::default();
        opening_setup.header.text = "opening header".into();
        let opening_section = Block::new(BlockKind::Section {
            setup: Box::new(opening_setup), raw: String::new(), source_hf_refs: None,
        }, RichText::default());
        let opening_id = opening_section.id;
        let mut blocks = vec![para("opening content"), opening_section];
        blocks.extend((0..100).map(|_| para("later content")));
        let document = doc(blocks);

        let mut later_setup = PageSetup::default();
        later_setup.section_start = crate::model::SectionBreak::Continuous;
        later_setup.header.text = "later header".into();
        let pages = paginate_est(&document, &later_setup);

        assert!(pages.pages.len() >= 2);
        assert!(pages.pages[0].section_targets.contains(&Some(opening_id)));
        assert!(pages.pages[0].section_targets.contains(&None));
        assert_eq!(pages.pages[0].section_id, Some(opening_id));
        assert!(pages.pages[0].section_first);
        assert_eq!(pages.pages[0].setup.header.text, "opening header");
        assert_eq!(pages.pages[1].section_targets, vec![None]);
        assert_eq!(pages.pages[1].section_id, None);
        assert!(!pages.pages[1].section_first);
        assert_eq!(pages.pages[1].setup.header.text, "later header");
    }

    #[test]
    fn footnote_continuation_keeps_its_reference_section_owner() {
        let mut opening_setup = PageSetup::default();
        opening_setup.header.text = "Opening header".into();
        let opening = Block::new(BlockKind::Section { setup: Box::new(opening_setup), raw: String::new(), source_hf_refs: None }, RichText::default());
        let opening_id = opening.id;
        let mut later_setup = PageSetup::default();
        later_setup.section_start = crate::model::SectionBreak::Continuous;
        later_setup.header.text = "Later header".into();
        let later = Block::new(BlockKind::Section { setup: Box::new(later_setup.clone()), raw: String::new(), source_hf_refs: None }, RichText::default());
        let later_id = later.id;
        let mut reference = para("Footnote reference ");
        reference.text.push("\u{fffc}", crate::model::Marks {
            inline: Some(crate::docxml::to_inline(crate::model::InlineKind::Note(crate::model::NoteBody {
                end: false, body: RichText::plain((0..180).map(|i| format!("NOTE ROW {i}")).collect::<Vec<_>>().join("\n")),
            }))), ..Default::default()
        });
        let document = doc(vec![para("Opening content"), opening, reference, later, para("Final content")]);
        let pages = paginate_est(&document, &PageSetup::default());
        assert_eq!(pages.pages[0].section_id, Some(opening_id));
        let continued: Vec<_> = pages.pages.iter().filter(|page| page.note_title == Some("脚注（续） / Footnotes continued")).collect();
        assert!(!continued.is_empty());
        for page in continued {
            assert!(page.bands.iter().all(|band| band.placements.is_empty()));
            assert_eq!(page.section_id, Some(later_id));
            assert_eq!(page.section_targets, vec![Some(later_id)]);
            assert_eq!(*page.setup, later_setup);
        }
    }

    use super::*;
    use crate::model::RichText;

    fn para(text: &str) -> Block {
        Block::new(BlockKind::Text, RichText::plain(text))
    }

    fn heading(level: u8, text: &str) -> Block {
        Block::new(BlockKind::Heading { level, seq_auto: false }, RichText::plain(text))
    }

    /// 目录: only its own levels take room, and a long one runs on over pages.
    #[test]
    fn a_long_toc_splits_between_pages() {
        let mut blocks = vec![para("封面"), pureoffice_core::toc::block(1), pureoffice_core::toc::block(2)];
        blocks.extend((0..100).map(|i| heading(1 + (i % 2) as u8, "标题")));
        let d = doc(blocks);
        let pages = paginate_est(&d, &PageSetup::default());
        for (block, entries) in [(1, 50), (2, 100)] {
            let parts: Vec<(usize, &Placed)> = pages.pages.iter().enumerate().flat_map(|(i, p)| p.bands.iter().flat_map(move |b| b.placements.iter().map(move |q| (i, q)))).filter(|(_, p)| p.id == d.blocks[block].id).collect();
            assert!(parts.len() > 1 && parts.windows(2).all(|w| w[0].0 + 1 == w[1].0));
            assert!(parts.iter().enumerate().all(|(i, (_, p))| p.continued == (i > 0) && p.h == TOC_PAD + p.lines.len() as f32 * TOC_LINE));
            assert!(parts.iter().all(|(i, p)| p.y + p.h <= pages.pages[*i].content_h + 0.1));
            assert_eq!(parts.iter().flat_map(|(_, p)| p.lines.iter().map(|l| l.start)).collect::<Vec<_>>(), (0..entries).collect::<Vec<_>>());
        }
    }

    fn doc(blocks: Vec<Block>) -> Document {
        Document { blocks, ..Default::default() }
    }

    fn cell_doc(blocks:Vec<Block>)->(Document,BlockId) {
        let mut table=pureoffice_core::legacy::table_block(vec![vec!["CELL".into()]]);let id=table.id;
        if let BlockKind::Table(t)=&mut table.kind {t.rows[0][0].blocks=blocks;}
        (doc(vec![table]),id)
    }

    fn cell_pages(blocks:Vec<Block>,measure:&mut dyn FnMut(&Block,&RunStyle,f32)->Vec<Line>)->(Document,Pages,BlockId) {
        let (doc,id)=cell_doc(blocks);let pages=paginate(&doc,&PageSetup::default(),measure);(doc,pages,id)
    }

    fn cell_expected_height(blocks:&[Block],pages:&Pages)->(f32,usize) {
        let mut lines_height=0.;let children=blocks.iter().map(|block|{let lines=pages.inlines.get(&block.id).map(|lines|lines.as_slice());if let Some(lines)=lines {let style=run_style(&block.kind,0);lines_height+=lines.iter().map(|line|line.h_or(style.line)).sum::<f32>();}cell_rich_child_count(block,lines)}).sum::<usize>();
        (4.+lines_height+CELL_RICH_GAP*children.saturating_sub(1) as f32,children)
    }

    fn narrow_measure(block:&Block,style:&RunStyle,_:f32)->Vec<Line> {
        rich_lines(&block.text,style,30.,&mut |text,_,size|(text.graphemes(true).count() as f32*size*0.55,size*0.8,size*0.2))
    }

    fn tracked_soft_break(kind:Option<crate::model::TrackKind>)->Block {
        let tracked=kind.map(|kind|crate::model::Tracked {kind,id:"gap".into(),author:"Writer test".into(),date:"2026-03-04T05:06:07Z".into()});let mut text=RichText::default();
        text.push("A\nZ",crate::model::Marks {tracked,..Default::default()});text.push(" END",Default::default());Block::new(BlockKind::Text,text)
    }

    fn equation_block(before:&str,after:&str)->Block {
        let mut text=RichText::default();text.push(before,Default::default());text.push("\u{fffc}",crate::model::Marks {inline:Some(crate::docxml::to_inline(crate::model::InlineKind::Equation("x".into()))),..Default::default()});text.push(after,Default::default());Block::new(BlockKind::Text,text)
    }

    /// The estimate shaper: what the tests use (the writer passes real shaping).
    fn paginate_est(d: &Document, setup: &PageSetup) -> Pages {
        paginate(d, setup, &mut |b, s, w| para_lines(&b.text.text, s, w))
    }

    /// task-30: a wrapped image overlays (keeps zero flow height) and the
    /// following paragraphs still land on the page, narrowed by the lane.
    #[test]
    fn wrapped_image_overlays_text_flows() {
        let mut img = para("");
        img.kind = BlockKind::Image { src_kind: "href".into(), src: "/x.png".into(), width: Some(200.), height: Some(150.), caption: None, crop: None, wrap: Some(crate::model::ImageWrap::Square) };
        let d = doc(vec![para("前"), img, para("这是一段跟随环绕图片的正文，应该在图片右侧留出通道后继续排布"), para("第二段正文也要出现")]);
        let pages = paginate_est(&d, &PageSetup::default());
        let placed: Vec<&Placed> = pages.pages.iter().flat_map(|p| p.bands.iter()).flat_map(|b| b.placements.iter()).collect();
        assert_eq!(placed.len(), 4, "{placed:?}");
        assert!(placed[1].overlay);
        assert_eq!(placed[1].y, placed[2].y - 0. /*anchor at flow y*/);
        assert!(placed.iter().skip(2).all(|p| !p.overlay && !p.lines.is_empty()));
        assert!(placed[2].indent_right > 0., "lane indents the next block");
    }

    #[test]
    fn para_lines_break_at_width() {
        let style = run_style(&BlockKind::Text, 0);
        let text = "这是一段很长的中文段落，用来验证断行是否按照宽度切分，且不丢字。";
        let lines = para_lines(text, &style, 200.);
        assert!(lines.len() > 1);
        assert_eq!(lines.first().unwrap().start, 0);
        assert_eq!(lines.last().unwrap().end, text.len());
        for pair in lines.windows(2) {
            assert_eq!(pair[0].end, pair[1].start, "lines must be contiguous");
        }
        // No line may be wider than the column.
        for l in &lines {
            let w: f32 = text[l.start..l.end].chars().map(|c| char_w(c, style.size)).sum();
            assert!(w <= 200. + style.size, "line too wide: {w}");
        }
    }

    #[test]
    fn para_lines_keeps_empty_paragraphs() {
        let style = run_style(&BlockKind::Text, 0);
        let lines = para_lines("", &style, 200.);
        assert_eq!(lines, vec![Line { start: 0, end: 0, h: 0. }]);
    }

    #[test]
    fn paragraphs_split_across_pages_and_keep_all_text() {
        let blocks = (0..12).map(|i| para(&format!("第 {i} 段：{}", "内容".repeat(120)))).collect();
        let d = doc(blocks);
        let pages = paginate_est(&d, &PageSetup::default());
        assert!(pages.len() > 1, "expected several pages, got {}", pages.len());
        for (n, p) in pages.pages.iter().enumerate() {
            let bottom = p.bands.iter().flat_map(|b| &b.placements).map(|p| p.y + p.height()).fold(0f32, f32::max);
            assert!(bottom <= pages.content_h + 0.01, "page {n} overflows: {bottom} > {}", pages.content_h);
        }
        let total: usize = all_lines(&pages).len();
        let expected: usize = d.blocks.iter().map(|b| para_lines(&b.text.text, &run_style(&b.kind, 0), pages.content_w() - 0.).len()).sum();
        assert_eq!(total, expected, "every line must be placed exactly once");
    }

    #[test]
    fn page_top_drops_the_space_before() {
        let blocks: Vec<Block> = (0..30).map(|i| para(&format!("段落 {i} {}", "字".repeat(60)))).collect();
        let pages = paginate_est(&doc(blocks), &PageSetup::default());
        for (n, page) in pages.pages.iter().enumerate() {
            let first = page.bands.first().and_then(|b| b.placements.first()).expect("a page with content");
            assert_eq!(first.y, 0., "page {n} starts at the top margin, not after {first:?}");
        }
    }

    #[test]
    fn heading_is_not_orphaned_at_the_bottom_of_a_page() {
        let filler = "字".repeat(700);
        let blocks = vec![para(&filler), para(&filler), para(&filler), heading(1, "孤行标题"), para(&filler)];
        let pages = paginate_est(&doc(blocks), &PageSetup::default());
        assert!(pages.len() >= 2, "the fixture must span pages");
        for (n, page) in pages.pages.iter().enumerate() {
            let all: Vec<&Placed> = page.bands.iter().flat_map(|b| &b.placements).collect();
            for (k, p) in all.iter().enumerate() {
                if p.style.size > BODY_SIZE && k + 1 == all.len() && n + 1 < pages.len() {
                    panic!("heading orphaned at the bottom of page {n}: {p:?}");
                }
            }
        }
    }

    #[test]
    fn page_break_forces_a_new_page() {
        let mut blocks = vec![para("第一页"), Block::new(BlockKind::PageBreak, RichText::default()), para("第二页")];
        blocks.push(para("继续"));
        let pages = paginate_est(&doc(blocks), &PageSetup::default());
        assert_eq!(pages.len(), 2);
        let second_first = pages.pages[1].bands[0].placements[0].y;
        assert_eq!(second_first, 0.);
    }

    #[test]
    fn atomic_blocks_get_their_own_placement() {
        let mut blocks = vec![para("前言")];
        blocks.push(Block::new(BlockKind::Divider, RichText::default()));
        blocks.push(para("后记"));
        let pages = paginate_est(&doc(blocks), &PageSetup::default());
        let all: Vec<&Placed> = pages.pages.iter().flat_map(|p| &p.bands).flat_map(|b| &b.placements).collect();
        assert_eq!(all.len(), 3);
        assert!(all[1].atomic);
    }

    #[test]
    fn fingerprint_changes_with_text_and_margins() {
        let d = doc(vec![para("一"), para("二")]);
        let a = paginate_est(&d, &PageSetup::default()).fingerprint;
        let b = paginate_est(&doc(vec![para("一"), para("二改")]), &PageSetup::default()).fingerprint;
        let mut setup = PageSetup::default();
        setup.margins = crate::page::Margins::narrow();
        let c = paginate_est(&d, &setup).fingerprint;
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert_eq!(a, paginate_est(&d, &PageSetup::default()).fingerprint);
    }

    #[test]
    fn empty_document_is_one_page() {
        let pages = paginate_est(&Document::default(), &PageSetup::default());
        assert_eq!(pages.len(), 1);
    }

    #[test]
    fn table_cell_height_includes_gap_for_painted_line_children() {
        let single=Block::text("single");let mut measure=rich_measure;let (_,pages,table_id)=cell_pages(vec![single.clone()],&mut measure);assert_eq!(pages.table_rows[&table_id][0],26.);assert_eq!(cell_rich_child_count(&single,pages.inlines.get(&single.id).map(|lines|lines.as_slice())),1);
        let line=Block::text("A\nZ");let line_id=line.id;let (doc,pages,table_id)=cell_pages(vec![line.clone()],&mut rich_measure);let lines=&pages.inlines[&line_id];assert_eq!(lines.len(),2);
        let expected=4.+lines.iter().map(|l|l.h_or(BODY_LINE)).sum::<f32>()+CELL_RICH_GAP;
        let row_height=pages.table_rows[&table_id][0];assert!(row_height>=expected,"cell row height {row_height} must include painted line gaps (requires {expected})");
        assert_eq!(&line.text.text[lines[1].start..lines[1].end],"Z");
        let placed=pages.pages.iter().flat_map(|p|p.bands.iter()).flat_map(|b|b.placements.iter()).find(|p|p.id==table_id).unwrap();assert_eq!(placed.h,pages.table_rows[&table_id].iter().sum::<f32>()+4.);assert_eq!(doc.blocks[0].id,table_id);
    }

    #[test]
    fn table_cell_gap_counts_paragraphs_empty_and_soft_wrap_children() {
        let blocks=vec![Block::text("first"),Block::text(""),Block::text("last")];let mut measure=rich_measure;let (_,pages,table_id)=cell_pages(blocks.clone(),&mut measure);let (expected,children)=cell_expected_height(&blocks,&pages);assert_eq!(children,3);assert_eq!(pages.inlines[&blocks[1].id].len(),1);assert!((pages.table_rows[&table_id][0]-expected).abs()<0.001);assert!(pages.table_rows[&table_id][0]>=expected);
        let wrapped=Block::text("abcdefghij");let (_,pages,table_id)=cell_pages(vec![wrapped.clone()],&mut narrow_measure);let lines=&pages.inlines[&wrapped.id];assert!(lines.len()>1);let (expected,children)=cell_expected_height(std::slice::from_ref(&wrapped),&pages);assert_eq!(children,lines.len());assert!((pages.table_rows[&table_id][0]-expected).abs()<0.001);let last=lines.last().unwrap();assert_eq!(last.end,wrapped.text.len());assert!(wrapped.text.text.is_char_boundary(last.end));
    }

    #[test]
    fn tracked_soft_breaks_have_the_same_shaped_cell_geometry() {
        let mut heights=vec![];for kind in [None,Some(crate::model::TrackKind::Ins),Some(crate::model::TrackKind::Del)] {let block=tracked_soft_break(kind);let (doc,pages,table_id)=cell_pages(vec![block.clone()],&mut rich_measure);let lines=&pages.inlines[&block.id];assert_eq!(lines.len(),2);assert_eq!(&block.text.text[lines[1].start..lines[1].end],"Z END");let (expected,children)=cell_expected_height(std::slice::from_ref(&block),&pages);assert_eq!(children,2);let row_height=pages.table_rows[&table_id][0];assert!((row_height-expected).abs()<0.001);assert!(row_height>=expected);assert_eq!(doc.blocks[0].id,table_id);heights.push(row_height);}assert_eq!(heights[0],heights[1]);assert_eq!(heights[1],heights[2]);
    }

    #[test]
    fn table_formula_blocks_count_outer_column_children() {
        let formula=equation_block("","");let (_,pages,table_id)=cell_pages(vec![formula.clone()],&mut rich_measure);let lines=&pages.inlines[&formula.id];assert_eq!(lines.len(),1);assert_eq!(cell_rich_child_count(&formula,Some(lines)),1);let (expected,children)=cell_expected_height(std::slice::from_ref(&formula),&pages);assert_eq!(children,1);assert!((pages.table_rows[&table_id][0]-expected).abs()<0.001);
        let plain=Block::text("plain\nwrap");let mixed=equation_block("before\n","after");let blocks=vec![plain.clone(),mixed.clone()];let (_,pages,table_id)=cell_pages(blocks.clone(),&mut rich_measure);assert_eq!(pages.inlines[&plain.id].len(),2);assert_eq!(pages.inlines[&mixed.id].len(),2);let (expected,children)=cell_expected_height(&blocks,&pages);assert_eq!(children,3);assert_eq!(pages.inlines[&plain.id].len()+pages.inlines[&mixed.id].len(),4);assert!((pages.table_rows[&table_id][0]-expected).abs()<0.001);assert!(pages.table_rows[&table_id][0]<expected+CELL_RICH_GAP);
    }
}
