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

use super::images;
use crate::model::{Align, Block, BlockId, BlockKind, Document, SectionBreak};
use crate::page::PageSetup;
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
    pub bold: bool,
    pub mono: bool,
    /// Draw the caret/list marker in this style.
    pub strike: bool,
    /// Text colour overriding the theme's (a 表格样式 header).
    pub ink: Option<u32>,
}

impl RunStyle {
    fn new(size: f32, line: f32, before: f32, after: f32) -> Self {
        RunStyle { size, line, before, after, indent: 0., bold: false, mono: false, strike: false, ink: None }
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
        BlockKind::Quote => RunStyle { indent: 24., ..RunStyle::new(BODY_SIZE, BODY_LINE, 8., 8.) },
        BlockKind::Callout { .. } => RunStyle { indent: 12., ..RunStyle::new(BODY_SIZE, BODY_LINE, 8., 8.) },
        BlockKind::Todo { done: true } => RunStyle { strike: true, ..RunStyle::new(BODY_SIZE, BODY_LINE, 2., 2.) },
        BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. } => RunStyle::new(BODY_SIZE, BODY_LINE, 2., 2.),
        BlockKind::Text => RunStyle::new(BODY_SIZE, BODY_LINE, 6., 6.),
        _ => RunStyle::new(BODY_SIZE, BODY_LINE, 6., 6.),
    };
    // List nesting: 18 px per level, plus room for the marker.
    if kind.is_list() || (depth > 0 && kind.nests()) {
        s.indent += 18. * depth as f32;
    }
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
#[derive(Clone, Debug)]
pub struct Placed {
    pub id: BlockId,
    pub style: RunStyle,
    /// The lines this placement draws (byte ranges); empty for atomic blocks.
    pub lines: Vec<Line>,
    /// Top of the chunk inside the text column.
    pub y: f32,
    pub x: f32,
    /// Bullet / number / checkbox drawn before the first line.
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
}

impl Placed {
    pub fn height(&self) -> f32 {
        if self.atomic { self.h } else { self.lines.iter().map(|l| l.h_or(self.style.line)).sum() }
    }
}

/// A run of placements that must stay on one page (a heading and the first
/// line it introduces, a paragraph that fits whole, …).
#[derive(Clone, Debug, Default)]
pub struct Band {
    pub placements: Vec<Placed>,
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub bands: Vec<Band>,
    pub notes: Vec<super::notes::NoteLine>,
    pub note_title: Option<&'static str>,
    pub setup: PageSetup,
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

#[derive(Clone, Debug, Default)]
pub struct Pages {
    pub pages: Vec<Page>,
    /// Kept for table splitting (M2) and the tests.
    #[allow(dead_code)]
    pub content_h: f32,
    /// Cheap key: repaginate only when it changes (used by the tests and, from M2,
    /// by the page-map cache).
    #[allow(dead_code)]
    pub fingerprint: u64,
    pub inlines: std::collections::HashMap<BlockId,Vec<Line>>,
    pub table_rows: std::collections::HashMap<BlockId,Vec<f32>>,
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
}

fn flatten<'a>(blocks: &'a [Block], depth: usize, out: &mut Vec<Row<'a>>) {
    for b in blocks {
        out.push(Row { block: b, depth });
        if b.folded {
            continue;
        }
        if b.kind.nests() || b.kind.is_container() {
            flatten(&b.children, depth + 1, out);
        }
    }
}

/// Height of a list marker (`•` / `1.` / `☐`) in px.
pub const MARKER_W: f32 = 18.;

/// Where a paragraph's lines start, from the text column edge (制表位 are
/// measured from there): (first line, the others). `style` is the chunk
/// style (its indent already holds the left indent).
pub fn tab_origins(b: &Block, style: &RunStyle) -> (f32, f32) {
    let marker = if matches!(b.kind, BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. }) { MARKER_W } else { 0. };
    let rest = style.indent + marker;
    (rest + b.para.indent_first.max(0.), rest)
}

fn marker_for(kind: &BlockKind, counters: &mut [u32]) -> Option<String> {
    match kind {
        BlockKind::Bullet => Some("•".into()),
        BlockKind::Todo { done } => Some(if *done { "☑".into() } else { "☐".into() }),
        BlockKind::Ordered { seq } => {
            let c = &mut counters[0];
            *c += 1;
            Some(format!("{}.", seq.unwrap_or(*c)))
        }
        _ => None,
    }
}

/// Fingerprint of everything pagination depends on.
fn fingerprint(doc: &Document, setup: &PageSetup) -> u64 {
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
        _ => 24.,
    }
}

/// A chunk: the indivisible unit the flow places, possibly split into lines.
#[derive(Clone, Debug)]
struct Chunk {
    id: BlockId,
    style: RunStyle,
    lines: Vec<Line>,
    marker: Option<String>,
    atomic: bool,
    h: f32,
    before: f32,
    after: f32,
    /// What stays of `before` at a page top (a 段落边框's room).
    top: f32,
    /// Forces a page break instead of drawing.
    page_break: bool,
    /// task-30: an image's text wrap — `Some` overlays it on the flow.
    wrap: Option<crate::model::ImageWrap>,
    x: f32,
    align: Align,
    indent_first: f32,
    indent_right: f32,
}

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
#[derive(Clone, Copy, Default)]
struct Generated { headings: [usize; 9], index_lines: usize }

/// 拼音指南: the room a paragraph's lines keep above the text, as a share
/// of the font size.
pub const RUBY_ROOM: f32 = 0.8;

fn chunks(doc: &Document, content_w: f32, content_h: f32, measure: Measure, counters: &mut [u32], generated: Generated) -> Vec<Chunk> {
    let mut rows = vec![];
    flatten(&doc.blocks, 0, &mut rows);
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let b = row.block;
        if matches!(b.kind, BlockKind::Section { .. }) {
            continue;
        }
        if matches!(b.kind, BlockKind::PageBreak) {
            out.push(Chunk { id: b.id, style: RunStyle::new(BODY_SIZE, BODY_LINE, 0., 0.), lines: vec![], marker: None, atomic: true, h: 0., before: 0., after: 0., top: 0., page_break: true, wrap: None, x: 0., align: Align::Left, indent_first: 0., indent_right: 0. });
            continue;
        }
        let mut style = run_style(&b.kind, row.depth);
        // 段落属性 (M3): spaced before/after, line spacing and indents.
        let para = b.para;
        style.line = para.line_height(style.line);
        if b.text.spans().any(|(_, m)| m.ext.as_deref().is_some_and(|e| e.ruby.is_some())) { style.line += style.size * RUBY_ROOM; }
        style.before += para.space_before;
        style.after += para.space_after;
        // 段落边框 sit in room of their own above and below the text.
        let top = b.ext.as_ref().and_then(|e| e.borders.as_ref()).map_or(0., |bd| { let (t, bt) = super::page_deco::para_border_room(bd); style.before += t; style.after += bt; t });
        style.indent += para.indent_left.max(0.);
        let marker = marker_for(&b.kind, counters);
        let marker_w = if marker.is_some() { MARKER_W } else { 0. };
        // 首行缩进 narrows every measured line (paint shifts only the first);
        // 右缩进 narrows the column as a whole.
        let right = para.indent_right.max(0.);
        if !can_break(&b.kind) {
            let mut lines = vec![];
            let h = if let BlockKind::Raw { tag, xml } = &b.kind && tag == pureoffice_core::toc::TAG {
                // 目录: a line per entry, its number as the range; a long one splits between pages.
                let n = generated.headings[..pureoffice_core::toc::levels(xml) as usize].iter().sum::<usize>().max(1);
                lines = (0..n).map(|i| Line { start: i, end: i + 1, h: TOC_LINE }).collect();
                TOC_PAD + n as f32 * TOC_LINE
            } else if let BlockKind::Raw { tag, xml } = &b.kind && tag == pureoffice_core::index::TAG {
                index_h(generated.index_lines, xml)
            } else {
                atomic_h(b, (content_w - style.indent - right).max(8.), content_h)
            };
            out.push(Chunk {
                id: b.id,
                style,
                lines,
                marker,
                atomic: true,
                h,
                before: style.before,
                after: style.after,
                top: 0.,
                page_break: false,
                wrap: match &b.kind {
                    BlockKind::Image { wrap, .. } => *wrap,
                    // task-35: a floating text box overlays like an image.
                    BlockKind::TextBox(t) => t.wrap,
                    _ => None,
                },
                x: style.indent,
                align: b.align,
                indent_first: 0.,
                indent_right: right,
            });
            continue;
        }
        let lines = measure_paragraph(b, &style, (content_w - style.indent - marker_w - right - para.indent_first.max(0.)).max(8.), measure);
        let h: f32 = lines.iter().map(|l| l.h_or(style.line)).sum();
        out.push(Chunk { id: b.id, style, lines, marker, atomic: false, h, before: style.before, after: style.after, top, page_break: false, wrap: None, x: style.indent, align: b.align, indent_first: para.indent_first.max(0.), indent_right: right });
    }
    out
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

fn measure_paragraph(block: &Block, style: &RunStyle, width: f32, measure: Measure) -> Vec<Line> {
    // 首字下沉: the letter leaves the text; the first rows are narrower.
    if let Some(cap) = drop_cap(block, style) {
        let part = |from: usize| { let mut t = Block::new(block.kind.clone(), block.text.slice(from..block.text.len())); t.id = block.id; t.para = block.para; t };
        let shift = |mut ls: Vec<Line>, by: usize| { for l in &mut ls { l.start += by; l.end += by; } ls };
        let mut lines = shift(measure(&part(cap.len), style, (width - cap.w).max(8.)), cap.len);
        if lines.len() > cap.lines {
            let cut = lines[cap.lines - 1].end;
            lines.truncate(cap.lines);
            lines.extend(shift(measure(&part(cut), style, width), cut));
        }
        let have: f32 = lines.iter().take(cap.lines).map(|l| l.h_or(style.line)).sum();
        let need = style.line * cap.lines as f32;
        if have < need && let Some(last) = lines.last_mut() { last.h = last.h_or(style.line) + need - have; }
        return lines;
    }
    let mut lines = measure(block, style, width);
    if matches!(block.para.absolute_line_spacing, Some(crate::model::AbsoluteLineSpacing::Exact(_))) {
        for line in &mut lines { line.h = style.line; }
    }
    lines
}

pub(super) const CELL_RICH_GAP:f32=1.;

pub(super) fn cell_equation_source(marks:&crate::model::Marks)->Option<&str> {
    match marks.inline.as_ref().map(|inline|&inline.kind) {Some(crate::model::InlineKind::Equation(src))=>Some(src),_=>None}
}

pub(super) fn cell_rich_child_count(block:&Block,lines:Option<&[Line]>)->usize {
    if block.text.spans().any(|(_,marks)|cell_equation_source(marks).is_some()) {1} else {lines.map_or(1,|lines|lines.len())}
}

struct SectionSegment {
    blocks: Vec<Block>,
    setup: PageSetup,
    section_id: Option<BlockId>,
    section_start: SectionBreak,
}

struct SectionFlow {
    blocks: Vec<Block>,
    setup: PageSetup,
    section_targets: Vec<Option<BlockId>>,
    section_ends: Vec<(BlockId, Option<BlockId>)>,
    owners: std::collections::HashMap<BlockId, Option<BlockId>>,
    setups: std::collections::HashMap<Option<BlockId>, PageSetup>,
    last_section_id: Option<BlockId>,
}

fn collect_section_owners(block: &Block, owner: Option<BlockId>, owners: &mut std::collections::HashMap<BlockId, Option<BlockId>>) {
    owners.insert(block.id, owner);
    for child in &block.children { collect_section_owners(child, owner, owners); }
    if let BlockKind::Table(table) = &block.kind {
        for cell in table.rows.iter().flatten() {
            for child in &cell.blocks { collect_section_owners(child, owner, owners); }
        }
    }
}

fn same_page_geometry(a: &PageSetup, b: &PageSetup) -> bool {
    // 分栏 is page geometry here: a continuous break that changes the
    // column count starts a new page.
    a.size_px() == b.size_px() && a.margins == b.margins && a.columns == b.columns
}

impl SectionFlow {
    fn new(setup: PageSetup, segment: SectionSegment) -> Self {
        let mut flow = Self {
            blocks: vec![], setup, section_targets: vec![], section_ends: vec![],
            owners: std::collections::HashMap::new(), setups: std::collections::HashMap::new(),
            last_section_id: None,
        };
        flow.push(segment);
        flow
    }

    fn push(&mut self, segment: SectionSegment) {
        let after = segment.blocks.last().map(|block| block.id).or_else(|| self.blocks.last().map(|block| block.id));
        if let Some(id) = segment.section_id { self.section_ends.push((id, after)); }
        self.section_targets.push(segment.section_id);
        self.setups.insert(segment.section_id, segment.setup);
        for block in &segment.blocks { collect_section_owners(block, segment.section_id, &mut self.owners); }
        self.blocks.extend(segment.blocks);
        self.last_section_id = segment.section_id;
    }
}

fn page_has_block(page: &Page, id: BlockId) -> bool {
    page.bands.iter().flat_map(|band| &band.placements).any(|placed| placed.id == id)
}

fn add_section_end(page: &mut Page, id: BlockId) {
    if !page.section_ends.contains(&id) { page.section_ends.push(id); }
    page.section_end = Some(id);
}

/// Flow `doc` into pages for `setup`.
pub fn paginate(doc: &Document, setup: &PageSetup, measure: Measure) -> Pages {
    let mut segments = vec![];
    let mut blocks = vec![];
    for block in &doc.blocks {
        if let BlockKind::Section { setup, .. } = &block.kind {
            segments.push(SectionSegment { blocks: std::mem::take(&mut blocks), setup: (**setup).clone(), section_id: Some(block.id), section_start: setup.section_start });
        } else {
            blocks.push(block.clone());
        }
    }
    segments.push(SectionSegment { blocks, setup: setup.clone(), section_id: None, section_start: setup.section_start });

    let mut flows: Vec<SectionFlow> = vec![];
    for segment in segments {
        if let Some(previous) = flows.last_mut()
            && segment.section_start == SectionBreak::Continuous
            && same_page_geometry(&previous.setup, &segment.setup)
        {
            previous.push(segment);
        } else {
            flows.push(SectionFlow::new(segment.setup.clone(), segment));
        }
    }

    let note_numbers = super::notes::note_numbers(doc);
    let mut counters = vec![0];
    let mut generated = Generated { index_lines: pureoffice_core::index::build(pureoffice_core::index::entries(doc).into_iter().map(|(e, ..)| (e, 0))).len(), ..Default::default() };
    doc.for_each_block(|b| {
        if let BlockKind::Heading { level, .. } = b.kind { generated.headings[level.clamp(1, 9) as usize - 1] += 1; }
    });
    let mut pages = vec![];
    let mut inlines = std::collections::HashMap::new();
    let mut table_rows = std::collections::HashMap::new();
    let mut endnotes = vec![];
    for flow in flows {
        if flow.blocks.is_empty() {
            let owner = flow.section_targets.first().copied().unwrap_or(flow.last_section_id);
            let mut page = Page {
                setup: flow.setups.get(&owner).cloned().unwrap_or_else(|| flow.setup.clone()),
                section_id: owner, section_targets: flow.section_targets.clone(),
                content_w: flow.setup.content_w(), content_h: flow.setup.content_h(), ..Default::default()
            };
            for (id, _) in &flow.section_ends { add_section_end(&mut page, *id); }
            pages.push(page);
            continue;
        }
        let segment_doc = Document { blocks: flow.blocks, ..Default::default() };
        let mut part = paginate_segment(&segment_doc, &flow.setup, &mut *measure, &note_numbers, &mut counters, generated, &mut endnotes);
        for page in &mut part.pages {
            let mut targets = vec![];
            for placed in page.bands.iter().flat_map(|band| &band.placements) {
                if let Some(owner) = flow.owners.get(&placed.id)
                    && !targets.contains(owner)
                {
                    targets.push(*owner);
                }
            }
            if targets.is_empty() {
                for note in &page.notes {
                    if let Some(owner) = flow.owners.get(&note.pos.block)
                        && !targets.contains(owner)
                    {
                        targets.push(*owner);
                    }
                }
            }
            if targets.is_empty() { targets = flow.section_targets.clone(); }
            let owner = targets.first().copied().unwrap_or(flow.last_section_id);
            page.section_targets = targets;
            page.section_id = owner;
            if let Some(section_setup) = flow.setups.get(&owner) {
                page.setup = section_setup.clone();
                page.content_w = section_setup.content_w();
                page.content_h = section_setup.content_h();
            }
        }
        for (id, after) in &flow.section_ends {
            let page_ix = after.and_then(|block_id| part.pages.iter().rposition(|page| page_has_block(page, block_id)))
                .unwrap_or_else(|| if after.is_none() { 0 } else { part.pages.len().saturating_sub(1) });
            if let Some(page) = part.pages.get_mut(page_ix) { add_section_end(page, *id); }
        }
        pages.extend(part.pages);
        inlines.extend(part.inlines);
        table_rows.extend(part.table_rows);
    }
    let endnotes = super::notes::remeasure_endnotes(endnotes, setup.content_w(), &mut *measure);
    super::notes::append_endnotes(&mut pages, endnotes, setup);
    let mut seen_sections = std::collections::HashSet::new();
    for page in &mut pages {
        page.section_first = !seen_sections.contains(&page.section_id);
        seen_sections.insert(page.section_id);
        seen_sections.extend(page.section_targets.iter().copied());
    }
    let content_h = pages.iter().map(|p| p.content_h).fold(0f32, f32::max);
    Pages { pages, content_h, fingerprint: fingerprint(doc, setup), inlines, table_rows }
}

fn paginate_segment(
    doc: &Document,
    setup: &PageSetup,
    measure: Measure,
    note_numbers: &rustc_hash::FxHashMap<BlockId, u32>,
    counters: &mut [u32],
    generated: Generated,
    endnotes: &mut Vec<super::notes::Endnote>,
) -> Pages {
    let content_w = setup.content_w();
    let content_h = setup.content_h();
    // 分栏: each column is (x, width) inside the text area; blocks measure at
    // the first column's width and remeasure in a column of another width.
    let cols = setup.columns.as_ref().filter(|c| c.count > 1).map(|c| c.layout(content_w)).unwrap_or_else(|| vec![(0., content_w)]);
    let full_w = content_w;
    let content_w = cols[0].1;
    let mut col = 0usize;
    let mut inlines=std::collections::HashMap::new();let mut table_rows=std::collections::HashMap::new();
    doc.for_each_block(|b|match &b.kind {
        BlockKind::TextBox(t) if t.word_art.is_none()=>{let mut s=RunStyle::new(11.,14.,0.,0.);s.line=b.para.line_height(s.line);let w=t.w.unwrap_or(200.).min(content_w);let inner=if matches!(t.shape,crate::model::BoxShape::Rect|crate::model::BoxShape::Ellipse|crate::model::BoxShape::Line) {w-16.} else {let (l,_,r,_)=t.shape.text_inset();w*(1.-l-r)-12.};inlines.insert(b.id,measure_paragraph(b,&s,inner.max(1.),measure));},
        BlockKind::Table(t)=>{let total=t.col_widths.iter().sum::<f32>().max(1.);let mut heights=vec![26f32;t.rows.len()];let mut spans=vec![];for (r,row) in t.rows.iter().enumerate() {for (c,cell) in row.iter().enumerate().filter(|(_,c)|!c.is_covered()) {let w=(content_w*t.col_widths.iter().skip(c).take(cell.colspan.max(1) as usize).sum::<f32>()/total-12.).max(1.);let mut h=4.;for block in &cell.blocks {let mut s=run_style(&block.kind,0);s.line=block.para.line_height(s.line);let lines=measure_paragraph(block,&s,w,measure);h+=lines.iter().map(|l|l.h_or(s.line)).sum::<f32>();inlines.insert(block.id,lines);}let children=cell.blocks.iter().map(|block|cell_rich_child_count(block,inlines.get(&block.id).map(|lines|lines.as_slice()))).sum::<usize>();h+=CELL_RICH_GAP*children.saturating_sub(1) as f32;if cell.vertical {h=super::vertical::cell_height(cell,w,h);}let span=cell.rowspan.max(1) as usize;spans.push((r,span,h));}}for (r,span,h) in spans {let end=(r+span).min(heights.len());if end>r {let have=heights[r..end].iter().sum::<f32>();let extra=(h-have).max(0.)/(end-r) as f32;for row in &mut heights[r..end] {*row+=extra;}}}table_rows.insert(b.id,heights);},_=>{}
    });
    let mut list = chunks(doc, content_w, content_h, measure, counters, generated);for c in &mut list {if let Some(rows)=table_rows.get(&c.id) {c.h=rows.iter().sum::<f32>()+4.;}
        if let Some(lines)=inlines.get(&c.id) {c.h=c.h.max(lines.iter().map(|l|l.h_or(14.)).sum::<f32>()+8.);}}
    let mut notes=super::notes::Flow::new_with_numbers(doc,content_w,measure,note_numbers);
    let mut pages: Vec<Page> = vec![];
    let mut page = Page { setup: setup.clone(), content_w: full_w, content_h, ..Default::default() };
    let mut y = 0f32;
    let mut i = 0usize;
    // task-30 环绕: the bottom y and reserved lane of 四周型/紧密型 floats on
    // this page; text chunks below it take `indent_right += lane` and the
    // band clears once `y` climbs past `float_y`.
    let mut float_y = 0f32;
    let mut float_w = 0f32;
    // The wrap lane needs remeasured lines — find the block by id (the walk
    // mirrors `flatten`'s order so every chunk id resolves).
    fn find(blocks: &[Block], id: BlockId) -> Option<&Block> {
        for b in blocks {
            if b.id == id {
                return Some(b);
            }
            if let BlockKind::Table(t) = &b.kind {
                for row in &t.rows {
                    for cell in row {
                        if let Some(x) = find(&cell.blocks, id) {
                            return Some(x);
                        }
                    }
                }
            }
            if let Some(x) = find(&b.children, id) {
                return Some(x);
            }
        }
        None
    }

    // Next column, or the next page after the last column (`whole`: 分页符).
    let ncols = cols.len();
    let flush = |pages: &mut Vec<Page>, page: &mut Page, y: &mut f32, float_y: &mut f32, float_w: &mut f32, col: &mut usize, whole: bool| {
        if !whole && *col + 1 < ncols {
            *col += 1;
        } else {
            super::notes::finish_page(pages,std::mem::take(page));
            *page = Page { setup: setup.clone(), content_w: full_w, content_h, ..Default::default() };
            *col = 0;
        }
        *y = 0.;
        *float_y = 0.;
        *float_w = 0.;
    };
    // A placement moves into its column: the column's left edge shifts `x`
    // and the rest of the text area becomes right indent.
    let in_col = |mut placed: Placed, col: usize| {
        let (cx, cw) = cols[col];
        placed.x += cx;
        placed.indent_right += full_w - cx - cw;
        placed
    };

    while i < list.len() {
        let c = &list[i];
        if c.page_break {
            if y > 0. || !page.bands.is_empty() {
                flush(&mut pages, &mut page, &mut y, &mut float_y, &mut float_w, &mut col, true);
            }
            i += 1;
            continue;
        }
        // Keep-with-next: a heading stays with the first line it introduces.
        if !c.atomic
            && matches!(c.style.size, s if s > BODY_SIZE)
            && y > 0.
            && let Some(next) = list.get(i + 1)
        {
            let next_line = next.lines.first().map_or(next.style.line, |l| l.h_or(next.style.line));
            let need = c.before + c.h + c.after + next.before.max(0.) + next_line;
            if y + need + super::notes::height(&page) > content_h && page.used > 0. {
                flush(&mut pages, &mut page, &mut y, &mut float_y, &mut float_w, &mut col, false);
            }
        }
        let before = if y == 0. { c.top } else { c.before };
        let avail = content_h - y - before;
        if c.atomic && !c.lines.is_empty() {
            let mut from = 0;
            while from < c.lines.len() {
                let before = if from > 0 { 0. } else if y == 0. { c.top } else { c.before };
                let room = content_h - y - before - super::notes::height(&page) - TOC_PAD;
                let n = (room / TOC_LINE + 0.001).floor().max(0.) as usize;
                if n == 0 && y > 0. {
                    flush(&mut pages, &mut page, &mut y, &mut float_y, &mut float_w, &mut col, false);
                    continue;
                }
                let to = (from + n.max(1)).min(c.lines.len());
                let h = TOC_PAD + (to - from) as f32 * TOC_LINE;
                let placed = Placed {
                    id: c.id, style: c.style, lines: c.lines[from..to].to_vec(), y: y + before, x: c.x,
                    marker: None, atomic: true, overlay: false, h,
                    continued: from > 0, align: c.align, indent_first: 0., indent_right: c.indent_right,
                };
                push_placed(&mut page, in_col(placed, col));
                y += before + h + c.after;
                from = to;
                if from < c.lines.len() { flush(&mut pages, &mut page, &mut y, &mut float_y, &mut float_w, &mut col, false); }
            }
            i += 1;
            continue;
        }
        if c.atomic {
            let refs=find(&doc.blocks,c.id).map(|b|notes.atomic_refs(b)).unwrap_or_default();
            let added=notes.height(&refs);
            let reserve=if added>0.&&added+super::notes::GAP+c.h>content_h {notes.first_height(&refs)} else {added};
            let note_h=super::notes::height(&page)+reserve;
            let note_h=note_h+if page.notes.is_empty()&&note_h>0. {super::notes::GAP} else {0.};
            // 环绕 (task-30): the float anchors here and takes no flow height;
            // 四周型/紧密型 also reserve the right lane until their bottom.
            if c.wrap.is_some() {
                // 形状: a floating shape sits at its posOffset from the column / anchor paragraph.
                let off = find(&doc.blocks, c.id).and_then(|b| match &b.kind { BlockKind::TextBox(t) => Some(t.pos), _ => None }).unwrap_or((0., 0.));
                let placed = Placed {
                    id: c.id, style: c.style, lines: vec![], y: y + before + off.1, x: c.x + off.0,
                    marker: c.marker.clone(), atomic: true, overlay: true, h: c.h,
                    continued: false, align: c.align, indent_first: c.indent_first, indent_right: c.indent_right,
                };
                let top = placed.y;
                notes.accept(&refs,&mut page);
                push_placed(&mut page, in_col(placed, col));
                if matches!(c.wrap, Some(crate::model::ImageWrap::Square) | Some(crate::model::ImageWrap::Tight)) {
                    let w = find(&doc.blocks, c.id)
                        .map(|b| match &b.kind {
                            BlockKind::TextBox(t) => t.w.unwrap_or(200.).min(content_w),
                            _ => images::block_w(b, content_w),
                        })
                        .unwrap_or(c.h);
                    float_y = top + c.h;
                    float_w = w + 8.;
                }
                i += 1;
                continue;
            }
            if c.h + before + note_h > avail && y > 0. {
                flush(&mut pages, &mut page, &mut y, &mut float_y, &mut float_w, &mut col, false);
                continue;
            }
            let placed = Placed {
                id: c.id,
                style: c.style,
                lines: vec![],
                y: y + before,
                x: c.x,
                marker: c.marker.clone(),
                atomic: true,
                overlay: false,
                h: c.h,
                continued: false,
                align: c.align,
                indent_first: c.indent_first,
                indent_right: c.indent_right,
            };
            notes.accept(&refs,&mut page);
            push_placed(&mut page, in_col(placed, col));
            y += before + c.h + if c.h + before > content_h { 0. } else { c.after };
            i += 1;
            continue;
        }
        // Split by whole lines. A tail that starts a page drops its space
        // before (before must be recomputed after every flush).
        // task-30: while a 环绕 float band is live the column loses `float_w`
        // on the right; the whole chunk remeasures at the narrowed width.
        let mut indent_right = c.indent_right;
        let mut lines: Vec<Line> = c.lines.clone();
        let marker_w = if c.marker.is_some() { MARKER_W } else { 0. };
        let narrowed = float_w > 0. && float_y > y;
        let mut measured_w = cols[col].1;
        if (narrowed || (measured_w - content_w).abs() > 0.5)
            && let Some(b) = find(&doc.blocks, c.id)
        {
            if narrowed { indent_right += float_w; }
            lines = measure_paragraph(b, &c.style, (measured_w - c.x - marker_w - c.indent_right - c.indent_first - if narrowed { float_w } else { 0. }).max(8.), measure);
        }
        // A paragraph running on into a column of another width rewraps its tail.
        let rewrap = |lines: &mut Vec<Line>, line_ix: &mut usize, measured_w: &mut f32, col: usize, measure: Measure| {
            let w = cols[col].1;
            if (w - *measured_w).abs() <= 0.5 || *line_ix >= lines.len() { return; }
            let Some(b) = find(&doc.blocks, c.id) else { return };
            let from = lines[*line_ix].start;
            let mut tail = b.clone();
            tail.text = b.text.slice(from..b.text.text.len());
            let mut next = measure_paragraph(&tail, &c.style, (w - c.x - marker_w - c.indent_right - c.indent_first).max(8.), measure);
            for l in &mut next { l.start += from; l.end += from; }
            lines.truncate(*line_ix);
            lines.extend(next);
            *measured_w = w;
        };
        let mut line_ix = 0usize;
        let mut continued = false;
        loop {
            let before = if line_ix > 0 { 0. } else if y == 0. { c.top } else { c.before };
            let avail = (content_h - y - before).max(0.);
            // Rows have real heights (equations inflate theirs): take as many
            // whole lines as fit, but always at least one on a fresh page.
            let mut fit = 0usize;
            let mut used = 0f32;
            let mut refs=vec![];let mut note_h=super::notes::height(&page);
            for l in &lines[line_ix..] {
                let lh = l.h_or(c.style.line);
                let next=notes.refs(c.id,l.start..l.end);let added=notes.height(&next);
                let next_h=note_h+added+if note_h==0.&&added>0. {super::notes::GAP} else {0.};
                // Notes too tall even for a fresh page can start here and continue.
                let required=if added>0.&&added+super::notes::GAP+lh>content_h {
                    note_h+notes.first_height(&next)+if note_h==0. {super::notes::GAP} else {0.}
                } else {next_h};
                if used + lh + required > avail + 0.01 {
                    break;
                }
                refs.extend(next);note_h=next_h;
                fit += 1;
                used += lh;
            }
            if fit == 0 {
                if y > 0. {
                    flush(&mut pages, &mut page, &mut y, &mut float_y, &mut float_w, &mut col, false);
                    rewrap(&mut lines, &mut line_ix, &mut measured_w, col, &mut *measure);
                    continued = true;
                    continue;
                }
                fit = 1; // a page shorter than one line still shows that line
                refs=notes.refs(c.id,lines[line_ix].start..lines[line_ix].end);
            }
            let remain = lines.len() - line_ix;
            let n = fit.min(remain);
            let slice: Vec<Line> = lines[line_ix..line_ix + n].to_vec();
            let slice_h: f32 = slice.iter().map(|l| l.h_or(c.style.line)).sum();
            let last = line_ix + n >= lines.len();
            let placed = Placed {
                id: c.id,
                style: c.style,
                lines: slice,
                y: y + before,
                x: c.x,
                marker: if line_ix == 0 { c.marker.clone() } else { None },
                atomic: false,
                h: slice_h,
                continued,
                overlay: false,
                align: c.align,
                indent_first: c.indent_first,
                indent_right,
            };
            notes.accept(&refs,&mut page);
            push_placed(&mut page, in_col(placed, col));
            y += before + slice_h + if last { c.after } else { 0. };
            line_ix += n;
            if last {
                break;
            }
            flush(&mut pages, &mut page, &mut y, &mut float_y, &mut float_w, &mut col, false);
            rewrap(&mut lines, &mut line_ix, &mut measured_w, col, &mut *measure);
            continued = true;
        }
        i += 1;
    }
    if y > 0. || !page.bands.is_empty() || pages.is_empty() {
        super::notes::finish_page(&mut pages,page);
    }
    endnotes.extend(notes.take_endnotes());
    Pages { pages, content_h, fingerprint: fingerprint(doc, setup),inlines,table_rows }
}

/// Append a placement, starting a new band at a page break or a big gap.
fn push_placed(page: &mut Page, placed: Placed) {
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
    fn rich_measure(b:&Block,s:&RunStyle,w:f32)->Vec<Line> {rich_lines(&b.text,s,w,&mut |text,_,size| (text.graphemes(true).count() as f32*size*0.55,size*0.8,size*0.2))}

    #[test]
    fn pr18_round4_0003_saved_body_keeps_its_22px_line_box() {
        let doc = Document { blocks: vec![Block::text("line\nline")], ..Default::default() };
        let reopened = crate::docx::import(&crate::docx::export(&doc, &Default::default()).bytes, &Default::default()).unwrap().doc;
        let parts = chunks(&reopened, 400., 600., &mut rich_measure, &mut [0; 32], Generated::default());
        assert_eq!(parts[0].style.line, 22.); assert_eq!(parts[0].lines[0].h, 22.);
    }

    #[test]
    fn pr18_round3_0003_absolute_spacing_participates_in_pagination() {
        for spacing in [crate::model::AbsoluteLineSpacing::Exact(480), crate::model::AbsoluteLineSpacing::AtLeast(480)] {
            let mut block = Block::text("line"); block.para.absolute_line_spacing = Some(spacing);
            let document = Document { blocks: vec![block], ..Default::default() };
            let parts = chunks(&document, 400., 600., &mut rich_measure, &mut [0; 32], Generated::default());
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
        assert_eq!(pages.pages[0].setup, custom);
        assert!(pages.pages[0].content_w < pages.pages.last().unwrap().content_w);
        assert!(pages.pages.iter().flat_map(|p| &p.bands).flat_map(|b| &b.placements).all(|p| p.id != doc.blocks[1].id));
        assert!(pages.pages.iter().any(|page| page.section_end == Some(doc.blocks[1].id)));
        assert_eq!(pages.pages.last().unwrap().setup, PageSetup::default());

        let mut next = PageSetup::default();
        next.custom_paper_mm = Some((190., 250.));
        doc.blocks = vec![
            Block::new(BlockKind::Section { setup: Box::new(custom.clone()), raw: String::new(), source_hf_refs: None }, RichText::default()),
            Block::new(BlockKind::Section { setup: Box::new(next.clone()), raw: String::new(), source_hf_refs: None }, RichText::default()),
            para("after consecutive sections"),
        ];
        let pages = paginate_est(&doc, &PageSetup::default());
        assert_eq!(pages.pages.len(), 3);
        assert_eq!(pages.pages[0].setup, custom);
        assert_eq!(pages.pages[0].section_end, Some(doc.blocks[0].id));
        assert_eq!(pages.pages[1].setup, next);
        assert_eq!(pages.pages[1].section_end, Some(doc.blocks[1].id));
        assert_eq!(pages.pages[2].setup, PageSetup::default());
    }

    #[test]
    fn continuous_sections_share_page_only_when_geometry_matches() {
        let section = Block::new(BlockKind::Section {
            setup: Box::new(PageSetup::default()), raw: String::new(), source_hf_refs: None,
        }, RichText::default());
        let section_id = section.id;
        let same = doc(vec![para("before"), section, para("after")]);
        let mut continuous = PageSetup::default();
        continuous.section_start = SectionBreak::Continuous;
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
        changed.section_start = SectionBreak::Continuous;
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
        later_setup.section_start = SectionBreak::Continuous;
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
        later_setup.section_start = SectionBreak::Continuous;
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
            assert_eq!(page.setup, later_setup);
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
