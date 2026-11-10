//! task-30 脚注/尾注: `InlineKind::Note` runs — marker numbering in document
//! order (the paint mirrors it, like `equations::eq_numbers`), the page rail
//! below the content, and the caret probes double-click edit uses.

use crate::editor::core::Pos;
use crate::model::{Block, BlockId, Document, InlineKind, RichText};

/// Notes inside `rt`: (byte offset of the U+FFFC, end?, body text).
pub fn note_spans(rt: &RichText) -> Vec<(usize, bool, String)> {
    let mut out = vec![];
    for (r, m) in rt.spans() {
        let Some(obj) = m.inline.as_ref() else { continue };
        if let InlineKind::Note(n) = &obj.kind {
            for (i, _) in rt.text[r.clone()].char_indices() {
                out.push((r.start + i, n.end, n.body.text.clone()));
            }
        }
    }
    out
}

/// First footnote number (footnote refs only, endnotes stay document-order
/// markers with a roman label) per block — paint numbers markers and the
/// rail rows from the same walk `eq_numbers` uses.
pub fn note_numbers(doc: &Document) -> rustc_hash::FxHashMap<BlockId, u32> {
    fn walk(blocks: &[Block], map: &mut rustc_hash::FxHashMap<BlockId, u32>, n: &mut u32) {
        for b in blocks {
            let foot = note_spans(&b.text).into_iter().filter(|(_, end, _)| !*end).count() as u32;
            if foot > 0 {
                map.insert(b.id, *n);
                *n += foot;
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
    walk(&doc.blocks, &mut map, &mut 1);
    map
}

/// The marker's label: footnotes number from 1, endnotes use a dagger (their
/// real numbering is document-order too, but Word shows them lower-roman —
/// kept simple here).
pub fn label(end: bool, foot_no: u32) -> String {
    if end { "†".into() } else { foot_no.to_string() }
}

/// The note at/around `pos` for double-click editing — same lenient range as
/// `eq_source_at` (a click on the byte after the U+FFFC still counts).
pub fn note_at(core: &crate::editor::core::Core, pos: Pos) -> Option<(Pos, crate::model::NoteBody)> {
    let t = core.text_of(pos.block)?;
    for (ix, _, _) in note_spans(t) {
        if pos.offset >= ix && pos.offset <= ix + crate::editor::core::EQUATION.len() {
            return core.note_at(Pos::new(pos.block, ix)).map(|n| (Pos::new(pos.block, ix), n));
        }
    }
    None
}
