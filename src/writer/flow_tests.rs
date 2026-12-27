//! A layout after an edit equals the one made from nothing, in every page,
//! line, position and number, whatever was edited; and it only places what the
//! edit reaches.
//!
//! PURE_LAYOUT_SEEDS=n (or a..b) runs those seeds, PURE_LAYOUT_STEPS=m edits each.

use super::flow::Shaping;
use super::layout::{Line, Pages, RunStyle, TablePart, cell_paras, cell_parts, para_lines, rich_lines};
use super::render::Seen;
use super::notes;
use crate::editor::core::{Core, EditKind, HeaderFooterSlot, Pos, Selection, ordered_marker, ordered_number};
use crate::model::*;
use crate::page::{Columns, PageSetup};
use pureoffice_core::editor::table_ops::{CellSel, CellSelKind};
use std::prelude::v1::test;
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 11) as usize % n.max(1) }
    fn chance(&mut self, percent: usize) -> bool { self.below(100) < percent }
    fn px(&mut self, n: usize) -> f32 { self.below(n) as f32 }
}

fn text(rng: &mut Rng) -> RichText {
    let mut t = RichText::default();
    for _ in 0..1 + rng.below(3) {
        let mut marks = Marks::default();
        if rng.chance(20) { marks.bold = true; }
        if rng.chance(12) { marks.size = Some(10. + rng.px(30)); }
        if rng.chance(4) { marks.ext = Some(Box::new(MarkExt { index: Some(format!("entry {}:sub", rng.below(4))), ..Default::default() })); }
        let words = if rng.chance(8) { 150 } else { 1 + rng.below(24) };
        t.push(&["word ", "文字 ", "a ", "longer-word "][rng.below(4)].repeat(words), marks);
    }
    if rng.chance(5) { t.push("\ttab\tstop", Marks::default()); }
    if rng.chance(8) { inline(&mut t, InlineKind::Equation("x".into())); }
    if rng.chance(12) { note(&mut t, rng); }
    t
}

fn inline(t: &mut RichText, kind: InlineKind) { t.push("\u{fffc}", Marks { inline: Some(crate::docxml::to_inline(kind)), ..Default::default() }); }

fn note(t: &mut RichText, rng: &mut Rng) {
    let n = if rng.chance(8) { 90 } else { 1 + rng.below(12) };
    inline(t, InlineKind::Note(NoteBody { end: rng.chance(30), body: RichText::plain("note body ".repeat(n)) }));
}

/// A numbered item, now and then with a number of its own, just before those of two or three digits as well.
fn number(rng: &mut Rng) -> BlockKind { BlockKind::Ordered { seq: rng.chance(20).then(|| ([0, 5, 95][rng.below(3)] + rng.below(9)) as u32) } }

fn paragraph_kind(rng: &mut Rng) -> BlockKind {
    match rng.below(14) {
        0 | 1 => BlockKind::Heading { level: 1 + rng.below(4) as u8, seq_auto: false },
        2 => BlockKind::Bullet,
        3 | 4 => number(rng),
        5 => BlockKind::Todo { done: rng.chance(50) },
        6 => BlockKind::Code { lang: String::new(), caption: None, wrap: true },
        7 => BlockKind::Quote,
        _ => BlockKind::Text,
    }
}

fn wrap(rng: &mut Rng) -> Option<ImageWrap> { [None, Some(ImageWrap::Square), Some(ImageWrap::Tight), Some(ImageWrap::TopBottom), Some(ImageWrap::InFront)][rng.below(5)] }

fn boxed(rng: &mut Rng) -> Block { loop { let b = block(rng, true); if super::layout::is_box(&b.kind) { return b } } }

fn block(rng: &mut Rng, nested: bool) -> Block {
    let mut b = match rng.below(if nested { 24 } else { 34 }) {
        0 => Block::new(BlockKind::Divider, Default::default()),
        1 => Block::new(BlockKind::Image { src_kind: "path".into(), src: "none.png".into(), width: rng.chance(60).then(|| 20. + rng.px(150)), height: rng.chance(60).then(|| 20. + rng.px(200)), caption: None, crop: None, wrap: wrap(rng) }, Default::default()),
        2 => Block::new(BlockKind::TextBox(TextBox { w: Some(40. + rng.px(120)), h: Some(20. + rng.px(90)), wrap: wrap(rng), pos: (rng.px(20), rng.px(20)), ..Default::default() }), text(rng)),
        24 | 25 => {
            let mut t = pureoffice_core::legacy::table_block((0..1 + rng.below(4)).map(|r| (0..2).map(|c| format!("cell {r} {c} {}", "x ".repeat(rng.below(20)))).collect()).collect());
            if let BlockKind::Table(table) = &mut t.kind { for c in table.rows.iter_mut().flatten() { if rng.chance(20) { c.blocks = (0..1 + rng.below(3)).map(|_| Block::new(paragraph_kind(rng), text(rng))).collect(); if c.blocks[0].kind.is_list() { let b = Block::new(paragraph_kind(rng), text(rng)); c.blocks[0].children.push(b); } } } }
            if let BlockKind::Table(table) = &mut t.kind {
                // Sometimes with a table in a cell, or a picture or a text box …
                if rng.chance(25) { let at = rng.below(2); table.rows[0][at].blocks.push(pureoffice_core::legacy::table_block((0..1 + rng.below(3)).map(|r| (0..2).map(|c| format!("inner {r} {c} {}", "x ".repeat(rng.below(12)))).collect()).collect())); }
                if rng.chance(20) { let at = rng.below(2); let b = boxed(rng); table.rows[0][at].blocks.push(b); }
                // … or longer than a page, all of it or one cell, with rows that are shown again and merged cells.
                if rng.chance(30) { for _ in 0..rng.below(40) { let row = table.rows[0].iter().map(|_| TableCell { blocks: vec![Block::text(&"y ".repeat(rng.below(30)))], ..TableCell::empty() }).collect(); table.rows.push(row); } }
                if rng.chance(15) { let (r, at) = (rng.below(table.rows.len()), rng.below(2)); table.rows[r][at].blocks.extend((0..rng.below(40)).map(|_| Block::new(paragraph_kind(rng), text(rng)))); }
                table.row_revisions = vec![None; table.rows.len()];
                table.header_rows = rng.below(3).min(table.rows.len());
                if table.rows.len() > 3 && rng.chance(40) { let r = rng.below(table.rows.len() - 2); table.rows[r][0].rowspan = 3; for row in &mut table.rows[r + 1..r + 3] { row[0] = TableCell::covered(); } }
                if rng.chance(20) { for c in table.rows.iter_mut().flatten() { c.valign = [None, Some("middle".into()), Some("bottom".into())][rng.below(3)].clone(); } }
            }
            t
        }
        26 => Block::new(BlockKind::PageBreak, Default::default()),
        27 => pureoffice_core::toc::block(1 + rng.below(3) as u8),
        28 => pureoffice_core::index::block(1 + rng.below(2) as u8),
        29 | 30 => {
            let mut b = Block::new(BlockKind::Callout { emoji: "💡".into(), bg: None, border: None, text_color: None }, Default::default());
            b.children = (0..1 + rng.below(4)).map(|_| block(rng, true)).collect();
            b
        }
        _ => {
            let mut b = Block::new(paragraph_kind(rng), text(rng));
            if b.kind.nests() && !nested && rng.chance(40) { b.children = (0..1 + rng.below(3)).map(|_| block(rng, true)).collect(); }
            b
        }
    };
    if rng.chance(15) { format(&mut b.para, rng); }
    b
}

fn format(p: &mut Paragraph, rng: &mut Rng) {
    match rng.below(7) {
        0 => p.space_before = rng.px(30),
        1 => p.space_after = rng.px(30),
        2 => p.indent_left = rng.px(40),
        3 => p.indent_right = rng.px(40),
        4 => p.indent_first = rng.px(30),
        5 => p.line_spacing = 1. + rng.px(20) / 10.,
        _ => p.absolute_line_spacing = Some(AbsoluteLineSpacing::Exact(200 + rng.below(500) as i32)),
    }
}

fn setup(rng: &mut Rng) -> PageSetup {
    let mut s = PageSetup { custom_paper_mm: Some((60. + rng.px(40), 50. + rng.px(70))), ..Default::default() };
    (s.margins.left, s.margins.right, s.margins.top, s.margins.bottom) = (10., 10. + rng.px(10), 10., 10. + rng.px(10));
    if rng.chance(35) { s.columns = Some(Columns { count: 2 + rng.below(2) as u8, space: 8., widths: if rng.chance(50) { vec![1., 1.4, 0.8] } else { vec![] }, separator: false }); }
    if rng.chance(40) { s.section_start = SectionBreak::Continuous; }
    s
}

/// The text blocks a caret can go to.
fn texts(c: &Core) -> Vec<BlockId> { c.units().iter().filter(|u| u.text && u.id != crate::editor::core::TITLE).map(|u| u.id).collect() }

fn caret(c: &mut Core, rng: &mut Rng) -> Option<BlockId> {
    let ids = texts(c);
    let id = *ids.get(rng.below(ids.len()))?;
    let t = c.text_of(id)?.text.clone();
    let mut at = rng.below(t.len() + 1);
    while !t.is_char_boundary(at) { at -= 1; }
    c.sel = Selection::caret(Pos::new(id, at));
    (c.block_sel, c.cell_sel) = (None, None);
    Some(id)
}

/// One random edit. The document's structure is changed directly as well: a layout has to hold for any document.
fn step(c: &mut Core, rng: &mut Rng) -> String {
    let id = caret(c, rng);
    let n = c.doc.blocks.len();
    let at = rng.below(n);
    let what = rng.below(42);
    match what {
        0..=6 => c.insert_text(["x", "typed ", "字", "a much longer run of words "][rng.below(4)]),
        7 => c.backspace(),
        8 => c.delete_forward(),
        9 | 10 => c.enter(),
        11 => { if let Some(id) = id { c.sel = Selection::caret(Pos::new(id, 0)); } c.backspace(); }
        12 => { let k = paragraph_kind(rng); if let Some(id) = id { c.turn_into(&[id], k); } }
        13 => { let mut p = Paragraph::default(); format(&mut p, rng); if let Some(id) = id { c.update_paragraph(&[id], |q| *q = p); } }
        14 => {
            let (cap, borders) = (rng.chance(50), rng.chance(50));
            if let Some(id) = id { c.update_para_ext(&[id], |e| {
                e.drop_cap = cap.then_some(DropCap { lines: 2, margin: false, font: None, distance: 0. });
                e.borders = borders.then(|| ParaBorders { line: Default::default(), sides: [true; 4] });
            }); }
        }
        15 | 16 => { c.checkpoint(EditKind::Other); let b = block(rng, false); c.doc.blocks.insert(at, b); }
        17 => { c.checkpoint(EditKind::Other); let to = (at + 1 + rng.below(4)).min(n); c.doc.blocks.drain(at..to); if c.doc.blocks.is_empty() { c.doc.blocks.push(Block::text("")); } }
        18 => { c.checkpoint(EditKind::Other); if n > 1 { let b = c.doc.blocks.remove(at); let to = rng.below(n); c.doc.blocks.insert(to, b); } }
        19..=21 => for _ in 0..1 + rng.below(4) { c.undo(); },
        22 | 23 => for _ in 0..1 + rng.below(4) { c.redo(); },
        24 => { let s = setup(rng); c.set_page_state(PageSetup { section_start: Default::default(), ..s }); }
        25 => { let section = c.doc.blocks.iter().filter(|b| matches!(b.kind, BlockKind::Section { .. })).map(|b| b.id).nth(rng.below(3)); c.insert_header_footer_text_for(section, HeaderFooterSlot::Header, "header"); }
        26 | 27 => { c.checkpoint(EditKind::Other); let s = setup(rng); c.doc.blocks.insert(at, Block::new(BlockKind::Section { setup: Box::new(s), raw: String::new(), source_hf_refs: None }, Default::default())); }
        28 => if let Some(i) = c.doc.blocks.iter().position(|b| matches!(b.kind, BlockKind::Section { .. })) {
            c.checkpoint(EditKind::Other);
            if rng.chance(50) { c.doc.blocks.remove(i); } else { let s = setup(rng); if let BlockKind::Section { setup, .. } = &mut c.doc.blocks[i].kind { **setup = s; } }
        },
        29 => { c.insert_note(rng.chance(30), &"a new note ".repeat(1 + rng.below(20))); }
        30 => { c.insert_equation("y"); }
        31 => { let on = rng.chance(50); c.set_tracking(on, "Author"); }
        32 => { c.review_all(rng.chance(50)); }
        33 => if let Some(id) = id { c.toggle_fold(id); },
        34 => if let Some(table) = c.doc.blocks.iter().find(|b| matches!(b.kind, BlockKind::Table(_))).map(|b| b.id) {
            match rng.below(4) {
                0 => c.table_insert(table, false, 1),
                1 => { c.table_set_width(table, 0, 30. + rng.px(100)); }
                2 => { c.select_cells(CellSel { table, anchor: (0, 0), head: (0, 1), kind: CellSelKind::Range }); c.table_merge(); }
                _ => { c.caret_in_cell(table, 0, 0); c.insert_text("in a cell "); }
            }
        },
        35 => if let Some(i) = c.doc.blocks.iter().position(|b| matches!(b.kind, BlockKind::Image { .. } | BlockKind::TextBox(_))) { c.checkpoint(EditKind::Other); let w = wrap(rng); match &mut c.doc.blocks[i].kind { BlockKind::Image { wrap, .. } => *wrap = w, BlockKind::TextBox(t) => t.wrap = w, _ => {} } },
        36 => if let Some(id) = id { c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, c.text_of(id).map_or(0, |t| t.len())) }; c.toggle_mark(|m| m.bold, |m, on| { m.bold = on; m.size = on.then_some(26.); }); },
        37 => if let (ids, i) = (texts(c), rng.below(n)) && let (Some(&a), Some(&b)) = (ids.get(i), ids.get(i + 1 + rng.below(4))) { c.sel = Selection { anchor: Pos::new(a, 0), head: Pos::new(b, 0) }; c.delete_selection(); },
        38 => if let Some(id) = id { c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, c.text_of(id).map_or(0, |t| t.text.chars().next().map_or(0, char::len_utf8))) }; c.mark_index_entry("marked"); },
        39 => { c.checkpoint(EditKind::Other); for b in c.doc.blocks[at..].iter_mut().take(1 + rng.below(14)).filter(|b| b.kind.nests()) { b.kind = BlockKind::Ordered { seq: None }; } }
        40 => if let Some(b) = c.doc.blocks[at..].iter().find(|b| matches!(b.kind, BlockKind::Ordered { .. })).map(|b| b.id) { c.set_ordered_number(b, 1 + rng.below(120) as u32, rng.chance(30)); },
        // Another empty paragraph, with marks waiting at the caret or not.
        _ => { c.enter(); c.enter(); c.pending_marks = rng.chance(70).then(|| Marks { size: Some(40.), ..Default::default() }); }
    }
    format!("{what} at {at} ({id:?}), now {} blocks", c.doc.blocks.len())
}

const SHAPING: Shaping = ("body", "mono", 700., false);

/// Every equation counts one, and a text with equations has a first line that is
/// taller the higher their number: a layout that misses a number is another one.
fn layout(pages: &mut Pages, c: &Core) { layout_to(pages, c, usize::MAX) }

/// Of the first `upto` blocks only.
fn layout_to(pages: &mut Pages, c: &Core, upto: usize) {
    let waiting = c.pending_marks.as_ref().filter(|_| c.text_of(c.sel.head.block).is_some_and(|t| t.is_empty())).map(|_| c.sel.head.block);
    let number = |blocks: &[Block], map: &mut super::layout::Numbers, n: &mut u32| {
        fn walk(b: &Block, map: &mut super::layout::Numbers, n: &mut u32) {
            let eqs = super::equations::eq_spans(&b.text).len() as u32;
            if eqs > 0 { map.insert(b.id, *n); *n += eqs; }
            if let BlockKind::Table(t) = &b.kind { for b in t.rows.iter().flatten().flat_map(|c| &c.blocks) { walk(b, map, n); } }
            for b in &b.children { walk(b, map, n); }
        }
        for b in blocks { walk(b, map, n); }
    };
    let news = pages.look(&c.doc, upto, c.page_state().shared(), SHAPING, waiting.and_then(|id| c.top_of(id)), &number);
    let eq_nos = pages.eq_nos.clone();
    pages.place(news, &mut |b: &Block, s: &RunStyle, w: f32| {
        if b.text.text.is_empty() { return vec![Line { start: 0, end: 0, h: if waiting == Some(b.id) { 54. } else { 0. } }] }
        let mut lines = rich_lines(&b.text, s, w, &mut |text, _, size| (text.graphemes(true).count() as f32 * size * 0.55, size * 0.8, size * 0.2));
        if let Some(n) = eq_nos.get(&b.id).filter(|_| !super::equations::eq_spans(&b.text).is_empty()) { lines[0].h += (n % 7) as f32 * 3.; }
        lines
    });
}

/// `kept` against a layout from nothing.
fn compare(kept: &Pages, c: &Core) -> Result<(), String> { compare_to(kept, c, usize::MAX) }

fn compare_to(kept: &Pages, c: &Core, upto: usize) -> Result<(), String> {
    let mut fresh = Pages::default();
    layout_to(&mut fresh, c, upto);
    for (i, (a, b)) in kept.pages.iter().zip(&fresh.pages).enumerate() {
        if a != b {
            let short = |p: &super::layout::Page| { let mut p = p.clone(); p.setup = Arc::default(); format!("{p:#?}") };
            let (a, b) = (short(a), short(b));
            let at = a.lines().zip(b.lines()).position(|(a, b)| a != b).unwrap_or(0);
            let near = |s: &str| s.lines().skip(at.saturating_sub(30)).take(40).collect::<Vec<_>>().join("\n");
            return Err(format!("page {i} of {}:\n--- kept\n{}\n--- from nothing\n{}", fresh.pages.len(), near(&a), near(&b)));
        }
    }
    numbered(kept, &c.doc.blocks[..upto.min(c.doc.blocks.len())])?;
    whole_tables(kept, c)?;
    framed(kept)?;
    if kept.pages.len() != fresh.pages.len() { return Err(format!("{} pages, {} from nothing", kept.pages.len(), fresh.pages.len())); }
    let same = |name: &str, same: bool| if same { Ok(()) } else { Err(format!("{name} differ")) };
    same("lines in boxes and cells", kept.inlines == fresh.inlines)?;
    same("rows of tables", kept.table_rows == fresh.table_rows)?;
    same("equation numbers", kept.eq_nos == fresh.eq_nos)?;
    same("note numbers", kept.note_nos == fresh.note_nos && (upto < c.doc.blocks.len() || *kept.note_nos == notes::note_numbers(&c.doc)))?;
    same("heights", kept.content_h == fresh.content_h && kept.fingerprint == fresh.fingerprint)?;
    same("indexes", super::index_ui::index_lines(kept) == super::index_ui::index_lines(&fresh))?;
    kept.kept.equals(&fresh.kept)?;
    // Everything of a block is on the pages it is looked for on.
    for (top, b) in c.doc.blocks.iter().enumerate() {
        let on = kept.with_top(top, b.id);
        let mut ids = std::collections::HashSet::new();
        super::layout::each_below(b, &mut |b| { ids.insert(b.id); });
        for (i, page) in kept.pages.iter().enumerate() {
            if !on.contains(&i) && page.bands.iter().flat_map(|b| &b.placements).any(|p| ids.contains(&p.id)) { return Err(format!("block {top} is on page {i}, looked for on {on:?}")); }
        }
    }
    Ok(())
}

/// What is in a 引用 or 高亮块 is in its frame on the page, and nothing else is.
fn framed(pages: &Pages) -> Result<(), String> {
    for (i, page) in pages.pages.iter().enumerate() {
        let frames = page.frames();
        for p in page.bands.iter().flat_map(|b| &b.placements).filter(|p| !p.overlay && p.height() > 0.) {
            let (x, y) = ((p.x, page.content_w - p.indent_right.max(0.)), (p.y, p.y + p.height()));
            for f in &p.frames { if !frames.iter().any(|d| d.id == f.id && d.x <= x.0 + 0.01 && d.y <= y.0 + 0.01 && d.y + d.h >= y.1 - 0.01) { return Err(format!("{:?} on page {i} is not in {f:?}: {frames:?}", p.id)); } }
            for d in frames.iter().filter(|d| !p.frames.iter().any(|f| f.id == d.id)) {
                if d.x < x.1 - 0.01 && x.0 < d.x + d.w - 0.01 && d.y < y.1 - 0.01 && y.0 < d.y + d.h - 0.01 { return Err(format!("{:?} on page {i} at {x:?} {y:?} is in a frame it doesn't belong to: {d:?}", p.id)); }
            }
        }
    }
    Ok(())
}

/// The parts of a table follow each other from its top to its end, stay on
/// their pages, and have every line in the cells once.
fn whole_tables(pages: &Pages, c: &Core) -> Result<(), String> {
    fn lines(t: &Table, rows: &[f32], top: f32, pages: &Pages, out: &mut Vec<(f32, f32)>) {
        let mut y = top;
        for (r, (row, h)) in t.rows.iter().zip(rows).enumerate() {
            for cell in row.iter().filter(|c| !c.is_covered()) {
                for part in cell_parts(cell, rows.iter().skip(r).take(cell.rowspan as usize).sum(), &pages.inlines, &pages.table_rows) {
                    if let BlockKind::Table(t) = &part.para.block.kind { lines(t, &pages.table_rows[&part.para.block.id], y + part.y, pages, out); continue }
                    out.extend(part.boxes().map(|(at, h)| (y + at, h)));
                }
            }
            y += h;
        }
    }
    let mut parts: std::collections::HashMap<BlockId, Vec<(f32, f32, f32, f32)>> = Default::default();
    for (i, page) in pages.pages.iter().enumerate() {
        for p in page.bands.iter().flat_map(|b| &b.placements) {
            let Some(rows) = pages.table_rows.get(&p.id) else { continue };
            let all = rows.iter().sum::<f32>();
            let part = p.part.unwrap_or(TablePart { from: 0., to: all, head: 0. });
            if (p.h - (part.head + part.to - part.from) - if part.to == all { 4. } else { 0. }).abs() > 0.01 { return Err(format!("{:?} on page {i} is {} tall: {part:?}", p.id, p.h)); }
            if p.y > 0. && p.y + part.head + part.to - part.from > page.content_h + 0.02 { return Err(format!("{:?} runs off page {i}: {} {part:?}, {}", p.id, p.y, page.content_h)); }
            parts.entry(p.id).or_default().push((part.from, part.to, all, page.content_h - part.head));
        }
    }
    for (id, parts) in parts {
        let mut at = 0.;
        for (from, to, ..) in &parts { if (from - at).abs() > 0.01 || to <= from { return Err(format!("{id:?} goes on at {from} after {at}: {parts:?}")); } at = *to; }
        if (at - parts[0].2).abs() > 0.01 { return Err(format!("{id:?} ends at {at}: {parts:?}")); }
        let Some(t) = c.table(id) else { return Err(format!("{id:?} is gone")) };
        let mut all = vec![];
        lines(t, &pages.table_rows[&id], 0., pages, &mut all);
        // Where nothing can be told apart a box is cut after all: next to something taller than a page.
        let room = parts.iter().map(|p| p.3).fold(f32::MAX, f32::min);
        for (y, h) in all {
            let on = parts.iter().filter(|(from, to, ..)| Seen { from: *from, to: *to, shift: 0. }.has(y, h)).count();
            if on != 1 && (on == 0 || h < room && !parts.iter().any(|p| p.1 - p.0 > room - 0.02)) { return Err(format!("{id:?} has what is {y} down, {h} tall, on {on} pages: {parts:?}")); }
        }
    }
    Ok(())
}

/// Every numbered item shows its number among its siblings, once, written for the lists it is in.
fn numbered(pages: &Pages, blocks: &[Block]) -> Result<(), String> {
    fn walk(blocks: &[Block], level: usize, out: &mut std::collections::HashMap<BlockId, String>) {
        for (i, b) in blocks.iter().enumerate() {
            if matches!(b.kind, BlockKind::Ordered { .. }) { out.insert(b.id, ordered_marker(ordered_number(blocks, i), level)); }
            walk(&b.children, if b.kind.is_list() { level + 1 } else if b.kind.is_container() { 0 } else { level }, out);
        }
    }
    let mut numbers = Default::default();
    walk(blocks, 0, &mut numbers);
    let mut shown = std::collections::HashSet::new();
    for p in pages.pages.iter().flat_map(|p| &p.bands).flat_map(|b| &b.placements) {
        let Some(n) = numbers.get(&p.id) else { continue };
        if p.marker.as_ref().is_some_and(|m| m != n) || p.marker.is_some() != shown.insert(p.id) { return Err(format!("{:?} shows {:?}, not {n}", p.id, p.marker)); }
    }
    Ok(())
}

fn seeded(seed: u64) -> Rng { Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1) }

fn document(rng: &mut Rng) -> Core {
    // Some documents are plain, so that they are not placed as a whole every time.
    let plain = rng.chance(40);
    let mut blocks: Vec<Block> = (0..20 + rng.below(60)).map(|_| if plain { let mut b = Block::new(paragraph_kind(rng), RichText::plain("plain words ".repeat(1 + rng.below(30)))); if rng.chance(10) { note(&mut b.text, rng); } b } else { block(rng, false) }).collect();
    if !plain && rng.chance(50) { let (s, at) = (setup(rng), rng.below(blocks.len())); blocks.insert(at, Block::new(BlockKind::Section { setup: Box::new(s), raw: String::new(), source_hf_refs: None }, Default::default())); }
    if rng.chance(20) { for b in &mut blocks { if b.kind.nests() && rng.chance(90) { b.kind = number(rng); } } }
    let page = setup(rng);
    Core::with_page_state(Document { blocks, ..Default::default() }, PageSetup { section_start: Default::default(), ..page })
}

/// The pages placed, and all there were.
fn run(seed: u64, steps: usize) -> (usize, usize) {
    let mut rng = seeded(seed);
    let mut c = document(&mut rng);
    let mut kept = Pages::default();
    let (mut log, mut placed, mut all) = (vec![], 0, 0);
    layout(&mut kept, &c);
    compare(&kept, &c).unwrap_or_else(|e| panic!("seed {seed}, before any edit: {e}"));
    for i in 0..steps {
        // Now and then several edits between two layouts.
        for _ in 0..if rng.chance(15) { 2 + rng.below(4) } else { 1 } { log.push(step(&mut c, &mut rng)); }
        let toc = |p: &Pages| p.headings().map(|(b, page)| (format!("{:?}", (&b.kind, &b.text)), page)).collect::<Vec<_>>();
        let before = toc(&kept);
        let was: Vec<Block> = kept.headings().map(|(b, _)| b.clone()).collect();
        let news = layout_told(&mut kept, &c);
        (placed, all) = (placed + kept.kept.work.1, all + kept.len());
        if let Err(e) = compare(&kept, &c) { panic!("seed {seed}, step {i}: {e}\nlast steps:\n  {}", log.iter().rev().take(6).rev().cloned().collect::<Vec<_>>().join("\n  ")); }
        assert!(news || before == toc(&kept), "seed {seed}, step {i}: headings moved without a word ({} before)", was.len());
    }
    (placed, all)
}

/// `layout`, and whether it says that headings moved.
fn layout_told(pages: &mut Pages, c: &Core) -> bool { layout(pages, c); pages.kept.told }

/// The seeds and steps to run.
fn rounds(seeds: &str, steps: &str) -> (std::ops::Range<u64>, usize) {
    let env = |k: &str, or: &str| std::env::var(k).unwrap_or(or.into());
    let seeds = env("PURE_LAYOUT_SEEDS", seeds);
    let (from, to) = seeds.split_once("..").unwrap_or(("0", &seeds));
    (from.parse().unwrap()..to.parse().unwrap(), env("PURE_LAYOUT_STEPS", steps).parse().unwrap())
}

#[test]
fn layouts_after_random_edits_equal_layouts_from_nothing() {
    let (seeds, steps) = rounds("24", "60");
    let (placed, all) = seeds.map(|seed| run(seed, steps)).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    // Most pages stay, even with every kind of edit there is.
    assert!(placed * 2 < all, "{placed} of {all} pages placed");
}

/// A document that is laid out in parts while it is edited ends up as one laid
/// out at once, and the pages that are said to stay as they are do.
#[test]
fn documents_opened_in_parts_equal_those_laid_out_at_once() {
    let (seeds, _) = rounds("40", "0");
    let (mut parts, mut stayed) = (0, 0);
    for seed in seeds {
        let mut rng = seeded(seed ^ 0x5eed);
        let mut c = document(&mut rng);
        for (tag, xml) in [(pureoffice_core::toc::TAG, "<toc/>"), (pureoffice_core::index::TAG, "<index/>")] {
            if rng.chance(50) { let at = rng.below(4); c.doc.blocks.insert(at, Block::new(BlockKind::Raw { tag: tag.into(), xml: xml.into() }, Default::default())); }
        }
        let (mut kept, mut whole, mut stale) = (Pages::default(), Pages::default(), true);
        loop {
            if std::mem::take(&mut stale) { layout(&mut whole, &c); }
            let upto = super::flow::part(&c.doc.blocks, kept.laid().min(c.doc.blocks.len()), 1 + rng.below(3000));
            layout_to(&mut kept, &c, upto);
            compare_to(&kept, &c, upto).unwrap_or_else(|e| panic!("seed {seed}, {upto} of {} blocks: {e}", c.doc.blocks.len()));
            parts += 1;
            let Some(last) = (0..upto).rev().find(|&top| kept.settled(top)) else { if upto == c.doc.blocks.len() { break } else { continue } };
            for i in 0..kept.with_top(last, c.doc.blocks[last].id).end {
                assert!(kept.pages[i] == whole.pages[i], "seed {seed}: page {i} changes after {upto} of {} blocks\n{:#?}\n{:#?}", c.doc.blocks.len(), kept.pages[i], whole.pages[i]);
                stayed += 1;
            }
            if upto == c.doc.blocks.len() { break }
            if rng.chance(30) { step(&mut c, &mut rng); stale = true; }
        }
        compare(&kept, &c).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
    }
    assert!(stayed > parts, "{stayed} pages in {parts} parts");
}

/// A long document of the ordinary kind: paragraphs, headings, lists.
fn long(n: usize) -> Core {
    let blocks = (0..n).map(|i| {
        let mut b = Block::text(&format!("{i} {}", "第几段的文字 with some words. ".repeat(1 + i % 7)));
        if i % 40 == 0 { b.kind = BlockKind::Heading { level: 1, seq_auto: false }; } else if i % 9 < 3 { b.kind = BlockKind::Ordered { seq: None }; }
        b
    }).collect();
    Core::new(Document { blocks, ..Default::default() })
}

/// Typing measures one paragraph and places a page or two, in a document of
/// any length: the reuse can't be lost without this test noticing.
#[test]
fn typing_in_a_long_document_places_a_few_pages() {
    let mut c = long(3000);
    let mut pages = Pages::default();
    layout(&mut pages, &c);
    let all = pages.len();
    assert!(all > 150, "{all}");
    assert_eq!(pages.kept.work, (3000, all));
    let mut most = (0, 0);
    for k in 0..60 {
        let at = (k * 487) % 3000;
        c.sel = Selection::caret(Pos::new(c.doc.blocks[at].id, 0));
        c.insert_text("x");
        layout(&mut pages, &c);
        let (measured, placed) = pages.kept.work;
        assert_eq!(measured, 1, "typing in {at}");
        most = (most.0.max(placed), most.1 + placed);
    }
    // A new line at a page's end moves the pages after it, up to the next heading that starts one or a shorter page.
    assert!(most.1 < 60 * 6, "{most:?} of {all} pages placed for 60 keys");
    compare(&pages, &c).unwrap();
    // Nothing changed: nothing is done.
    layout(&mut pages, &c);
    assert_eq!(pages.kept.work, (0, 0));
    // Another header leaves the text where it is.
    c.insert_header_footer_text(HeaderFooterSlot::Header, "header");
    layout(&mut pages, &c);
    assert_eq!(pages.kept.work, (0, 0));
    compare(&pages, &c).unwrap();
    // A numbered item more counts on to the end of its list, without placing the rest of the document.
    c.sel = Selection::caret(Pos::new(c.doc.blocks[1].id, 1));
    c.enter();
    layout(&mut pages, &c);
    assert!(pages.kept.work.0 <= 2 && pages.kept.work.1 < all / 4, "{:?}", pages.kept.work);
    compare(&pages, &c).unwrap();
    // Joined again, and a selection over several paragraphs gone: the rest of the document is as it was.
    c.sel = Selection::caret(Pos::new(c.doc.blocks[15].id, 1));
    c.enter();
    c.backspace();
    layout(&mut pages, &c);
    assert_eq!((c.doc.blocks.len(), pages.kept.work.0), (3001, 1));
    c.sel = Selection { anchor: Pos::new(c.doc.blocks[1500].id, 1), head: Pos::new(c.doc.blocks[1504].id, 1) };
    c.delete_selection();
    layout(&mut pages, &c);
    assert_eq!((c.doc.blocks.len(), pages.kept.work.0), (2997, 1));
    compare(&pages, &c).unwrap();
}

/// The same in a book: chapters with bullets, numbers that begin again in each, tables and code.
#[test]
fn typing_in_a_long_book_places_a_few_pages() {
    let cell = |s: &str| { let mut c = TableCell::empty(); c.blocks = vec![Block::text(s)]; c };
    let chapter = |i: usize| {
        let kind = |k, s: &str| Block::new(k, RichText::plain(s));
        let mut out = vec![kind(BlockKind::Heading { level: 2, seq_auto: false }, &format!("第 {i} 章"))];
        out.extend((0..6).map(|k| { let mut b = Block::text(&"正文 with some words. ".repeat(4 + (i + k) % 5)); b.text.push("重点", Marks { bold: true, ..Default::default() }); b }));
        out.extend((0..3).map(|_| kind(BlockKind::Bullet, &"item ".repeat(20))));
        out.extend((0..2).map(|_| kind(BlockKind::Ordered { seq: None }, &"step ".repeat(20))));
        if i.is_multiple_of(3) { out.push(Block::new(BlockKind::Table(Table { col_widths: vec![100.; 3], col_aligns: vec![], header_rows: 1, header_col: false, row_revisions: vec![None; 4], column_revisions: vec![None; 3], column_grid: None, rows: (0..4).map(|_| (0..3).map(|_| cell("cell")).collect()).collect() }), Default::default())); }
        if i.is_multiple_of(5) { out.push(kind(BlockKind::Code { lang: "rust".into(), caption: None, wrap: true }, "fn main() {\n    let total = 0;\n}")); }
        out
    };
    let mut c = Core::new(Document { blocks: (0..300).flat_map(chapter).collect(), ..Default::default() });
    let mut pages = Pages::default();
    layout(&mut pages, &c);
    let (all, n) = (pages.len(), c.doc.blocks.len());
    assert!(all > 150 && pages.kept.work == (n, all), "{all}");
    let units = texts(&c);
    let (mut most, mut kinds) = ((0, 0), std::collections::HashSet::new());
    for k in 0..90 {
        let id = units[(k * 487) % units.len()];
        kinds.insert(if c.is_in_table(id) { "cell" } else { match c.block(id).unwrap().kind { BlockKind::Bullet => "bullet", BlockKind::Ordered { .. } => "number", BlockKind::Code { .. } => "code", BlockKind::Heading { .. } => "heading", _ => "text" } });
        c.sel = Selection::caret(Pos::new(id, 0));
        c.insert_text("x");
        layout(&mut pages, &c);
        assert_eq!(pages.kept.work.0, 1, "typing in {:?}", c.block(id));
        most = (most.0.max(pages.kept.work.1), most.1 + pages.kept.work.1);
    }
    assert_eq!(kinds.len(), 6, "{kinds:?}");
    assert!(most.1 < 90 * 6, "{most:?} of {all} pages placed for 90 keys");
    compare(&pages, &c).unwrap();
}

fn item(seq: Option<u32>, text: &str) -> Block { Block::new(BlockKind::Ordered { seq }, RichText::plain(text)) }

/// The marker of each block that has one, and the room for it.
fn markers(pages: &Pages) -> Vec<(String, f32)> { pages.pages.iter().flat_map(|p| &p.bands).flat_map(|b| &b.placements).filter_map(|p| Some((p.marker.clone()?, p.style.marker))).collect() }

#[test]
fn numbers_begin_again_in_every_list() {
    let shown = |blocks: Vec<Block>| { let mut pages = Pages::default(); layout(&mut pages, &Core::new(Document { blocks, ..Default::default() })); markers(&pages).into_iter().map(|m| m.0).collect::<Vec<_>>().join(" ") };
    // The first of each says that it is 1, or leaves it out.
    for first in [Some(1), None] {
        let chapters = (0..7).flat_map(|i| [Block::new(BlockKind::Heading { level: 1, seq_auto: false }, RichText::plain(format!("{i}"))), item(first, "one"), item(None, "two"), Block::text("end")]);
        assert_eq!(shown(chapters.collect()), ["1. 2."; 7].join(" "));
    }
    assert_eq!(shown(vec![item(Some(12), "a"), item(None, "b"), item(None, "c"), item(Some(3), "d"), item(None, "e")]), "12. 13. 14. 3. 4.");
    // Lists in an item count on their own, and the ones around them go on after them.
    let nested = |text: &str| item(None, text).with_children(vec![item(None, "x").with_children(vec![item(Some(4), "deep"), item(None, "er")]), item(None, "y")]);
    let bullet = Block::new(BlockKind::Bullet, RichText::plain("dot")).with_children(vec![item(None, "in a bullet")]);
    assert_eq!(shown(vec![nested("a"), nested("b"), bullet, item(None, "c")]), "1. a. iv. v. b. 2. a. iv. v. b. • a. 1.");
}

#[test]
fn a_list_keeps_room_for_its_widest_number() {
    let room = |blocks: Vec<Block>| { let mut pages = Pages::default(); layout(&mut pages, &Core::new(Document { blocks, ..Default::default() })); markers(&pages).into_iter().map(|m| m.1).collect::<Vec<_>>() };
    let list = |n: usize| (0..n).map(|i| item(None, &format!("{i}"))).collect::<Vec<_>>();
    assert_eq!(room(list(9)), [18.; 9]);
    assert_eq!(room(list(10)), [27.; 10]);
    assert_eq!(room(list(120)), [36.; 120]);
    // Another list next to a long one is as it was.
    let mut two = list(10);
    two.push(Block::text("between"));
    two.extend(list(3));
    assert_eq!(room(two), [[27.; 10].as_slice(), &[18.; 3]].concat());
    // What is in a list with wide numbers starts where its text does.
    let mut pages = Pages::default();
    let mut blocks = list(10);
    blocks[2].children = vec![item(None, "in"), Block::text("text")];
    layout(&mut pages, &Core::new(Document { blocks, ..Default::default() }));
    let x: Vec<f32> = pages.pages[0].bands.iter().flat_map(|b| &b.placements).skip(2).take(4).map(|p| p.x).collect();
    assert_eq!(x, [0., 27., 27., 0.]);
}

/// Another first number is written into the items after it where they are; only one of more digits moves them.
#[test]
fn other_numbers_leave_a_long_list_in_its_place() {
    let mut c = Core::new(Document { blocks: (0..1500).map(|i| item((i == 0).then_some(1000), &format!("item {i}"))).chain([Block::text("end"), item(None, "another list")]).collect(), ..Default::default() });
    let mut pages = Pages::default();
    layout(&mut pages, &c);
    let all = pages.len();
    assert!(all > 20, "{all}");
    let first = c.doc.blocks[0].id;
    let mut start = |n: u32| { c.set_ordered_number(first, n, false); layout(&mut pages, &c); compare(&pages, &c).unwrap(); (pages.kept.work, markers(&pages)[1499].0.clone()) };
    let (work, last) = start(5000);
    assert!(work.0 == 1 && work.1 < 3 && last == "6499.", "{work:?} {last}");
    let (work, last) = start(9000);
    assert!(work.0 == 1500 && last == "10499.", "{work:?} {last}");
}

/// What Word shows before the numbered paragraphs of a docx, worked out from its parts the way Word
/// does it: the lists of one `abstractNum` share their counts, a `startOverride` begins again where
/// its list is first used, and an item begins the levels below it again.
fn word_numbers(docx: Vec<u8>) -> Vec<String> {
    let docx = pureoffice_opc::Package::read(&docx).unwrap();
    let part = |name: &str| pureoffice_opc::xml::parse(&docx.text(name).unwrap()).unwrap();
    let val = |n: &pureoffice_opc::xml::Node, name: &str| n.find(name).and_then(|n| n.attr("val")).unwrap().to_string();
    let numbering = part("word/numbering.xml");
    let kids = |name: &'static str| numbering.children.iter().filter(move |n| n.name == name);
    let (mut counts, mut used) = (std::collections::HashMap::<String, [Option<u32>; 9]>::new(), std::collections::HashSet::new());
    fn paragraphs<'a>(n: &'a pureoffice_opc::xml::Node, out: &mut Vec<&'a pureoffice_opc::xml::Node>) { for c in &n.children { if c.name == "numPr" { out.push(c); } else { paragraphs(c, out); } } }
    let (body, mut found, mut out) = (part("word/document.xml"), vec![], vec![]);
    paragraphs(&body, &mut found);
    for p in found {
        let (id, level) = (val(p, "numId"), val(p, "ilvl").parse::<usize>().unwrap());
        let num = kids("num").find(|n| n.attr("numId") == Some(&id)).unwrap();
        let list = val(num, "abstractNumId");
        let lvl = kids("abstractNum").find(|n| n.attr("abstractNumId") == Some(&list)).unwrap().children.iter().find(|n| n.name == "lvl" && n.attr("ilvl") == Some(&level.to_string())).unwrap();
        let counts = counts.entry(list).or_default();
        let start = num.children.iter().find(|n| n.name == "lvlOverride" && n.attr("ilvl") == Some(&level.to_string())).map(|n| val(n, "startOverride").parse().unwrap());
        let again = start.filter(|_| used.insert(id));
        counts[level] = again.or(counts[level].map(|n| n + 1)).or(Some(val(lvl, "start").parse().unwrap()));
        counts[level + 1..].fill(None);
        let depth = match val(lvl, "numFmt").as_str() { "decimal" => 0, "lowerLetter" => 1, "lowerRoman" => 2, _ => continue };
        out.push(ordered_marker(counts[level].unwrap(), depth));
    }
    out
}

/// The numbers on the pages, which the PDF prints as well, are the ones Word shows for the saved file, and opening it again keeps them.
#[test]
fn a_docx_has_the_numbers_on_the_pages() {
    // `deep`: containers in list items as well.
    fn list(rng: &mut Rng, depth: usize, deep: bool) -> Vec<Block> {
        (0..1 + rng.below(if depth == 0 { 40 } else { 4 })).map(|_| {
            // Lists in a container are on their own, and those after it begin again.
            if (depth == 0 || deep && depth < 4) && rng.chance(8) {
                let kind = match rng.below(4) {
                    0 => BlockKind::Quote,
                    1 => BlockKind::Callout { emoji: "💡".into(), bg: Some(ColorName("light-yellow".into())), border: None, text_color: None },
                    2 => return Block::new(BlockKind::Grid, RichText::default()).with_children((0..2).map(|_| Block::new(BlockKind::Column { ratio: 0.5 }, RichText::default()).with_children(list(rng, depth + 1, deep))).collect()),
                    _ => {
                        let mut t = pureoffice_core::legacy::table_block(vec![vec!["cell".into(); 2]; 2]);
                        if let BlockKind::Table(t) = &mut t.kind { for c in t.rows.iter_mut().flatten() { if rng.chance(60) { c.blocks = list(rng, depth + 1, deep); } } }
                        return t;
                    }
                };
                return Block::new(kind, RichText::default()).with_children(list(rng, depth + 1, deep));
            }
            let kind = match rng.below(10) { 0 if depth == 0 => BlockKind::Text, 0 | 1 => BlockKind::Bullet, _ => BlockKind::Ordered { seq: rng.chance(15).then(|| 1 + rng.below(120) as u32) } };
            let b = Block::new(kind, RichText::plain("item"));
            if depth < 4 && b.kind.is_list() && rng.chance(25) { b.with_children(list(rng, depth + 1, deep)) } else { b }
        }).collect()
    }
    fn cells(t: &Table, out: &mut Vec<String>) {
        for p in t.rows.iter().flatten().flat_map(cell_paras) {
            out.extend(p.marker);
            if let BlockKind::Table(t) = &p.block.kind { cells(t, out); }
        }
    }
    let shown = |doc: &Document| {
        let (mut pages, core) = (Pages::default(), Core::new(doc.clone()));
        layout(&mut pages, &core);
        let mut out = vec![];
        for p in pages.pages.iter().flat_map(|p| &p.bands).flat_map(|b| &b.placements) {
            out.extend(p.marker.clone());
            if let BlockKind::Table(t) = &core.block(p.id).unwrap().kind && !p.continued { cells(t, &mut out); }
        }
        out.retain(|m| m != "•");
        out
    };
    for (seed, deep) in (0..60).flat_map(|seed| [(seed, false), (seed, true)]) {
        let doc = Document { blocks: list(&mut seeded(seed), 0, deep), ..Default::default() };
        let docx = crate::docx::export(&doc, &Default::default()).bytes;
        assert_eq!(shown(&doc), word_numbers(docx.clone()), "seed {seed}, {deep}");
        // What stands in an item comes back after it, and what is nested further on a level up.
        if deep { continue }
        let back = crate::docx::import(&docx, &Default::default()).unwrap().doc;
        assert_eq!(shown(&doc), shown(&back), "seed {seed}, opened again");
    }
}

/// An undo of an edit in the middle, and edits far apart, place their own pages only.
#[test]
fn edits_far_apart_leave_the_pages_between_them() {
    let mut c = long(3000);
    let mut pages = Pages::default();
    layout(&mut pages, &c);
    let all = pages.len();
    c.checkpoint(EditKind::Other);
    // As long as they were, so nothing else moves.
    for at in [100, 1500, 2900] { let t = &mut c.doc.blocks[at].text; let len = t.len(); *t = RichText::plain("y".repeat(len)); }
    layout(&mut pages, &c);
    assert!(pages.kept.work.0 == 3 && pages.kept.work.1 < all / 2, "{:?} of {all}", pages.kept.work);
    compare(&pages, &c).unwrap();
    c.undo();
    layout(&mut pages, &c);
    assert!(pages.kept.work.0 == 3 && pages.kept.work.1 < all / 2, "{:?} of {all}", pages.kept.work);
    compare(&pages, &c).unwrap();
}

/// Sections of one, two and one column whose breaks move, go, come back and get another paper or margin.
#[test]
fn sections_that_move_or_change_are_placed_again() {
    let paper = |columns: u8| PageSetup { custom_paper_mm: Some((90., 100.)), columns: (columns > 1).then(|| Columns { count: columns, space: 8., widths: vec![], separator: false }), ..Default::default() };
    let mut blocks: Vec<Block> = (0..90).map(|i| Block::text(&format!("{i} {}", "words of a paragraph ".repeat(1 + i % 6)))).collect();
    for (at, columns) in [(60, 2), (30, 1)] { blocks.insert(at, Block::new(BlockKind::Section { setup: Box::new(paper(columns)), raw: String::new(), source_hf_refs: None }, Default::default())); }
    let mut c = Core::with_page_state(Document { blocks, ..Default::default() }, paper(1));
    let mut pages = Pages::default();
    let mut check = |c: &Core, what: &str| { layout(&mut pages, c); compare(&pages, c).unwrap_or_else(|e| panic!("{what}: {e}")); };
    check(&c, "from nothing");
    for (from, to) in [(30, 10), (10, 30), (30, 45), (45, 61), (61, 60), (60, 30)] { let b = c.doc.blocks.remove(from); c.doc.blocks.insert(to, b); check(&c, &format!("{from} to {to}")); }
    // As wide as before.
    let mut of = |c: &mut Core, at: usize, change: &dyn Fn(&mut PageSetup)| { let BlockKind::Section { setup, .. } = &mut c.doc.blocks[at].kind else { panic!("no section at {at}") }; change(setup); check(c, &format!("section at {at}")); };
    for at in [30, 61] {
        of(&mut c, at, &|s| s.margins.bottom += 60.);
        of(&mut c, at, &|s| s.margins.left += 20.);
        of(&mut c, at, &|s| s.section_start = SectionBreak::Continuous);
        of(&mut c, at, &|s| s.columns = None);
    }
    let mut last = c.page_state().setup().clone();
    last.margins.top += 60.;
    assert!(c.set_page_state(last));
    check(&c, "the last section");
    let gone = c.doc.blocks.remove(30);
    check(&c, "a break gone");
    c.doc.blocks.insert(30, gone);
    check(&c, "and back");
}

/// New pages before the first one, which stays, and then another change on the
/// pages of the heading it begins: what is on the new ones isn't placed again.
#[test]
fn a_paragraph_moved_over_a_heading_of_several_pages_is_placed_once() {
    let mut blocks = vec![Block::new(BlockKind::Heading { level: 1, seq_auto: false }, RichText::plain("long heading ".repeat(600))), Block::text("moved")];
    blocks.extend((0..60).map(|i| Block::text(&format!("{i}"))));
    let mut c = Core::new(Document { blocks, ..Default::default() });
    let mut pages = Pages::default();
    layout(&mut pages, &c);
    assert!(pages.headings().count() == 1 && pages.len() > 4, "{}", pages.len());
    for (from, to) in [(1, 0), (0, 1), (1, 0), (40, 1), (1, 30)] {
        let b = c.doc.blocks.remove(from);
        c.doc.blocks.insert(to, b);
        layout(&mut pages, &c);
        compare(&pages, &c).unwrap_or_else(|e| panic!("{from} to {to}: {e}"));
    }
}

/// The line breaks of a table's other cells hold when one changes.
#[test]
fn a_changed_block_measures_only_the_text_that_changed() {
    let table = pureoffice_core::legacy::table_block((0..30).map(|r| (0..4).map(|c| format!("cell {r} {c}")).collect()).collect());
    let id = table.id;
    let mut c = Core::new(Document { blocks: vec![Block::text("a"), table], ..Default::default() });
    let (mut pages, mut ran) = (Pages::default(), 0);
    let mut layout = |c: &Core, shaping: Shaping| {
        ran = 0;
        let news = pages.look(&c.doc, usize::MAX, c.page_state().shared(), shaping, None, &|_, _, _| {});
        pages.place(news, &mut |b, s, w| { ran += 1; para_lines(&b.text.text, s, w) });
        ran
    };
    assert_eq!(layout(&c, SHAPING), 121);
    c.caret_in_cell(id, 3, 1);
    c.insert_text("more ");
    assert_eq!(layout(&c, SHAPING), 1);
    c.update_paragraph_format(&[c.doc.blocks[0].id], |p| p.align = Align::Center);
    assert_eq!(layout(&c, SHAPING), 0, "the same text at the same width");
    c.table_set_width(id, 0, 300.);
    assert_eq!(layout(&c, SHAPING), 120);
    assert_eq!(layout(&c, ("other", "mono", 700., false)), 121, "another font");
}
