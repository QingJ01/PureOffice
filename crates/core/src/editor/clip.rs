//! 复制和粘贴: the selection as a document of its own ([`Core::copied`]), and
//! such a document put in at the caret ([`Core::paste_doc`]). The 批注 and
//! 样式 its text uses go along. What other programs read is in `crate::clip`.

use super::core::*;
use crate::model::*;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

/// `blocks` as they read once every 修订 in them is accepted, with none left.
/// Text that is deleted throughout stays: there would be nothing to copy.
pub(super) fn settled(blocks: &[Block]) -> Vec<Block> {
    let out = settle(blocks, false);
    let blank = |list: &[Block]| {
        let mut blank = true;
        Document { blocks: list.to_vec(), ..Default::default() }.for_each_block(|b| blank &= b.text.is_empty() && (b.kind.has_text() || b.kind.is_container() || matches!(b.kind, BlockKind::Table(_))));
        blank
    };
    if blank(&out) && !blank(blocks) { settle(blocks, true) } else { out }
}

fn settle(blocks: &[Block], keep: bool) -> Vec<Block> {
    let plain = |b: &Block| matches!(b.kind, BlockKind::Text) && b.children.is_empty();
    let mut out: Vec<Block> = vec![];
    // The end of the paragraph before is deleted: this one goes on in it.
    let mut joins = false;
    for b in blocks {
        if !keep && b.move_revision.as_ref().is_some_and(|m| m.source) { continue }
        let mut b = b.clone();
        if b.text.runs.iter().any(|r| r.marks.tracked.is_some() || r.marks.format_revision.is_some()) {
            let mut text = RichText::default();
            for (r, m) in b.text.spans() {
                if !keep && m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Del) { continue }
                text.push(&b.text.text[r], Marks { tracked: None, format_revision: None, ..m.clone() });
            }
            b.text = text;
        }
        let ends = b.paragraph_mark.as_ref().is_some_and(|t| t.kind == TrackKind::Del) && !keep;
        if b.paragraph_mark.is_some() || b.paragraph_format_revision.is_some() || b.section_revision.is_some() || b.move_revision.is_some() {
            (b.paragraph_mark, b.paragraph_format_revision, b.section_revision, b.move_revision) = (None, None, None, None);
        }
        if !b.children.is_empty() { b.children = settle(&b.children, keep); }
        if let BlockKind::Table(t) = &mut b.kind {
            let gone = |on: Vec<bool>| if keep || on.iter().all(|x| *x) { vec![] } else { on.iter().enumerate().rev().filter(|(_, x)| **x).map(|(i, _)| i).collect() };
            let rows: Vec<usize> = gone(t.row_revisions.iter().map(|r| r.as_ref().is_some_and(|r| r.kind == TrackKind::Del)).collect());
            let cols: Vec<usize> = gone(t.column_revisions.iter().map(|c| c.as_ref().is_some_and(|c| c.deleted)).collect());
            (t.row_revisions, t.column_revisions, t.column_grid) = (vec![None; t.rows.len()], vec![None; t.ncols()], None);
            for r in rows { t.delete_rows(r..r + 1); }
            for c in cols { t.delete_cols(c..c + 1); }
            for cell in t.rows.iter_mut().flatten().filter(|c| !c.is_covered()) {
                cell.blocks = settle(&cell.blocks, keep);
                if cell.blocks.is_empty() { cell.blocks.push(Block::text("")); }
            }
            t.repair();
        }
        match out.last_mut() {
            Some(last) if joins && plain(last) && plain(&b) => last.text.append(&b.text),
            _ => out.push(b),
        }
        joins = ends;
    }
    out
}

/// The selection as positions in `Core::units`.
struct Part {
    at: HashMap<BlockId, usize>,
    start: (usize, usize),
    end: (usize, usize),
    /// The last block is selected to its end.
    whole: bool,
}

impl Part {
    /// The first and last unit in `b`; None if there are none on screen.
    fn span(&self, b: &Block) -> Option<(usize, usize)> {
        let us = units_of(b);
        Some((*self.at.get(&us.first()?.id)?, *self.at.get(&us.last()?.id)?))
    }

    /// Both ends are in `b`.
    fn within(&self, b: &Block) -> bool { self.span(b).is_some_and(|(a, z)| a <= self.start.0 && self.end.0 <= z) }

    /// Everything in `b` is selected.
    fn covers(&self, b: &Block) -> bool {
        self.span(b).is_some_and(|(a, z)| (self.start.0 < a || self.start == (a, 0)) && (z < self.end.0 || z == self.end.0 && self.whole))
    }

    /// The selected part of `list`: a list, a quote, a table that the
    /// selection goes into or out of comes along, with only that in it.
    fn of(&self, list: &[Block]) -> Vec<Block> {
        let mut out = vec![];
        // The folded heading hiding what follows is in.
        let mut hidden: Option<(u8, bool)> = None;
        for b in list {
            if let Some((level, with)) = hidden {
                match b.kind {
                    BlockKind::Heading { level: l, .. } if l <= level => hidden = None,
                    _ => { if with { out.push(b.clone()); } continue }
                }
            }
            match &b.kind {
                BlockKind::Table(t) => {
                    let mut rows: Vec<Vec<TableCell>> = t.rows.clone();
                    let mut hit = vec![];
                    for (r, row) in rows.iter_mut().enumerate() {
                        for cell in row.iter_mut().filter(|c| !c.is_covered()) {
                            cell.blocks = self.of(&cell.blocks);
                            if cell.blocks.is_empty() { cell.blocks.push(Block::text("")); } else { hit.push(r); }
                        }
                    }
                    let (Some(&first), Some(&last)) = (hit.first(), hit.last()) else { continue };
                    // All of it in one cell: that cell's text, without the table.
                    let one = t.rows.iter().flatten().find(|c| c.blocks.iter().any(|b| self.span(b).is_some_and(|(a, z)| a <= self.start.0 && self.start.0 <= z)));
                    if hit.len() == 1 && self.within(b) && let Some(cell) = one { out.append(&mut self.of(&cell.blocks)); continue }
                    let mut part = Table { rows, ..t.clone() };
                    part.header_rows = if first == 0 { t.header_rows } else { 0 };
                    part.rows.truncate(last + 1);
                    part.rows.drain(..first);
                    part.row_revisions = t.row_revisions.get(first..=last).map_or_else(Vec::new, <[_]>::to_vec);
                    let mut b = b.clone();
                    b.kind = BlockKind::Table(part);
                    out.push(b);
                }
                k if k.is_container() => {
                    let mut kids = self.of(&b.children);
                    if kids.is_empty() { continue }
                    // Within one quote or column it is only its paragraphs.
                    if matches!(k, BlockKind::Grid) && kids.len() == 1 { out.append(&mut kids.remove(0).into_data().children); continue }
                    if matches!(k, BlockKind::Quote | BlockKind::Callout { .. }) && self.within(b) && !self.covers(b) { out.append(&mut kids); continue }
                    let width = |list: &[Block]| list.iter().map(|c| if let BlockKind::Column { ratio } = c.kind { ratio } else { 0. }).sum::<f32>();
                    let (all, left) = (width(&b.children), width(&kids));
                    if left < all && left > 0. { for c in &mut kids { if let BlockKind::Column { ratio } = &mut c.kind { *ratio *= all / left; } } }
                    let mut b = b.clone();
                    b.children = kids;
                    out.push(b);
                }
                k => {
                    let text = k.has_text();
                    let at = self.at.get(&b.id).copied().filter(|i| (self.start.0..=self.end.0).contains(i));
                    if let BlockKind::Heading { level, .. } = k && b.folded { hidden = Some((*level, at.is_some_and(|i| i < self.end.0 || self.whole))); }
                    let Some(at) = at else { if !b.folded { out.append(&mut self.of(&b.children)); } continue };
                    let mut c = b.clone();
                    if !b.folded { c.children = self.of(&b.children); } else if at == self.end.0 && !self.whole { c.children = vec![]; }
                    if text {
                        let len = b.text.len();
                        let (from, to) = (if at == self.start.0 { self.start.1.min(len) } else { 0 }, if at == self.end.0 { self.end.1.min(len) } else { len });
                        // Only the paragraph's end, or only where it begins: a line break, none of its format.
                        if from >= to && len > 0 && c.children.is_empty() { c = Block::text(""); } else if to - from < len { c.text = b.text.slice(from..to); }
                    }
                    out.push(c);
                }
            }
        }
        out
    }
}

/// These are in the document itself, not in a cell, a list or a quote.
pub(super) const NOT_HERE: &str = "当前位置不支持粘贴分页符、分节符、文本框和图表";

impl Core {
    /// The selection as a document: blocks, cells or text, as it reads with
    /// every 修订 accepted. None if nothing is selected.
    pub fn copied(&self) -> Option<Document> {
        let blocks = if self.cell_sel.is_some() { self.selected_cells_content() } else if self.block_sel.is_some() { self.selected_blocks_content() } else { self.copied_text() };
        let blocks = settled(&blocks);
        if blocks.is_empty() { return None }
        let mut used = HashSet::default();
        each_text(&blocks, &mut |t| used.extend(t.runs.iter().filter_map(|r| r.marks.comment.clone())));
        let comments = self.doc.comments.iter().filter(|c| used.contains(&c.id)).cloned().collect();
        Some(Document { blocks, comments, styles: self.doc.styles.clone(), ..Default::default() })
    }

    fn copied_text(&self) -> Vec<Block> {
        if self.sel.is_collapsed() { return vec![] }
        let us = self.units();
        let (s, e) = self.ordered_in(&us);
        if s.block == e.block {
            let Some(text) = self.text_of(s.block) else { return vec![] };
            // A paragraph from end to end brings its format.
            if let Some(b) = self.block(s.block).filter(|_| s.offset == 0 && e.offset == text.len()) {
                let mut b = b.clone();
                (b.children, b.folded) = (vec![], false);
                return vec![b];
            }
            return vec![Block::new(BlockKind::Text, text.slice(s.offset..e.offset))];
        }
        let at = unit_positions(&us);
        let (Some(&si), Some(&ei)) = (at.get(&s.block), at.get(&e.block)) else { return vec![] };
        let mut out = Part { at, start: (si, s.offset), end: (ei, e.offset), whole: e.offset >= self.len_of(e.block) }.of(&self.doc.blocks);
        if s.block == TITLE { out.insert(0, Block::new(BlockKind::Text, self.doc.title.slice(s.offset..self.doc.title.len()))); }
        out
    }

    /// `c1`, `c2`, … — never reuse an id a deleted comment had.
    pub fn next_comment_id(&self) -> String {
        format!("c{}", self.doc.comments.iter().filter_map(|c| c.id.strip_prefix('c')?.parse::<u64>().ok()).max().unwrap_or(0) + 1)
    }

    /// A paste of what [`Core::copied`] gave, here or in another document. One
    /// paragraph joins the text at the caret; into an empty one it brings its
    /// format. `same`: from this document, so what points into its file holds.
    pub fn paste_doc(&mut self, d: Document, same: bool) {
        self.track_error = None;
        let mut blocks: Vec<Block> = settled(&d.blocks).iter().map(Block::fresh_ids).collect();
        if blocks.is_empty() { return }
        let tracking = self.doc.tracking.enabled;
        // Cells over cells can't be recorded; anything else goes to the caret, in the first of them.
        if tracking && self.cell_sel.is_some() {
            if matches!(blocks.as_slice(), [b] if matches!(b.kind, BlockKind::Table(_))) { return self.reject_track_edit(TrackEditError::PasteCells) }
            self.cell_sel = None;
        }
        // A 批注 whose text is gone (cut) is back on it; one still in place is copied.
        let first: u64 = self.next_comment_id()[1..].parse().unwrap_or(1);
        let mut comments = vec![];
        let mut ids: HashMap<String, String> = HashMap::default();
        for c in &d.comments {
            let back = self.doc.comments.contains(c) && comment_anchor(&self.doc.blocks, &c.id).is_none();
            let id = if back { c.id.clone() } else { format!("c{}", first + comments.len() as u64) };
            if !back { comments.push(Comment { id: id.clone(), ..c.clone() }); }
            ids.insert(c.id.clone(), id);
        }
        // A 书签 is in one place.
        let marked: HashSet<String> = self.bookmarks().into_iter().map(|(n, ..)| n).collect();
        each_text_mut(&mut blocks, &mut |t| {
            let len = t.len();
            t.update_marks(0..len, |m| {
                m.comment = m.comment.take().and_then(|c| ids.get(&c).cloned());
                if let Some(names) = m.ext.as_ref().and_then(|e| e.bookmark.clone()) { m.ext_mut(|e| e.bookmark = super::fields::without_bookmarks(&names, &marked)); }
            });
        });
        let styles = self.adopt_styles(&mut blocks, &d.styles);
        if !same { for b in &mut blocks { if let BlockKind::Section { raw, source_hf_refs, .. } = &mut b.kind { raw.clear(); *source_hf_refs = None; } } }
        super::fields::number_pasted(&mut blocks, &self.doc);
        let generation = self.generation;
        let one = blocks.len() == 1 && blocks[0].kind.has_text() && blocks[0].children.is_empty();
        let inline = one && !(tracking && self.block_sel.is_some()) && (!(self.at_blank_paragraph() || self.over_paragraphs()) || !has_format(&blocks[0]));
        if inline { self.insert_rich(&blocks[0].text); } else if tracking { self.put_tracked(blocks); } else { self.put_doc(blocks); }
        if self.track_error.is_some() || self.generation == generation { return }
        // As far as their text did go in (a title or code takes none).
        comments.retain(|c| comment_anchor(&self.doc.blocks, &c.id).is_some());
        self.doc.comments.append(&mut comments);
        if !inline { self.doc.styles.extend(styles); }
    }

    /// The caret is in an empty paragraph of text, or all of the text of one is selected.
    fn at_blank_paragraph(&self) -> bool {
        let (s, e) = self.ordered();
        self.block_sel.is_none() && s.block == e.block && s.offset == 0
            && self.block(s.block).is_some_and(|b| matches!(b.kind, BlockKind::Text) && b.children.is_empty() && b.text.len() == e.offset)
    }

    /// Several paragraphs are selected, from end to end.
    fn over_paragraphs(&self) -> bool {
        let (s, e) = self.ordered();
        self.block_sel.is_none() && self.cell_sel.is_none() && s.block != TITLE && s.block != e.block && s.offset == 0 && e.offset == self.len_of(e.block)
    }

    /// Blocks at the caret, going on below what is no text (a table, a picture).
    fn put_doc(&mut self, mut blocks: Vec<Block>) {
        if self.guard_pending_moves() { return }
        self.leave_block_sel();
        let head = self.sel.head.block;
        if head != TITLE && !self.is_code(head) && self.path(head).is_some_and(|p| p.len() != 1) {
            let n = blocks.len();
            blocks.retain(|b| !matches!(b.kind, BlockKind::Section { .. } | BlockKind::PageBreak | BlockKind::TextBox(_) | BlockKind::Chart(_)));
            if blocks.len() < n { self.notice = Some(NOT_HERE); }
            if blocks.is_empty() { return }
        }
        let last = blocks.last().filter(|b| !b.kind.has_text() && !b.kind.is_container()).map(|b| b.id);
        let over = self.over_paragraphs();
        self.put_blocks(blocks, true, over);
        // A table that filled the cells of another isn't in the document itself.
        if let Some(last) = last && let Some(next) = self.text_after(last) { self.sel = Selection::caret(Pos::new(next, 0)); }
    }

    /// What is pasted goes after the selected blocks (a picture).
    pub(super) fn leave_block_sel(&mut self) {
        if self.block_sel.is_some() && let Some(last) = self.block_sel_ids().last().copied() { self.caret_to_end_of(last); }
        self.block_sel = None;
    }

    /// The paragraph right after `id`, a new one if something else is there.
    fn text_after(&mut self, id: BlockId) -> Option<BlockId> {
        let path = self.path(id)?;
        let (list, i) = container_mut(&mut self.doc.blocks, &path)?;
        if let Some(b) = list.get(i + 1).filter(|b| b.kind.has_text()) { return Some(b.id) }
        let b = Block::text("");
        let next = b.id;
        list.insert(i + 1, b);
        Some(next)
    }

    /// Plain text as if typed: every line is a paragraph like the caret's.
    pub fn paste_lines(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        let (at, _) = self.ordered();
        let like = self.block(at.block).filter(|b| b.kind.has_text() && !self.is_code(b.id)).cloned();
        let Some(like) = like.filter(|_| s.contains('\n') && self.block_sel.is_none()) else { return self.paste_text(&s) };
        let mut marks = self.pending_marks.clone().or_else(|| self.empty_para_marks(at.block)).unwrap_or_else(|| like.text.marks_at(at.offset));
        (marks.tracked, marks.format_revision, marks.inline) = (None, None, None);
        if marks.field().is_some() { marks.clear_field(); }
        let heading = matches!(like.kind, BlockKind::Heading { .. });
        let blocks = s.split('\n').enumerate().map(|(i, line)| {
            let mut text = RichText::default();
            if i == 0 { text.push(line, marks.clone()); return Block::new(BlockKind::Text, text) }
            // What Enter gives after a heading is text.
            if heading { return Block::text(line) }
            text.push(line, Marks { comment: None, link: None, ..marks.clone() });
            text.update_marks(0..line.len(), |m| if m.ext.is_some() { m.ext_mut(|e| (e.bookmark, e.index) = (None, None)); });
            let mut b = Block::new(like.kind.clone().reset_for_split(), text);
            (b.align, b.bg, b.para, b.ext) = (like.align, like.bg.clone(), like.para, like.ext.as_ref().and_then(|e| e.for_split()));
            b
        }).collect();
        if self.guard_pending_moves() { return }
        if self.doc.tracking.enabled { return self.put_tracked(blocks) }
        self.cell_sel = None;
        self.put_blocks(blocks, true, false);
    }
}

/// More to `b` than its text: it is a heading, a list item, centred…
pub(super) fn has_format(b: &Block) -> bool {
    !matches!(b.kind, BlockKind::Text) || b.align != Align::Left || b.bg.is_some() || !b.para.is_default() || b.ext.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docxml::{parse, serialize};

    #[test]
    fn a_quote_under_a_folded_heading_takes_the_caret() {
        let mut c = doc("<p>a</p>");
        select(&mut c, (1, 1), (1, 1));
        c.paste_doc(parse("<h2 folded=\"true\">h</h2><p>b</p><blockquote><p>c</p><p>end</p></blockquote>").unwrap(), false);
        assert_eq!((c.text_of(c.sel.head.block).unwrap().text.as_str(), c.sel.head.offset), ("end", 3));
    }

    #[test]
    fn over_whole_paragraphs_nothing_of_them_stays() {
        let mut from = doc("<h2>new</h2><p>text</p>");
        select(&mut from, (1, 0), (2, 4));
        let both = from.copied().unwrap();
        select(&mut from, (1, 0), (1, 3));
        let one = from.copied().unwrap();
        for (d, want) in [(both, "<h2>new</h2><p>text</p>"), (one, "<h2>new</h2>")] {
            let mut c = doc("<h1 align=\"center\">old</h1><p>more</p><ul><li>item</li></ul>");
            let before = body(&c);
            select(&mut c, (1, 0), (3, 4));
            c.paste_doc(d, false);
            assert_eq!(body(&c), want);
            c.undo();
            assert_eq!(body(&c), before);
        }
        // Lines of text are like the paragraph they replace.
        let mut c = doc("<h1>old</h1><p>more</p>");
        select(&mut c, (1, 0), (2, 4));
        c.paste_lines("a\nb");
        assert_eq!(body(&c), "<h1>a</h1><p>b</p>");
    }

    fn doc(x: &str) -> Core { Core::new(parse(x).unwrap()) }

    fn body(c: &Core) -> String { blocks(&c.doc.blocks) }

    fn blocks(b: &[Block]) -> String {
        serialize(&Document { blocks: b.to_vec(), ..Default::default() }).split_once("</title>").map(|(_, b)| b.lines().map(str::trim_start).collect()).unwrap_or_default()
    }

    /// The nth unit, the title being 0.
    fn unit(c: &Core, i: usize) -> BlockId { c.units()[i].id }

    fn select(c: &mut Core, from: (usize, usize), to: (usize, usize)) {
        c.sel = Selection { anchor: Pos::new(unit(c, from.0), from.1), head: Pos::new(unit(c, to.0), to.1) };
        c.cell_sel = None;
        c.block_sel = None;
    }

    fn copy(c: &Core) -> Document { parse(&serialize(&c.copied().unwrap())).unwrap() }

    #[test]
    fn what_a_selection_copies() {
        let mut c = doc("<title>t</title><p align=\"center\">a<b>bc</b></p><ul><li>one<ul><li>two</li></ul></li></ul>\
            <blockquote><p>q</p><p>r</p></blockquote><table><tr><td><p>x</p></td><td><p>y</p></td></tr><tr><td><p>z</p></td><td><p>w</p></td></tr></table><p>end</p>");
        // Part of a paragraph is text, all of it has its format, and without the list below it.
        select(&mut c, (1, 1), (1, 3));
        assert_eq!(blocks(&copy(&c).blocks), "<p><b>bc</b></p>");
        select(&mut c, (1, 0), (1, 3));
        assert_eq!(blocks(&copy(&c).blocks), "<p align=\"center\">a<b>bc</b></p>");
        select(&mut c, (2, 0), (2, 3));
        assert_eq!(blocks(&copy(&c).blocks), "<ul><li>one</li></ul>");
        select(&mut c, (1, 1), (3, 2));
        assert_eq!(blocks(&copy(&c).blocks), "<p align=\"center\"><b>bc</b></p><ul><li>one<ul><li>tw</li></ul></li></ul>");
        // Part of a quote is its text; into or out of one it is a quote.
        select(&mut c, (4, 0), (5, 0));
        assert_eq!(blocks(&copy(&c).blocks), "<p>q</p><p></p>");
        select(&mut c, (4, 0), (5, 1));
        assert_eq!(blocks(&copy(&c).blocks), "<blockquote><p>q</p><p>r</p></blockquote>");
        select(&mut c, (3, 3), (4, 1));
        assert_eq!(blocks(&copy(&c).blocks), "<p></p><blockquote><p>q</p></blockquote>");
        // The rows a selection reaches into, and tables in the middle of one.
        select(&mut c, (8, 0), (10, 2));
        let x = blocks(&copy(&c).blocks);
        assert!(x.contains("<p>z</p>") && x.contains("<p>w</p>") && !x.contains("<p>x</p>") && x.matches("<tr>").count() == 1 && x.ends_with("<p>en</p>"), "{x}");
        select(&mut c, (5, 0), (10, 3));
        let x = blocks(&copy(&c).blocks);
        assert!(x.starts_with("<blockquote><p>r</p></blockquote><table") && x.contains("<p>x</p>") && x.contains("<p>w</p>"), "{x}");
        select(&mut c, (6, 0), (6, 1));
        assert_eq!(blocks(&copy(&c).blocks), "<p>x</p>");
        // From the title on.
        select(&mut c, (0, 0), (1, 1));
        assert_eq!(blocks(&copy(&c).blocks), "<p>t</p><p align=\"center\">a</p>");
        select(&mut c, (1, 1), (1, 1));
        assert!(c.copied().is_none());
    }

    #[test]
    fn copies_read_as_if_revisions_were_accepted() {
        let mut c = doc("<title>t</title><p>one two</p><p>three</p>");
        c.doc.tracking.enabled = true;
        select(&mut c, (1, 0), (1, 4));
        c.delete_selection();
        c.insert_text("a ");
        let id = unit(&c, 1);
        let len = c.len_of(id);
        assert_eq!(c.text_of(id).unwrap().text, "one a two");
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, len) };
        let d = copy(&c);
        assert_eq!(blocks(&d.blocks), "<p>a two</p>");
        // Only deleted text: it is what there is to copy.
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 4) };
        assert_eq!(blocks(&copy(&c).blocks), "<p>one </p>");
        // Pasted, it is an insertion, more than a paragraph as well.
        let end = unit(&c, 2);
        c.sel = Selection::caret(Pos::new(end, 5));
        c.paste_doc(parse("<title></title><p>x<b>y</b></p>").unwrap(), false);
        let t = c.text_of(end).unwrap();
        assert_eq!(t.text, "threexy");
        assert!(t.runs[1..].iter().all(|r| r.marks.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Ins)) && t.runs[2].marks.bold);
        c.paste_doc(d.clone(), false);
        assert_eq!(c.take_track_error(), None);
        c.paste_doc(Document { blocks: vec![Block::text("a"), Block::text("b")], ..Default::default() }, false);
        assert_eq!(c.take_track_error(), None);
        let last = c.doc.blocks.len() - 1;
        assert_eq!((c.doc.blocks[last - 1].text.text.as_str(), c.doc.blocks[last].text.text.as_str()), ("threexya twoa", "b"));
        assert!(c.doc.blocks[last - 1].paragraph_mark.is_some() && c.doc.blocks[last].paragraph_mark.is_none());
    }

    #[test]
    fn pasting_keeps_formats_where_they_belong() {
        let paste = |target: &str, at: (usize, usize), x: &str| {
            let mut c = doc(target);
            let before = body(&c);
            select(&mut c, at, at);
            c.paste_doc(parse(&format!("<title></title>{x}")).unwrap(), false);
            let after = body(&c);
            assert_eq!(after, body(&doc(&serialize(&c.doc))));
            assert!(c.undo());
            assert_eq!(body(&c), before);
            after
        };
        let two = "<title>t</title><p>ab</p><p></p>";
        assert_eq!(paste(two, (1, 1), "<h1>x<b>y</b></h1>"), "<p>ax<b>y</b>b</p><p></p>");
        assert_eq!(paste(two, (2, 0), "<h1>x<b>y</b></h1>"), "<p>ab</p><h1>x<b>y</b></h1>");
        assert_eq!(paste(two, (2, 0), "<p align=\"center\">x</p>"), "<p>ab</p><p align=\"center\">x</p>");
        assert_eq!(paste(two, (2, 0), "<p align=\"center\">x</p><p>y</p>"), "<p>ab</p><p align=\"center\">x</p><p>y</p>");
        assert_eq!(paste(two, (1, 1), "<p>x</p><p align=\"right\">y</p>"), "<p>ax</p><p align=\"right\">yb</p><p></p>");
        // After a table goes on what was after the caret, or a new paragraph.
        let table = "<table><tr><td><p>1</p></td></tr></table>";
        let x = paste(two, (1, 1), table);
        assert!(x.starts_with("<p>a</p><table") && x.ends_with("</table><p>b</p><p></p>"), "{x}");
        let x = paste(two, (2, 0), table);
        assert!(x.starts_with("<p>ab</p><table") && x.ends_with("</table><p></p>"), "{x}");
        assert_eq!(paste("<title>t</title><h1>ab</h1>", (1, 1), "<p>x</p><p>y</p>"), "<h1>ax</h1><p>yb</p>");
    }

    #[test]
    fn the_caret_after_a_paste_takes_text() {
        for x in ["<table><tr><td><p>1</p></td></tr></table>", "<hr/>", "<p>a</p><hr/>", "<h2>b</h2>", "<ul><li>c</li></ul>"] {
            for target in ["<p>ab</p>", "<p></p>", "<ul><li>ab</li></ul>", "<blockquote><p>ab</p></blockquote>"] {
                let mut c = doc(&format!("<title>t</title>{target}"));
                select(&mut c, (1, 0), (1, 0));
                c.paste_doc(parse(&format!("<title></title>{x}")).unwrap(), false);
                assert!(c.text_of(c.sel.head.block).is_some() && !c.is_in_table(c.sel.head.block), "{x} in {target}: {}", body(&c));
                c.insert_text("!");
                assert!(body(&c).contains('!'));
            }
        }
    }

    #[test]
    fn notes_bookmarks_and_styles_come_along() {
        let mut c = doc("<title>t</title><p>one two</p><p></p>");
        let id = unit(&c, 1);
        c.doc.comments.push(Comment { id: "c1".into(), author: "a".into(), text: "note".into(), ..Default::default() });
        c.block_mut(id).unwrap().text.update_marks(0..3, |m| { m.comment = Some("c1".into()); m.ext_mut(|e| e.bookmark = Some("here".into())); });
        select(&mut c, (1, 0), (1, 3));
        let d = copy(&c);
        assert_eq!(d.comments.len(), 1);
        // A copy has a note of its own; the bookmark stays where it is.
        select(&mut c, (2, 0), (2, 0));
        c.paste_doc(d.clone(), true);
        assert_eq!(c.doc.comments.iter().map(|c| (c.id.as_str(), c.text.as_str())).collect::<Vec<_>>(), [("c1", "note"), ("c2", "note")]);
        let marks = c.doc.blocks[1].text.runs[0].marks.clone();
        assert_eq!((marks.comment.as_deref(), marks.ext.and_then(|e| e.bookmark)), (Some("c2"), None));
        // Cut and put back, it is the same one.
        select(&mut c, (1, 0), (1, 3));
        c.delete_selection();
        c.paste_doc(d.clone(), true);
        assert_eq!(c.doc.comments.len(), 2);
        assert_eq!(c.doc.blocks[0].text.runs[0].marks.comment.as_deref(), Some("c1"));
        assert_eq!(c.doc.blocks[0].text.runs[0].marks.ext.as_ref().and_then(|e| e.bookmark.as_deref()), Some("here"));
        // Into code there is no text for a note to be on.
        let mut c = doc("<title>t</title><pre><code>x</code></pre>");
        select(&mut c, (1, 1), (1, 1));
        c.paste_doc(d, false);
        assert!(c.doc.comments.is_empty());
        assert_eq!(c.doc.blocks[0].text.text, "xone");
    }

    #[test]
    fn a_style_by_the_same_name_is_the_one_here() {
        let def = |id: &str, name: &str, size| StyleDef { id: id.into(), name: name.into(), size: Some(size), ..Default::default() };
        let mut from = doc("<title>t</title><p>a</p><p>b</p>");
        from.doc.styles = vec![def("s1", "强调段", 20.), def("s2", "小字", 9.)];
        for (i, style) in ["s1", "s2"].into_iter().enumerate() {
            let b = &mut from.doc.blocks[i];
            b.ext_mut(|e| e.style = Some(style.into()));
            b.text.update_marks(0..1, |m| m.size = Some(if style == "s1" { 20. } else { 9. }));
        }
        select(&mut from, (1, 0), (2, 1));
        let d = copy(&from);
        let mut c = doc("<title>t</title><p></p>");
        c.doc.styles = vec![def("x", "强调段", 30.), def("s2", "别的", 11.)];
        select(&mut c, (1, 0), (1, 0));
        c.paste_doc(d, false);
        let got: Vec<_> = c.doc.blocks.iter().map(|b| (b.ext.as_ref().and_then(|e| e.style.clone()).unwrap(), b.text.runs[0].marks.size)).collect();
        assert_eq!(got, [("x".to_string(), Some(30.)), ("s21".to_string(), Some(9.))]);
        assert_eq!(c.doc.styles.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["强调段", "别的", "小字"]);
    }

    #[test]
    fn plain_lines_are_like_the_paragraph_they_go_into() {
        let paste = |x: &str, at: (usize, usize), s: &str| { let mut c = doc(x); select(&mut c, at, at); c.paste_lines(s); body(&c) };
        assert_eq!(paste("<title>t</title><p align=\"center\"><b>ab</b></p>", (1, 1), "x\r\ny"), "<p align=\"center\"><b>ax</b></p><p align=\"center\"><b>yb</b></p>");
        assert_eq!(paste("<title>t</title><ul><li>ab</li></ul>", (1, 2), "x\n\ny"), "<ul><li>abx</li><li></li><li>y</li></ul>");
        assert_eq!(paste("<title>t</title><h1>ab</h1>", (1, 2), "x\ny"), "<h1>abx</h1><p>y</p>");
        assert_eq!(paste("<title>t</title><p></p>", (1, 0), "# x"), "<p># x</p>");
        assert_eq!(paste("<title>t</title><pre><code>ab</code></pre>", (1, 1), "x\ny"), paste("<title>t</title><pre><code>axyb</code></pre>", (1, 2), "\n"));
    }

    #[test]
    fn deleting_over_the_edge_of_a_table() {
        let cut = |x: &str, from: (usize, usize), to: (usize, usize)| {
            let mut c = doc(&format!("<title>t</title>{x}"));
            select(&mut c, from, to);
            c.delete_selection();
            c.insert_text("!");
            body(&c)
        };
        let table = "<table><tr><td><p>x</p></td><td><p>yz</p></td></tr></table>";
        assert_eq!(cut(&format!("<p>ab</p>{table}<p>cd</p>"), (1, 1), (4, 1)), "<p>a!d</p>");
        assert_eq!(cut(&format!("{table}<p>cd</p>"), (1, 0), (3, 2)), "<p>!</p>");
        assert_eq!(cut(&format!("<p>ab</p>{table}"), (1, 0), (3, 2)), "<p>!</p>");
        // Only part of it: each side keeps what is left of its own.
        let x = cut(&format!("<p>ab</p>{table}"), (1, 1), (3, 1));
        assert!(x.starts_with("<p>a!</p><table") && x.contains("<p></p>") && x.contains("<p>z</p>"), "{x}");
        let x = cut(&format!("{table}<p>cd</p>"), (2, 1), (3, 1));
        assert!(x.contains("<p>x</p>") && x.contains("<p>y!</p>") && x.ends_with("<p>d</p>"), "{x}");
        assert_eq!(cut(&format!("{table}{table}"), (1, 0), (4, 2)), "<p>!</p>");
    }
}
